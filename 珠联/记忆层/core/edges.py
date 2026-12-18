# -*- coding: utf-8 -*-
"""联想边：结构边的生成与增量维护。

边存在主库 `memory.db` 的 `edges` 表里（表结构见 store.py），只连 **active** 事实：

    vec      语义近邻：余弦 >= 阈值（默认 0.75）的 top-k（默认 5）
    subject  同主语：组内两两相连；条数超过「大组」阈值时只连最近的 10 条
    topic    同主题：规则同 subject

方向统一存成 (小 id, 大 id)，查询时两个方向都取，等于无向图；同一对事实只会
有一条边，kind 记最强的那条证据（边表主键是 (source_id, target_id)）。

两个入口：
    build_edges(store, ...)          重建全库（tools/build_edges.py 用，可反复跑）
    update_edges_for_fact(store, id) 新事实落库时只补它自己的边（store.add_fact 调）

边是旁路数据：算错了最多是联想候选差一点，不许影响写入与召回主路径。
"""
import config

# 一组里「数量大」的界线：超过它就不再两两全连
BIG_GROUP_DEFAULT = 10
# 大组里每条最多连几条（按时间最近的）
PER_NODE_DEFAULT = 10
# 同主语 / 同主题边的权重：都是结构证据，比语义近邻的下限（0.75）略高一点，
# 因为字段完全相等比「余弦 0.75」更确定；topic 比 subject 弱一档（主题更粗）。
WEIGHT_SUBJECT = 0.80
WEIGHT_TOPIC = 0.70


def _pair(a, b):
    return (a, b) if a < b else (b, a)


def _vec_matrix(rows):
    """把 embedding 列摊成一个归一化矩阵；返回 (矩阵, 每一行有没有向量, 维)。

    向量入库时已经 L2 归一化（embed._norm），但历史行不一定，这里再归一一次，
    这样矩阵点积就是余弦。维度取第一份非空向量，对不上的行按「没有向量」处理，
    不去猜也不去补零（补零会算出一个假的相似度）。
    """
    import numpy as np

    dim = 0
    for r in rows:
        blob = r[4]
        if blob:
            dim = len(blob) // 4
            break
    if not dim:
        return None, None, 0
    n = len(rows)
    m = np.zeros((n, dim), dtype=np.float32)
    ok = np.zeros(n, dtype=bool)
    for i, r in enumerate(rows):
        blob = r[4]
        if blob and len(blob) == dim * 4:
            m[i] = np.frombuffer(blob, dtype="<f4")
            ok[i] = True
    norm = np.linalg.norm(m, axis=1, keepdims=True)
    norm[norm == 0] = 1.0
    return m / norm, ok, dim


def _subject_or_topic_edges(rows, ids, col, weight, kind, per_node, big_group, add):
    """同主语 / 同主题：组内相连，大组只连「最近」的 per_node 条。

    「最近」按 ts 倒序（没有 ts 的按 id 倒序）。选时间相邻而不是选相似，是因为
    相似这件事已经由 vec 边负责了；这里要的是「同一个东西下面的几条」。
    """
    groups = {}
    for i, r in enumerate(rows):
        g = (r[col] or "").strip()
        if g:
            groups.setdefault(g, []).append(i)
    for idxs in groups.values():
        if len(idxs) < 2:
            continue
        recent = sorted(idxs, key=lambda i: ((rows[i][3] or ""), ids[i]), reverse=True)
        for i in idxs:
            peers = [j for j in recent if j != i]
            if len(idxs) > big_group:
                peers = peers[:per_node]
            for j in peers:
                add(ids[i], ids[j], weight, kind)


def _edge_map(ids):
    """(小, 大) -> (weight, kind)，同一对只留最强的证据。"""
    edges = {}

    def add(a, b, w, kind):
        if a == b:
            return
        k = _pair(a, b)
        old = edges.get(k)
        if old is None or w > old[0]:
            edges[k] = (float(w), kind)

    return edges, add


