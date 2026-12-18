"""据实（知识库）的存储层：建表、写入、读回、计数。

写入这条路上只有一道闸：`validate_claim()`（来自 kb/validate.py）。
库层不另写规则，也不给任何字段留「空串兜底」——那会把「没出处」写成「出处是空」。
"""
from __future__ import annotations

import datetime
import logging
import os
import re
import sqlite3

from .validate import (  # noqa: F401 —— 供外部按 store.xxx 调用，测试也这么用
    QUOTE_MAX,
    check_state_trace,
    claim_hash,
    content_tokens,
    normalize_text,
    quote_hash,
    shared_tokens,
    trace_quote_hash,
    validate_claim,
)

logger = logging.getLogger(__name__)

# skill 里引知识只写标记，原文留在库里：`[据实:#12]`。这里只认这个形状，不解析别的。
SKILL_REF_RE = re.compile(r"\[据实:#(\d+)\]")

SCHEMA_PATH = os.path.join(os.path.dirname(__file__), "schema.sql")
# 默认库文件放在项目根：与当前工作目录无关，别的 Bot 从任何目录调用都写进同一个库
DEFAULT_DB = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "kb.db")
FIELDS = ("text", "kind", "source", "importance", "ref_id", "locator", "quote",
          "collected_at", "check_state", "claim_hash", "submitted_by", "checked_by")


def connect(path: str) -> sqlite3.Connection:
    conn = sqlite3.connect(path)
    conn.row_factory = sqlite3.Row
    return conn


def init_db(path: str) -> None:
    """建库建表；重复调用无副作用（第一版不做迁移）。"""
    os.makedirs(os.path.dirname(os.path.abspath(path)) or ".", exist_ok=True)
    with connect(path) as conn:
        with open(SCHEMA_PATH, "r", encoding="utf-8") as fh:
            conn.executescript(fh.read())


def add_claim(path: str, payload: dict) -> int:
    """写一条断言；不合格抛 ValueError（消息就是人话原因），合格返回新行 id。"""
    conn = connect(path)
    try:
        err = validate_claim(payload, conn)
        if err:
            raise ValueError(err)
        p = payload or {}
        row = {
            # 存原样，只去首尾空白：大小写是信息（DeepSeek-R1-Zero 不是 deepseek-r1-zero）。
            # 归一化只发生在比较时——指纹与共用实词各自内部调用 normalize_text()，
            # 别再把它的输出当成要存的值，那是拿比较用的中间量覆盖原始数据。
            "text": str(p["text"]).strip(),
            "kind": str(p.get("kind") or "claim"),
            "source": str(p.get("source") or "cli"),
            "importance": float(p.get("importance") or 0.5),
            "ref_id": str(p["ref_id"]).strip(),
            "locator": str(p["locator"]).strip(),
            "quote": str(p["quote"]),
            "collected_at": str(p["collected_at"]).strip(),
            "check_state": str(p["check_state"]).strip(),
            "claim_hash": claim_hash(str(p["text"])),
            "submitted_by": str(p["submitted_by"]).strip(),
            "checked_by": str(p["checked_by"]).strip(),
        }
        sql = ("INSERT INTO claims (ts, " + ", ".join(FIELDS) + ") "
               "VALUES (?, " + ", ".join("?" * len(FIELDS)) + ")")
        cur = conn.execute(sql, [datetime.datetime.now().isoformat(timespec="seconds")]
                           + [row[f] for f in FIELDS])
        conn.commit()
        claim_id = int(cur.lastrowid)
        # 自核不是错误，第一版拦不住也不该拦；但它必须留下可见痕迹，
        # 否则「已核对」三个字谁都能给自己签，核对就名存实亡。
        if row["submitted_by"] == row["checked_by"]:
            logger.info("自核：id=%s 提交人=核对人=%s（这条不能当独立核对用）",
                        claim_id, row["submitted_by"])
        return claim_id
    finally:
        conn.close()


def is_self_checked(row: dict) -> bool:
    """这条断言是不是「自己提交、自己核对」。对外给出来源时要标出来。"""
    return str(row.get("submitted_by") or "") == str(row.get("checked_by") or "")


