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
# 切「实词」用：拉丁文与数字自成一个词，汉字连成一段（段内再切二元组）
_TOKEN_RE = re.compile(r"[a-z0-9]+|[\u4e00-\u9fff]+")
# 虚词不进「实词」集合。没有这两张表时，两段完全不相干的英文只要都出现 the / is 就能互相当出处，
# 这道闸在英文上等于没有。英文按整词剔，中文在切二元组之前按单字剔。
EN_STOPWORDS = frozenset((
    "the", "of", "in", "and", "a", "an", "is", "are", "to", "for", "on", "with",
    "that", "this", "by", "as", "at", "be", "or", "from", "it",
))
CJK_STOPCHARS = frozenset("的了是在和有与也就被")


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


def trace_quote_hash(state: str) -> str | None:
    """从 check_state 的痕迹里取出「核对时那份原文的哈希」；没有痕迹（unchecked 或自填词）返回 None。

    为什么敢用正则取：这个格式由 check_state_trace() 生成，写入口也只放行这一种形状，
    取不到就返回 None，绝不猜一个出来。
    """
    m = _TRACE_RE.match(str(state or "").strip())
    return m.group(3) if m else None


def content_tokens(sentence: str) -> set[str]:
    """把一段文字切成「实词」集合，用来判两份文字讲的是不是同一件事。

    切法三条：拉丁文与数字整词保留（长度 ≥2）；汉字切二元组（单字不算）；
    虚词一律不进集合（英文整词剔，中文按单字剔完再切二元组）。
    为什么不给中文上分词：没有词典也能切，而且两个字已经足够分开「名次」和「名字」。
    已知代价：英文引文 + 纯中文断言（术语也译了）会判成「没有共用实词」而拒收——
    这是这条闸买来的代价，取舍写在 README「引文与断言必须共用实词」一节。
    """
    tokens: set[str] = set()
    for run in _TOKEN_RE.findall(normalize_text(sentence)):
        if run[0].isascii():                      # 拉丁 / 数字：整词保留
            if len(run) >= 2 and run not in EN_STOPWORDS:
                tokens.add(run)
            continue
        # 汉字：先把虚词单字剔掉，再切二元组——留着它们会让「的倒」「是在」这种假词混进交集
        kept = "".join(ch for ch in run if ch not in CJK_STOPCHARS)
        for i in range(len(kept) - 1):
            tokens.add(kept[i:i + 2])
    return tokens


def shared_tokens(text: str, quote: str) -> set[str]:
    """断言与引文共用的实词；为空就说明这段引文跟这条断言对不上。"""
    return content_tokens(text) & content_tokens(quote)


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

    # 一之补：提交人、核对人都必填。第一版没有鉴权挡不住自己给自己签名，
    # 但至少要能查出来这条是谁提交、谁核的，自核的还要单独标记。
    for field, label in (("submitted_by", "提交人"), ("checked_by", "核对人")):
        if not str(p.get(field) or "").strip():
            return f"claim 必须写清{label}：{field} 为空"

    # 二、引文长度：超了直接拒收，不自动截断（截断会造出假引文）
    qlen = len(str(p["quote"]))
    if qlen > QUOTE_MAX:
        return (f"quote 太长：{qlen} 字符 > 上限 {QUOTE_MAX}，超出 {qlen - QUOTE_MAX} 字符；"
                f"请自己决定拆哪一句，不要交给自动截断")

    # 二之补：引文与断言至少共用一个实词。
    # 不强求互相包含（断言是规范化表述，常常不是原文子串，会误杀合法录入），
    # 但必须绑在一起，否则「随便贴一段真原文」就能给任何断言当出处。
    if not shared_tokens(str(p["text"]), str(p["quote"])):
        return ("quote 与 text 没有任何共用的实词：这段引文撑不起这条断言；"
                "请换一段真正支持它的原文，或在断言里保留原文的术语写法")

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