def build_edges(store, sim_min=None, top_k=None, per_node=None, big_group=None,
                kinds=("vec", "subject", "topic")):
    """重建结构边（先清后写），返回统计。同一份库反复跑，结果一样。"""
    sim_min = config.ASSOC_SIM_MIN if sim_min is None else float(sim_min)
    top_k = config.ASSOC_TOP_K if top_k is None else int(top_k)
    per_node = PER_NODE_DEFAULT if per_node is None else int(per_node)
    big_group = BIG_GROUP_DEFAULT if big_group is None else int(big_group)

    rows = store.db.execute(
        "SELECT id, subject, topic, ts, embedding FROM facts WHERE status='active'"
        " ORDER BY id").fetchall()
    n = len(rows)
    if not n:
        store.replace_edges([], kinds=list(kinds))
        return {"facts": 0, "edges": 0, "by_kind": {}}

    ids = [r[0] for r in rows]
    edges, add = _edge_map(ids)

    if "vec" in kinds and n > 1:
        m, ok, dim = _vec_matrix(rows)
        if m is not None:
            import numpy as np
            sim = m @ m.T
            np.fill_diagonal(sim, -1.0)
            k = max(1, min(int(top_k), n - 1))
            # n 是千级，整行 argsort 比逐个 argpartition 好读，代价可忽略
            order = np.argsort(-sim, axis=1)[:, :k]
            for i in range(n):
                if not ok[i]:
                    continue
                for j in order[i]:
                    j = int(j)
                    if j == i or not ok[j]:
                        continue
                    cos = float(sim[i, j])
                    if cos >= sim_min:
                        add(ids[i], ids[j], cos, "vec")

    if "subject" in kinds:
        _subject_or_topic_edges(rows, ids, 1, WEIGHT_SUBJECT, "subject",
                                per_node, big_group, add)
    if "topic" in kinds:
        _subject_or_topic_edges(rows, ids, 2, WEIGHT_TOPIC, "topic",
                                per_node, big_group, add)

    payload = [(a, b, kind, w) for (a, b), (w, kind) in edges.items()]
    store.replace_edges(payload, kinds=list(kinds))

    by_kind = {}
    for _a, _b, kind, _w in payload:
        by_kind[kind] = by_kind.get(kind, 0) + 1
    return {
        "facts": n,
        "edges": len(payload),
        "avg_degree": round(2 * len(payload) / n, 2),
        "by_kind": by_kind,
        "sim_min": sim_min,
        "top_k": top_k,
    }


def update_edges_for_fact(store, fid, sim_min=None, top_k=None, per_node=None,
                          big_group=None):
    """一条事实的结构边：删掉碰到它的旧边，再按同一套规则补齐。

    只读这一条的字段 + 全库的向量/同组邻居，不重算别人的边 —— 全量重建留给
    tools/build_edges.py。返回写入的边数。
    """
    sim_min = config.ASSOC_SIM_MIN if sim_min is None else float(sim_min)
    top_k = config.ASSOC_TOP_K if top_k is None else int(top_k)
    per_node = PER_NODE_DEFAULT if per_node is None else int(per_node)
    big_group = BIG_GROUP_DEFAULT if big_group is None else int(big_group)

    row = store.db.execute(
        "SELECT id, subject, topic, ts, embedding FROM facts WHERE id=? AND status='active'",
        (int(fid),)).fetchone()
    store.db.execute("DELETE FROM edges WHERE source_id=? OR target_id=?",
                     (int(fid), int(fid)))
    if row is None:
        store.db.commit()
        return 0
    new_id, subject, topic, _ts, _blob = row

    edges, add = _edge_map([new_id])

    # 1) 语义近邻：只算这一条对全库的余弦
    if _blob:
        rows = store.db.execute(
            "SELECT id, subject, topic, ts, embedding FROM facts"
            " WHERE status='active' AND id<>? AND embedding IS NOT NULL ORDER BY id",
            (int(fid),)).fetchall()
        m, ok, dim = _vec_matrix(rows)
        if m is not None and len(_blob) == dim * 4:
            import numpy as np
            v = np.frombuffer(_blob, dtype="<f4")
            nv = float(np.linalg.norm(v)) or 1.0
            sims = m @ (v / nv)
            order = np.argsort(-sims)[:max(1, int(top_k))]
            for j in order:
                j = int(j)
                if not ok[j]:
                    continue
                cos = float(sims[j])
                if cos >= sim_min:
                    a, b = _pair(new_id, rows[j][0])
                    add(a, b, cos, "vec")

    # 2) 同主语 / 同主题：只连最近的 per_node 条（组小就全连）
    for col, weight, kind in ((subject, WEIGHT_SUBJECT, "subject"),
                              (topic, WEIGHT_TOPIC, "topic")):
        g = (col or "").strip()
        if not g:
            continue
        field = "subject" if kind == "subject" else "topic"
        peers = store.db.execute(
            f"SELECT id, ts FROM facts WHERE status='active' AND id<>? AND trim({field})=?"
            " ORDER BY ts DESC, id DESC", (int(fid), g)).fetchall()
        if not peers:
            continue
        take = peers if len(peers) + 1 <= big_group else peers[:per_node]
        for pid, _ in take:
            a, b = _pair(new_id, pid)
            add(a, b, weight, kind)

    payload = [(a, b, kind, w) for (a, b), (w, kind) in edges.items()]
    if payload:
        store.db.executemany(
            "INSERT OR REPLACE INTO edges(source_id, target_id, kind, weight, created)"
            " VALUES (?,?,?,?,datetime('now','localtime'))",
            payload)
    store.db.commit()
    return len(payload)
