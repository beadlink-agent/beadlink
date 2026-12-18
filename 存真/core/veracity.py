"""Door checks that keep the memory honest.

Everything here is mechanical — no model call, no network, microseconds — so it
can run on the write path of every fact and the read path of every answer.

The problem it addresses: the extractor is a *paraphraser*. Asked to turn
"预算改成 15000 了" into a triple it will happily emit 「预算上限为 20000」 when
the 1.5B misreads a digit, and once that sentence is stored it is quoted back as
if the user had said it. A memory that can be wrong once and never be
distinguished from a memory that was right is worse than no memory.

Two rules, deliberately conservative:

* numbers are hard evidence. A number that does not occur in the user's own
  sentence is an invention and the fact is refused.
* latin/technical entities (``pnpm-lock.yaml``, ``PostgreSQL``) are soft: a
  paraphrase may legitimately change them ("PG" -> "PostgreSQL"), so a missing
  entity only marks the fact as unverified, which the L2 renderer then says out
  loud instead of presenting a guess with the same confidence as a quote.

Question-shaped input never produces facts: "我们的预算是 15000 吗？" is a
question, and storing it as 「预算为 15000」 turns the assistant's own uncertainty
into a user statement.
"""

import re

# ---------------------------------------------------------------- numbers
_NUM = re.compile(r"(?<![\d.])(\d+(?:[.,]\d+)*)(\s*万|\s*亿)?")
_MULT = {"万": 10000.0, "亿": 100000000.0}

# --- entities (latin / dotted identifiers) -------------------------------
_LATIN = re.compile(r"[A-Za-z][A-Za-z0-9_.\-/+]{1,}")
_STOP = {
    "and", "the", "for", "with", "not", "but", "or", "of", "to", "in", "on",
    "is", "are", "was", "were", "be", "it", "this", "that", "as", "at", "by",
    "from", "we", "you", "they", "he", "she", "if", "so", "do", "does", "did",
    "can", "will", "would", "should", "must", "may", "might", "than", "then",
}

# --- hedges: the user was guessing, so the memory must not sound certain ---
_HEDGES = ("可能", "也许", "大概", "好像", "似乎", "应该是", "估计", "听说",
           "据说", "或许", "恐怕", "不确定", "记不清")

_QUESTION_HEAD = ("什么", "多少", "几", "是否", "是不是", "有没有", "谁", "哪里",
                  "哪个", "哪些", "怎么", "为什么", "能不能", "可不可以", "行不行",
                  "对不对", "吗")


def _canon(v):
    if v == int(v) and abs(v) < 1e15:
        return str(int(v))
    return ("%.6f" % v).rstrip("0").rstrip(".")


def numbers(text):
    """Every number in ``text``, canonicalised ("15,000" == "15000" == "1.5万")."""
    out = set()
    for m in _NUM.finditer(text or ""):
        raw = m.group(1).replace(",", "")
        mult = _MULT.get((m.group(2) or "").strip(), 1.0)
        try:
            out.add(_canon(float(raw) * mult))
        except ValueError:
            continue
    return out


def entities(text):
    return {t.lower() for t in _LATIN.findall(text or "") if t.lower() not in _STOP}


def is_question(text):
    t = (text or "").strip()
    if not t:
        return False
    if t.endswith(("?", "？")):
        return True
    return any(t.startswith(h) for h in _QUESTION_HEAD)


def _covered(tok, ev_low, ev_toks):
    if tok in ev_low:
        return True
    for t in ev_toks:
        # "pnpm" is evidence for "pnpm-lock.yaml"; "PostgreSQL" for "postgresql16"
        if len(t) >= 3 and (t in tok or (len(tok) >= 3 and tok in t)):
            return True
    return False


def check_fact(text, evidence, kind="fact"):
    """Decide whether ``text`` may be stored as something the user said.

    Returns ``{"ok", "reason", "hedged", "numbers", "entities"}``. ``ok=False``
    means the fact is refused; ``hedged=True`` (with ``ok=True``) means it is
    stored but must be rendered as unverified.
    """
    res = {"ok": True, "reason": "", "hedged": False, "numbers": [], "entities": []}
    ev = evidence or ""
    if not ev.strip():
        res.update(ok=False, reason="no_evidence")
        return res
    if is_question(ev):
        # the user asked, they did not state
        res.update(ok=False, reason="question_not_fact")
        return res

    invented = sorted(numbers(text) - numbers(ev))
    if invented:
        res.update(ok=False, reason="unsupported_number", numbers=invented)
        return res

    ev_low = ev.lower()
    ev_toks = {t.lower() for t in _LATIN.findall(ev)}
    missing = sorted(t for t in entities(text) if not _covered(t, ev_low, ev_toks))
    if missing:
        res["entities"] = missing
        res["hedged"] = True
        res["reason"] = "unverified_entity"
    if any(h in (text or "") for h in _HEDGES):
        res["hedged"] = True
        res["reason"] = res["reason"] or "hedged"
    return res


# ------------------------------------------------------------- answers
MIN_GROUND_NUMBER = 10.0


def ground_answer(answer, memory_text, question):
    """Numbers in the answer must come from the memory block or the question.

    Single digits are ignored: "3 个原因" and list markers are prose, not data.
    Anything larger is a claim, and a claim with no source is the hallucination
    this whole module exists to catch.
    """
    allowed = numbers(memory_text) | numbers(question)
    unsupported = sorted(
        (n for n in numbers(answer) - allowed if abs(float(n)) >= MIN_GROUND_NUMBER),
        key=lambda n: -abs(float(n)),
    )
    return {"ok": not unsupported, "numbers": unsupported}


def label(fact):
    """Suffix for an L2 line: say out loud that this one is a guess."""
    if fact.get("hedged"):
        return "（用户只是猜测，未确认）"
    return ""
