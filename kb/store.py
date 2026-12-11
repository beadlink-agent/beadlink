"""据实（知识库）的存储层：建表、写入、读回、计数。

写入这条路上只有一道闸：`validate_claim()`（来自 kb/validate.py）。
库层不另写规则，也不给任何字段留「空串兜底」——那会把「没出处」写成「出处是空」。
"""
from __future__ import annotations

import datetime
import logging
import os
import sqlite3

from .validate import (  # noqa: F401 —— 供外部按 store.xxx 调用，测试也这么用
    QUOTE_MAX,
    check_state_trace,
    claim_hash,
    content_tokens,
    normalize_text,
    quote_hash,
    shared_tokens,
    validate_claim,
)

logger = logging.getLogger(__name__)

SCHEMA_PATH = os.path.join(os.path.dirname(__file__), "schema.sql")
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
            "text": normalize_text(p["text"]),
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
        return dict(row) if row else None
    finally:
        conn.close()


def count_claims(path: str) -> int:
    conn = connect(path)
    try:
        return int(conn.execute("SELECT COUNT(*) FROM claims").fetchone()[0])
    finally:
        conn.close()


def table_info(path: str) -> list[dict]:
    """PRAGMA table_info(claims)：交付时要贴原文的那个。"""
    conn = connect(path)
    try:
        return [dict(r) for r in conn.execute("PRAGMA table_info(claims)").fetchall()]
    finally:
        conn.close()
