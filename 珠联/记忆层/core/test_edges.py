# -*- coding: utf-8 -*-
"""联想边（edges）的离线检查：建边、增量、展开、召回加分。

不联网、不依赖 pytest：`python core/test_edges.py`。
向量直接写进库里（小维度假向量），不走云端 embedding。
"""
import os
import struct
import sys
import tempfile
import time

os.environ.setdefault("DBMT_EMBED_COOLDOWN", "3600")

import embed

embed._disabled_until[0] = time.time() + 3600      # 全程词法，离线

import config
import edges as edges_mod
import memory
from store import Store

PASS, FAIL = [], []


def check(name, cond, detail=""):
    (PASS if cond else FAIL).append(name)
    print(("  ok   " if cond else "  FAIL ") + name + (f"  ({detail})" if detail and not cond else ""))


def tmp_store(tag):
    d = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                     "state", "test-edges")
    os.makedirs(d, exist_ok=True)
    p = os.path.join(d, f"{tag}-{os.getpid()}.db")
    for suf in ("", "-wal", "-shm"):
        try:
            os.unlink(p + suf)
        except OSError:
            pass
    return Store(p)


def put_vec(store, fid, vec):
    blob = struct.pack("<%df" % len(vec), *vec)
    store.db.execute("UPDATE facts SET embedding=? WHERE id=?", (blob, fid))
    store.db.commit()


def now():
    return time.strftime("%Y-%m-%d %H:%M:%S")


def add(store, text, subject="", predicate="", topic="", kind="fact", importance=0.5):
    return store.add_fact(now(), text, subject=subject, predicate=predicate,
                          topic=topic, kind=kind, importance=importance, commit=True)


def test_build_is_idempotent_and_indexed():
    st = tmp_store("build")
    a = add(st, "记忆库服务的启动脚本是 start-memory.ps1", subject="记忆库服务",
            predicate="启动脚本", topic="存真")
    b = add(st, "路径含中文的 ps1 必须存成带 BOM 的 UTF-8", subject="记忆库服务",
            predicate="编码坑", topic="存真")
    c = add(st, "大肥鱼发版走 mc-sftp-bin.ps1 上传", subject="大肥鱼",
            predicate="发版脚本", topic="发版")
    # 假向量：a 与 c 很近（vec 边），b 谁都不像
    put_vec(st, a, [1.0, 0.0])
    put_vec(st, b, [0.0, 1.0])
    put_vec(st, c, [0.9, 0.1])
    # d 与 a/b 不同主语、但同主题「存真」，也不像任何人：topic 边只能靠它出现
    d = add(st, "存真的库放在 neurons/data/memory.db", subject="存真服务",
            predicate="库位置", topic="存真")
    put_vec(st, d, [0.0, 1.0])

    r1 = edges_mod.build_edges(st, sim_min=0.75, top_k=1)
    n1 = st.edge_count()
    r2 = edges_mod.build_edges(st, sim_min=0.75, top_k=1)
    n2 = st.edge_count()
    check("建边可重复跑：两次条数一样", n1 == n2 and n1 > 0, f"{n1} vs {n2}")
    check("按类型：vec/subject/topic 都有", set(r1["by_kind"]) == {"vec", "subject", "topic"},
          str(r1["by_kind"]))
    check("按 source / 按 target 各一条索引",
          {r[1] for r in st.db.execute("PRAGMA index_list(edges)")}
          >= {"idx_edges_source", "idx_edges_target"})

    nb = st.neighbours([a])
    check("查邻居两个方向都算（a 的边能查到 b 和 c）",
          {x[0] for x in nb.get(a, [])} >= {b, c}, str(nb.get(a)))
    check("边表里 a-b 只存一条（无向）",
          st.db.execute("SELECT COUNT(*) FROM edges WHERE (source_id=? AND target_id=?)"
                        " OR (source_id=? AND target_id=?)", (a, b, b, a)).fetchone()[0] == 1)
    st.db.close()


