# -*- coding: utf-8 -*-
"""assoc.py —— 关联记忆的边。阶段一：只记录，不参与召回打分。

设计要点（对应 docs/memory-design.md 第九节）：
- 边不进 memory.db，单独放 state/assoc.db。理由：召回是热路径，往主库写会和
  抽取/写入抢锁；单独文件出问题直接删掉即可，不动一个字节的事实。
- 两类边分开存：
    edges      一次性算出来的结构边（语义近邻 / 同主语 / 同主题），可随时重建
    co_recall  每次召回挑中的条目两两计数，越共现越强，这是"用出来的"边
- 本阶段只写不读：召回结果一个字节都不改。等基线（5 道多跳题）造出来，
  再让边参与打分，否则改了也没法证明有用。

用法：
    python assoc.py build     重建结构边并报告统计
    python assoc.py stats     看当前边数、共现次数
    python assoc.py walk 关键词 [深度] [衰减]   演示联想
"""
import os, sqlite3, sys, re, collections

HERE = os.path.dirname(os.path.abspath(__file__))
BASE = os.path.dirname(HERE)                       # projects\products\beadlink\珠联\内核\记忆层\存真
FACTS_DB = os.path.join(HERE, "data", "memory.db")
STATE_DIR = os.environ.get("NEURONS_STATE_DIR") or os.path.join(BASE, "state")
ASSOC_DB = os.path.join(STATE_DIR, "assoc.db")

MAX_DEGREE = 8        # 每条最多留几条边：不限会连成一片糊
SIM_MIN = 0.55        # 语义近邻的下限，太松会连一堆不相干的


def _connect():
    os.makedirs(STATE_DIR, exist_ok=True)
    c = sqlite3.connect(ASSOC_DB, timeout=5)
    c.execute("""create table if not exists edges(
                   a text, b text, w real, kind text, primary key(a,b))""")
    c.execute("""create table if not exists co_recall(
                   a text, b text, n integer, last text, primary key(a,b))""")
    return c


def _bigrams(s):
    s = re.sub(r"[\s，。；：、（）()「」\"'·\-—]+", "", s or "")
    return {s[i:i + 2] for i in range(len(s) - 1)} if len(s) >= 2 else set()


def record_co_recall(ids, limit=8):
    """召回挑中的条目两两计数。任何异常都吞掉——这是旁路记录，
    绝不能因为它把召回本身弄坏。"""
    try:
        ids = [str(i) for i in (ids or []) if i is not None][:limit]
        if len(ids) < 2:
            return 0
        import datetime
        now = datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S")
        pairs = []
        for i in range(len(ids)):
            for j in range(i + 1, len(ids)):
                a, b = sorted((ids[i], ids[j]))
                pairs.append((a, b, now))
        c = _connect()
        c.executemany("""insert into co_recall(a,b,n,last) values(?,?,1,?)
                         on conflict(a,b) do update set n=n+1, last=excluded.last""", pairs)
        c.commit()
        n = c.total_changes
        c.close()
        return n
    except Exception:
        return 0


