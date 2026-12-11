"""写入口的校验：只此一份，库层 / API 层 / 导入口三处都调它。

为什么抽成一个纯函数而不是各层各写一遍：
2026-12-09 ag-114 的教训是「只在库层拦，异步入口绕过去」——校验一旦有两份，
迟早有一份漏字段，而漏的那份悄悄写进库，召回里永远看不见、也没人报错。

`validate_claim(payload, conn=None)` 返回 **一句人话错误**，合法时返回 None：
- 字段级校验不碰库，conn 为 None 时只查字段；
- 传了 conn 才做「同一段引文不许撑两个结论」这条跨行校验。
"""
from __future__ import annotations

import hashlib
import re

QUOTE_MAX = 400
CHECK_STATES = ("unchecked", "cross_checked", "two_sources")
_TRACE_RE = re.compile(r"^(cross_checked|two_sources)@(\d{4}-\d{2}-\d{2})#([0-9a-f]{16})$")
_DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")


def normalize_text(text: str) -> str:
    """断言归一化：全半角空白压成一个、去首尾、转小写。
    只做这三件事——改写措辞会让「同一条断言」认不出来，那正是 claim_hash 要用的地方。"""
    return re.sub(r"\s+", " ", str(text or "")).strip().lower()


def claim_hash(text: str) -> str:
    """断言指纹（16 位），认「断言」不认「引文」。"""
    return hashlib.sha1(normalize_text(text).encode("utf-8")).hexdigest()[:16]


def quote_hash(quote: str) -> str:
    """核对痕迹里记的那份「原文」的指纹（16 位）。原文一变，痕迹就对不上。"""
    return hashlib.sha1(str(quote or "").encode("utf-8")).hexdigest()[:16]


def check_state_trace(state: str, quote: str, date: str) -> str:
    """生成带痕迹的 check_state：`cross_checked@2026-12-11#<原文哈希>`。

    为什么要痕迹：`check_state` 若只是自己填个词，等于没核也能写「已核对」。
    痕迹里钉住「核对的那天 + 当时那份原文」，以后原文变了能一眼发现。
    """
    return f"{state}@{date}#{quote_hash(quote)}"


def validate_claim(payload: dict, conn=None) -> str | None:
    """返回错误人话，合法返回 None。字段名一律写进错误里，方便提审方自己改。"""
    p = payload or {}

    # 一、五个必填：空串与缺字段同等对待（库里不允许「出处是空」这种兜底）
    for field, label in (
        ("ref_id", "文献标识"),
        ("locator", "定位"),
        ("quote", "原文引用"),
        ("collected_at", "采集日期"),
        ("check_state", "核对状态"),
    ):
        if not str(p.get(field) or "").strip():
            return f"claim 必须带出处：{field}（{label}）为空"
    if not str(p.get("text") or "").strip():
        return "claim 必须带断言：text 为空"

    # 二、引文长度：超了直接拒收，不自动截断（截断会造出假引文）
    qlen = len(str(p["quote"]))
    if qlen > QUOTE_MAX:
        return (f"quote 太长：{qlen} 字符 > 上限 {QUOTE_MAX}，超出 {qlen - QUOTE_MAX} 字符；"
                f"请自己决定拆哪一句，不要交给自动截断")

    # 三、采集日期格式
    date = str(p["collected_at"]).strip()
    if not _DATE_RE.match(date):
        return f"collected_at 必须是 YYYY-MM-DD，收到 {date!r}"

    # 四、核对状态：说了「核对过」就必须带痕迹，且痕迹要对得上这份原文
    state = str(p["check_state"]).strip()
    if state == "unchecked":
        pass
    else:
        m = _TRACE_RE.match(state)
        if not m:
            return (f"check_state 不能自己填“{state}”：核对过要带痕迹，"
                    f"格式 `状态@YYYY-MM-DD#<原文哈希16位>`（用 check_state_trace() 生成）")
        if m.group(3) != quote_hash(str(p["quote"])):
            return "check_state 的痕迹对不上这份原文：原文改过了，或痕迹是别的引文的"

    # 五、同一段引文不许撑两个结论（跨行校验，需要库）
    if conn is not None:
        new_hash = claim_hash(str(p["text"]))
        rows = conn.execute(
            "SELECT id, claim_hash FROM claims WHERE quote = ?", (str(p["quote"]),)
        ).fetchall()
        for row in rows:
            if row[1] != new_hash:
                return (f"同一段引文已经支撑了另一条断言（id={row[0]}）；"
                        f"一段引文撑不起两个结论，请拆开引用段或合并结论")

    return None