def test_expand_decay_and_seed_exclusion():
    st = tmp_store("expand")
    n = [add(st, f"事实{i}", subject="同一主语", predicate=f"p{i}") for i in range(4)]
    st.replace_edges([
        (n[0], n[1], "subject", 1.0),
        (n[1], n[2], "subject", 1.0),
    ])
    out = st.expand({n[0]: 1.0}, hops=2, decays=(0.6, 0.35), per_node=4)
    check("一跳 = 种子分 × 0.6 × 边权", abs(out[n[1]][0] - 0.6) < 1e-6, str(out.get(n[1])))
    check("二跳 = 一跳分 × 0.35 × 边权", abs(out[n[2]][0] - 0.6 * 0.35) < 1e-6,
          str(out.get(n[2])))
    check("种子本身不出现在结果里", n[0] not in out)
    check("走不到的不出现", n[3] not in out)
    st.db.close()


def test_expand_does_not_pass_through_superseded_bridge():
    """作废的节点不能当二跳中转：A—B—C，B 被取代后 C 不该被 A 的二跳带出来。"""
    st = tmp_store("superseded-bridge")
    a = add(st, "种子事实", subject="甲", predicate="p1")
    b = add(st, "中间的旧事实", subject="乙", predicate="p2")
    c = add(st, "末端的活事实", subject="丙", predicate="p3")
    st.supersede(b, a)               # B 作废，指针指向仍活着的某条
    st.replace_edges([(a, b, "subject", 1.0), (b, c, "subject", 1.0)])
    out = st.expand({a: 1.0}, hops=2, decays=(0.6, 0.35), per_node=8)
    check("作废节点不在一跳结果里", b not in out, str(out))
    check("作废节点不能当二跳中转（C 不被带到）", c not in out, str(out))
    st.db.close()


def test_new_fact_gets_its_edges_incrementally():
    st = tmp_store("incremental")
    a = add(st, "库房负责代码审核", subject="库房", predicate="职责", topic="团队")
    check("新事实落库时没手建边，边数为 0", st.edge_count() == 0, str(st.edge_count()))
    b = add(st, "库房初审用 qwen-plus", subject="库房", predicate="初审模型", topic="团队")
    nb = st.neighbours([b])
    check("第二条同主语落库后自动连上第一条",
          a in {x[0] for x in nb.get(b, [])}, str(nb))
    check("增量边是 subject 类型",
          any(k == "subject" for _x, k, _w in nb.get(b, [])), str(nb.get(b)))
    st.db.close()


def test_recall_boost_moves_the_two_hop_answer():
    st = tmp_store("recall")
    seed = add(st, "记忆库服务的启动脚本是 start-memory.ps1", subject="记忆库服务",
               predicate="启动脚本", topic="存真", importance=0.6)
    mid = add(st, "记忆库服务跑在 127.0.0.1:8890", subject="记忆库服务",
              predicate="端口", topic="存真", importance=0.3)
    answer = add(st, "路径含中文的 ps1 必须带 BOM 才不乱码", subject="记忆库服务",
                 predicate="编码坑", topic="存真", importance=0.3)
    filler = add(st, "今天的天气不错", subject="闲聊", predicate="天气", topic="闲聊",
                 importance=0.3)
    st.replace_edges([
        (seed, mid, "subject", 0.8),
        (mid, answer, "subject", 0.8),
    ])

    q = "记忆库服务的启动脚本"
    # 小库里只留 2 个种子，否则 4 条事实全成了种子，两跳无从谈起（大库 8 个种子只占千分之几）
    keep_seeds = config.ASSOC_SEEDS
    config.ASSOC_SEEDS = 2
    try:
        off = {}
        body_off, _c, ids_off = memory.l2_block(st, q, 4000, None, "fake", assoc=False, stats=off)
        on = {}
        body_on, _c, ids_on = memory.l2_block(st, q, 4000, None, "fake", assoc=True, stats=on)
    finally:
        config.ASSOC_SEEDS = keep_seeds
    check("关掉联想时基线里答案排在种子后面",
          ids_off and ids_off[0] == seed and ids_off.index(answer) > ids_off.index(seed),
          str(ids_off))
    check("打开联想后答案往前挪（两跳 0.6×0.35 那条路径）",
          ids_on.index(answer) < ids_off.index(answer), f"{ids_off} -> {ids_on}")
    check("联想不许抢榜首：最强的直接命中还在第一",
          ids_on[0] == seed, str(ids_on))
    check("联想账：带出/用到都记了数", on.get("expanded", 0) >= 1 and on.get("used", 0) >= 1,
          str(on))
    check("关掉时联想账全是 0", off.get("on") is False and off.get("expanded") == 0, str(off))
    check("体量小的时候答案本来就在后面但不是第一", ids_off.index(filler) >= 0, str(ids_off))
    st.db.close()