def build():
    """重建结构边：语义近邻 + 同主语 + 同主题。需要 numpy；不装就只留共现边。"""
    import numpy as np
    src = sqlite3.connect("file:%s?mode=ro" % FACTS_DB.replace("\\", "/"), uri=True)
    rows = src.execute("""select id, text, subject, topic, embedding
                          from facts where status='active'""").fetchall()
    src.close()
    n = len(rows)
    if not n:
        return {"facts": 0}
    M = np.zeros((n, 1024), dtype=np.float32)
    has = []
    for i, r in enumerate(rows):
        ok = r[4] and len(r[4]) == 4096
        has.append(ok)
        if ok:
            M[i] = np.frombuffer(r[4], dtype="<f4", count=1024)
    nrm = np.linalg.norm(M, axis=1, keepdims=True)
    nrm[nrm == 0] = 1
    M = M / nrm
    S = M @ M.T
    np.fill_diagonal(S, -1.0)

    edges = {}

    def add(a, b, w, kind):
        if a == b:
            return
        k = (a, b) if a < b else (b, a)
        old = edges.get(k)
        if old is None or w > old[0]:
            edges[k] = (w, kind)

    ids = [r[0] for r in rows]
    # 1) 语义近邻：每条取最近三条，且必须超过下限，并且字面也有点像，
    #    否则「RustCraft 架构方案 11-19 确认」和「RustCraft 验收时间 11-19」
    #    这种句式相同的会被错连（去重时踩过这个坑）。
    for i in range(n):
        if not has[i]:
            continue
        for j in np.argsort(-S[i])[:3]:
            j = int(j)
            cos = float(S[i, j])
            if cos < SIM_MIN:
                continue
            A, B = _bigrams(rows[i][1]), _bigrams(rows[j][1])
            jac = len(A & B) / len(A | B) if A and B else 0.0
            if jac < 0.18:
                continue
            add(ids[i], ids[j], cos, "sim")

    def link_same(keyfn, weight, cap, per_node=2):
        groups = collections.defaultdict(list)
        for i, r in enumerate(rows):
            k = keyfn(r)
            if k:
                groups[k].append(i)
        for _, idxs in groups.items():
            if len(idxs) < 2 or len(idxs) > cap:
                continue        # 太大的块连起来等于全连
            for i in idxs:
                order = sorted((j for j in idxs if j != i), key=lambda j: -S[i, j])[:per_node]
                for j in order:
                    add(ids[i], ids[j], weight, "subject" if weight > 0.8 else "topic")

    link_same(lambda r: (r[2] or "").strip(), 0.85, 40, 2)
    link_same(lambda r: (r[3] or "").strip(), 0.70, 25, 2)

    # 每个节点只留最强的 MAX_DEGREE 条
    deg = collections.defaultdict(list)
    for (a, b), (w, k) in edges.items():
        deg[a].append((w, b))
        deg[b].append((w, a))
    keep = set()
    for node, lst in deg.items():
        for w, other in sorted(lst, reverse=True)[:MAX_DEGREE]:
            keep.add((node, other) if node < other else (other, node))
    edges = {k: v for k, v in edges.items() if k in keep}

    c = _connect()
    c.execute("delete from edges")
    c.executemany("insert or replace into edges(a,b,w,kind) values(?,?,?,?)",
                  [(a, b, w, k) for (a, b), (w, k) in edges.items()])
    c.commit()
    kinds = collections.Counter(v[1] for v in edges.values())
    c.close()
    return {"facts": n, "edges": len(edges), "avg_degree": round(2 * len(edges) / n, 2),
            "by_kind": dict(kinds)}


def stats():
    c = _connect()
    e = c.execute("select count(*) from edges").fetchone()[0]
    co = c.execute("select count(*), coalesce(sum(n),0) from co_recall").fetchone()
    top = c.execute("select a,b,n from co_recall order by n desc limit 5").fetchall()
    c.close()
    return {"edges": e, "co_pairs": co[0], "co_hits": co[1], "top": top}


def walk(seed_kw, depth=2, decay=0.75, topn=8):
    import numpy as np
    src = sqlite3.connect("file:%s?mode=ro" % FACTS_DB.replace("\\", "/"), uri=True)
    rows = src.execute("select id, text from facts where status='active'").fetchall()
    src.close()
    # 边表里的 id 统一存字符串（sqlite 建表声明 a/b 为 text），
    # 事实表的 id 是整数，两边直接比会一条都匹配不上——踩过。
    text = {str(r[0]): r[1] for r in rows}
    seed = next((str(r[0]) for r in rows if seed_kw in (r[1] or "")), None)
    if seed is None:
        return None
    c = _connect()
    adj = collections.defaultdict(list)
    for a, b, w in c.execute("select a,b,w from edges"):
        adj[a].append((b, w))
        adj[b].append((a, w))
    co = {(a, b): n for a, b, n in c.execute("select a,b,n from co_recall")}
    c.close()
    seen, path = {seed: 1.0}, {seed: [seed]}
    frontier = [(seed, 1.0)]
    for _ in range(depth):
        nxt = []
        for node, sc in frontier:
            for other, w in adj.get(node, []):
                s2 = sc * w * decay
                if s2 < 0.10 or s2 <= seen.get(other, 0):
                    continue
                seen[other], path[other] = s2, path[node] + [other]
                nxt.append((other, s2))
        frontier = nxt
    out = sorted(((v, k) for k, v in seen.items() if k != seed), reverse=True)[:topn]
    return {"seed": (seed, text.get(seed, "")),
            "hits": [(round(s, 3), len(path[k]) - 1, text.get(k, ""), path[k]) for s, k in out]}


if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) > 1 else "stats"
    if cmd == "build":
        print(build())
    elif cmd == "stats":
        print(stats())
    elif cmd == "walk":
        kw = sys.argv[2] if len(sys.argv) > 2 else "mCloud"
        d = int(sys.argv[3]) if len(sys.argv) > 3 else 2
        dc = float(sys.argv[4]) if len(sys.argv) > 4 else 0.75
        r = walk(kw, d, dc)
        if not r:
            print("没找到种子")
        else:
            print("种子:", r["seed"][0], r["seed"][1][:70])
            for sc, hops, t, p in r["hits"]:
                print("  %.3f %d跳 %s" % (sc, hops, " -> ".join(p)))
                print("      ", t[:80])
    else:
        print("用法: build | stats | walk 关键词 [深度] [衰减]")