def get_claim(path: str, claim_id: int) -> dict | None:
    conn = connect(path)
    try:
        row = conn.execute("SELECT * FROM claims WHERE id = ?", (int(claim_id),)).fetchone()
        if not row:
            return None
        data = dict(row)
        # 读回来的每一行都带上「是不是自核」：标记跟着行走，调用方没法忘了标
        data["self_checked"] = is_self_checked(data)
        return data
    finally:
        conn.close()


def verify_claim(path: str, claim_id: int, by: str, state: str = "cross_checked",
                 date: str | None = None) -> dict | None:
    """核一条：写上带痕迹的 check_state 与核对人，返回更新后的整行；没有这条返回 None。

    痕迹由 check_state_trace() 生成而不是让人手写：哈希一旦算成别的东西，
    这条「已核对」就等于没核。核对人等于是提交人时不算错，但要留自核日志。
    """
    conn = connect(path)
    try:
        row = conn.execute("SELECT * FROM claims WHERE id = ?", (int(claim_id),)).fetchone()
        if row is None:
            return None
        day = date or datetime.date.today().isoformat()
        trace = check_state_trace(state, row["quote"], day)
        conn.execute("UPDATE claims SET check_state = ?, checked_by = ? WHERE id = ?",
                     (trace, str(by).strip(), int(claim_id)))
        conn.commit()
    finally:
        conn.close()

    updated = get_claim(path, claim_id)
    if updated and updated["self_checked"]:
        logger.info("自核：id=%s 提交人=核对人=%s（这条不能当独立核对用）", claim_id, by)
    return updated


def count_claims(path: str) -> int:
    conn = connect(path)
    try:
        return int(conn.execute("SELECT COUNT(*) FROM claims").fetchone()[0])
    finally:
        conn.close()


def embedding_health(path: str) -> dict:
    """向量健康计数：active 的有几条、其中几条压根没有向量。

    为什么现在就要有这条：第一版不做检索，embedding 全是 NULL，看着无害。
    但存真 2026-12-09 踩过——空向量的条目写得进库、词法查得到、向量查不到，
    真名次掉到 27/1129。上检索之前必须先补向量，而「补没补完」得有个数能查。

    为什么只数 active：作废的条目不参与检索，没向量也不该算进缺口。
    """
    conn = connect(path)
    try:
        total = int(conn.execute(
            "SELECT COUNT(*) FROM claims WHERE status = 'active'").fetchone()[0])
        missing = int(conn.execute(
            "SELECT COUNT(*) FROM claims WHERE status = 'active' "
            "AND (embedding IS NULL OR length(embedding) = 0)").fetchone()[0])
    finally:
        conn.close()
    return {"active_total": total, "active_without_embedding": missing}


def table_info(path: str) -> list[dict]:
    """PRAGMA table_info(claims)：交付时要贴原文的那个。"""
    conn = connect(path)
    try:
        return [dict(r) for r in conn.execute("PRAGMA table_info(claims)").fetchall()]
    finally:
        conn.close()


# ---------------------------------------------------------------- skill 引用关系

def skill_name_from_path(path: str) -> str:
    """`skills\\<名字>\\SKILL.md` → `<名字>`；其它文件用去掉扩展名的文件名。

    为什么不解析 YAML 头：技能的目录名就是约定里的 skill 名，读目录名够了；
    解析 YAML 要引一个解析器，还会把「技能叫什么」和「文件里写了什么」搅在一起。
    """
    p = os.path.abspath(path)
    if os.path.basename(p).lower() in ("skill.md", "skill.markdown"):
        return os.path.basename(os.path.dirname(p))
    return os.path.splitext(os.path.basename(p))[0]


def parse_skill_refs(text: str) -> list[int]:
    """从技能文件正文里抠出 `[据实:#12]` 的 id，去重后按出现顺序返回。"""
    ids: list[int] = []
    for m in SKILL_REF_RE.finditer(text or ""):
        cid = int(m.group(1))
        if cid not in ids:
            ids.append(cid)
    return ids