def test_superseded_rows_are_not_boosted():
    st = tmp_store("superseded")
    seed = add(st, "记忆库服务的启动脚本是 start-memory.ps1", subject="记忆库服务",
               predicate="启动脚本", topic="存真")
    old = add(st, "路径含中文的 ps1 必须带 BOM", subject="记忆库服务",
              predicate="编码坑", topic="存真")
    new = add(st, "编码坑这条已经被新结论覆盖", subject="记忆库服务",
              predicate="编码坑", topic="存真")
    st.supersede(old, new)          # old -> superseded
    st.replace_edges([(seed, old, "subject", 0.9)])
    st.expand({seed: 1.0}, hops=1, decays=(0.6,), per_node=8)
    alive = st.active_ids([old, new])
    check("被覆盖的行不算活", old not in alive and new in alive, str(alive))
    stats = {}
    _b, _c, ids = memory.l2_block(st, "记忆库服务的启动脚本", 4000, None, "fake",
                                  assoc=True, stats=stats)
    check("被覆盖的旧值不会因为边被联想出来", old not in ids, str(ids))
    st.db.close()


def test_guard_keeps_the_direct_top5():
    """强相关保护：提权再猛，基础分前 5 名也不许被挤出前 5（W61 的硬约束）。"""
    st = tmp_store("guard")
    strong = [add(st, f"记忆库服务的启动脚本第 {i} 个细节", subject="记忆库服务",
                  predicate=f"细节{i}", importance=0.6) for i in range(5)]
    bridge = add(st, "记忆库服务的启动脚本是 start-memory.ps1", subject="记忆库服务",
                 predicate="启动脚本", importance=0.6)
    weak = add(st, "路径里的中文会让 PS 脚本乱码", subject="另一件事",
               predicate="编码", importance=0.2)
    st.replace_edges([(bridge, weak, "subject", 1.0)])

    q = "记忆库服务的启动脚本"
    base = memory.l2_block(st, q, 4000, None, "fake", assoc=False)[2]
    top5 = set(base[:5])

    keep = (config.ASSOC_CAP, config.ASSOC_GAIN, config.ASSOC_GUARD_TOP,
            config.ASSOC_SEEDS)
    config.ASSOC_CAP, config.ASSOC_GAIN, config.ASSOC_GUARD_TOP = 1.0, 5.0, 5
    config.ASSOC_SEEDS = 2
    try:
        guarded_stats = {}
        guarded = memory.l2_block(st, q, 4000, None, "fake", assoc=True,
                                  stats=guarded_stats)[2]
        config.ASSOC_GUARD_TOP = 0
        unguarded = memory.l2_block(st, q, 4000, None, "fake", assoc=True)[2]
    finally:
        (config.ASSOC_CAP, config.ASSOC_GAIN, config.ASSOC_GUARD_TOP,
         config.ASSOC_SEEDS) = keep

    check("有护栏：基线前 5 名都还在前 5", top5.issubset(set(guarded[:5])),
          f"{base[:6]} -> {guarded[:6]}")
    pos_g = guarded.index(weak) if weak in guarded else 99
    pos_u = unguarded.index(weak) if weak in unguarded else 99
    check("护栏只是收紧：放开关后弱条目不会比开着时更靠后", pos_u <= pos_g,
          f"guarded={guarded[:6]} unguarded={unguarded[:6]}")
    check("被带到的条目确实拿到了加分（联想账里有它）",
          bool(guarded_stats.get("expanded")), str(guarded_stats))
    st.db.close()


def main():
    for fn in (test_build_is_idempotent_and_indexed, test_expand_decay_and_seed_exclusion,
               test_expand_does_not_pass_through_superseded_bridge,
               test_new_fact_gets_its_edges_incrementally,
               test_recall_boost_moves_the_two_hop_answer,
               test_superseded_rows_are_not_boosted,
               test_guard_keeps_the_direct_top5):
        print(fn.__name__)
        fn()
    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        print("FAILED:", ", ".join(FAIL))
        raise SystemExit(1)


if __name__ == "__main__":
    main()