def sync_skill_refs(path: str, skill_name: str, claim_ids: list[int]) -> dict:
    """把表里这个 skill 的记录同步成文件「现在」写的样子：文件里有的留下，文件里没有的删掉。

    为什么必须同步而不是只加不减：文件里删掉一条 `[据实:#id]` 之后，表里那一行还在，
    `check-skill` 就会报一条**凭空多出来的引用**——那不是「待重审」，是脏数据，比漏报更误导。
    幂等：文件不变时表也不变（多的不加、少的不删）。

    返回 {added, removed, kept, claims, missing}：
    - `missing` 是文件里写了、但库里不存在的 id（这些无法登记，由调用方报出去）；
    - `claims` 是真正生效的 id，顺序按文件里出现的顺序。
    """
    wanted: list[int] = []
    for cid in claim_ids:
        if int(cid) not in wanted:
            wanted.append(int(cid))

    conn = connect(path)
    try:
        missing = [c for c in wanted
                   if conn.execute("SELECT 1 FROM claims WHERE id = ?", (c,)).fetchone() is None]
        valid = [c for c in wanted if c not in missing]
        current = {int(r[0]) for r in conn.execute(
            "SELECT claim_id FROM skill_refs WHERE skill_name = ?", (skill_name,)).fetchall()}
        to_add = [c for c in valid if c not in current]
        to_del = [c for c in current if c not in valid]
        now = datetime.datetime.now().isoformat(timespec="seconds")
        for cid in to_add:
            conn.execute("INSERT OR IGNORE INTO skill_refs (skill_name, claim_id, registered_at) "
                         "VALUES (?, ?, ?)", (skill_name, cid, now))
        for cid in to_del:
            conn.execute("DELETE FROM skill_refs WHERE skill_name = ? AND claim_id = ?",
                         (skill_name, cid))
        conn.commit()
    finally:
        conn.close()
    return {"added": len(to_add), "removed": len(to_del),
            "kept": len([c for c in valid if c in current]),
            "claims": valid, "missing": missing}


def refs_of_claim(path: str, claim_id: int) -> list[dict]:
    """反查：这条知识被哪些 skill 引用（按 skill 名排序，结果可能为空）。"""
    conn = connect(path)
    try:
        rows = conn.execute(
            "SELECT skill_name, registered_at FROM skill_refs WHERE claim_id = ? "
            "ORDER BY skill_name", (int(claim_id),)).fetchall()
        return [dict(r) for r in rows]
    finally:
        conn.close()


def check_skill(path: str, skill_name: str) -> list[dict]:
    """逐条判这个 skill 引用的知识现在还能不能当依据。

    返回 [{claim_id, ok, reason}]；三种不正常：
    - 知识已作废：status 不是 active；
    - 原文哈希对不上：痕迹里钉的哈希 ≠ 现在这条 quote 的哈希（引文或原文被改过）；
    - 知识不存在：表里已经没有这一行（登记之后被删掉了）。
    `unchecked` 那种没有痕迹可比，算正常但要写明「未核对」，不能假装核过。
    """
    conn = connect(path)
    try:
        rows = conn.execute(
            "SELECT r.claim_id AS claim_id, c.id AS cid, c.status AS status, "
            "       c.quote AS quote, c.check_state AS check_state "
            "FROM skill_refs r LEFT JOIN claims c ON c.id = r.claim_id "
            "WHERE r.skill_name = ? ORDER BY r.claim_id", (skill_name,)).fetchall()
    finally:
        conn.close()

    out: list[dict] = []
    for r in rows:
        claim_id = int(r["claim_id"])
        if r["cid"] is None:
            out.append({"claim_id": claim_id, "ok": False,
                        "reason": "知识不存在（表里没有这一条）"})
            continue
        if str(r["status"] or "") != "active":
            out.append({"claim_id": claim_id, "ok": False,
                        "reason": f"knowledge 已作废（status={r['status']}）"})
            continue
        recorded = trace_quote_hash(r["check_state"])
        if recorded is None:
            out.append({"claim_id": claim_id, "ok": True,
                        "reason": "未核对，没有痕迹可比（不算异常，但别当成核过）"})
            continue
        now = quote_hash(r["quote"])
        if recorded != now:
            out.append({"claim_id": claim_id, "ok": False,
                        "reason": f"原文哈希对不上：痕迹里是 {recorded}，现在这条 quote 是 {now}"})
            continue
        out.append({"claim_id": claim_id, "ok": True, "reason": "核对痕迹对得上"})
    return out
