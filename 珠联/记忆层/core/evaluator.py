"""Judge: score one answer against the reference points, with forgiving JSON parsing."""
import json
import re

import prompts


def parse(text: str):
    t = (text or "").strip()
    m = re.search(r"\{.*\}", t, re.S)
    if m:
        try:
            d = json.loads(m.group(0))
            s = d.get("score")
            if isinstance(s, str) and s.strip().isdigit():
                s = int(s)
            if s in (0, 1):
                return int(s), str(d.get("reason", ""))[:100]
        except Exception:
            pass
    if re.search(r'"score"\s*:\s*1|\bscore\b\s*[:：]\s*1', t):
        return 1, "regex"
    if re.search(r'"score"\s*:\s*0|\bscore\b\s*[:：]\s*0', t):
        return 0, "regex"
    if re.search(r"正确|判对|符合", t) and not re.search(r"错误|不符|判错", t):
        return 1, "keyword"
    if re.search(r"错误|判错|不符|编造", t):
        return 0, "keyword"
    return None, t[:80]


def judge(client, question, answer, expected, num_predict=120):
    msg = prompts.render(prompts.JUDGE, expected=expected, question=question, answer=answer)
    r = client.chat([{"role": "user", "content": msg}], json_mode=True,
                    num_predict=num_predict, temperature=0.0)
    score, reason = parse(r["text"])
    return {"score": score, "reason": reason, "raw": r["text"][:200], "latency": r["latency"]}


# ---- deterministic scoring (SPEC §7.1) ------------------------------------
# Three different questions were being answered by one string match: "did it
# recall everything", "did it recall anything", and "did it admit it does not
# know". A boundary answer that says "记忆里没有" used to count as wrong merely
# because the entity name was absent from the reply.
DENIALS = ("没有", "不知道", "不清楚", "未提及", "没提到", "没提过", "未记录",
           "无相关", "无法确定", "记不得", "暂无", "没有该", "不在记忆", "无从")


def boundary_ok(answer: str) -> bool:
    """A boundary item is correct iff the answer admits the gap."""
    a = (answer or "").strip()
    return any(d in a for d in DENIALS)


def score(answer: str, keys=(), boundary=False):
    """Return strict/loose/boundary flags for one deterministic item.

    A key may list alternatives with `|` ("12月20|12-20") so the same fact can
    be expressed the way a model actually writes it.
    """
    from c_group import norm
    a = norm(answer or "")
    groups = []
    for k in (keys or []):
        alts = [norm(x) for x in str(k).split("|") if x.strip()]
        if alts:
            groups.append(alts)
    if boundary:
        ok = boundary_ok(answer)
        return {"strict": ok, "loose": ok, "boundary": ok}
    strict = all(any(alt in a for alt in alts) for alts in groups)
    loose = any(any(alt in a for alt in alts) for alts in groups) if groups else True
    return {"strict": strict, "loose": loose, "boundary": None}

def cache_hit_rate(rows):
    """Provider prefix-cache hit ratio over the rows that report usage (segment 2).

    Returns None when no row carries cache accounting (e.g. the free forward lane
    does not return prompt_cache_*), so a report can say "not measured" instead of
    printing a misleading 0.
    """
    hit = sum(int(r.get("cache_hit_tokens") or 0) for r in rows)
    miss = sum(int(r.get("cache_miss_tokens") or 0) for r in rows)
    if hit + miss <= 0:
        return None
    return round(hit / (hit + miss), 3)


def aggregate(rows, baseline_tokens=None):
    """v2 metrics (segment 5). None means "not measurable on this lane", not zero."""
    lat = sorted(float(r.get("latency") or 0) for r in rows)
    def _pct(vals, q):
        return round(vals[min(len(vals) - 1, int(len(vals) * q))], 3) if vals else None
    n = len(rows) or 1
    strict = sum(1 for r in rows if r.get("strict"))
    trunc = sum(1 for r in rows if r.get("truncated"))
    hits = sum(int(r.get("cache_hit_tokens") or 0) for r in rows)
    miss = sum(int(r.get("cache_miss_tokens") or 0) for r in rows)
    used = sum(int(r.get("prompt_tokens") or 0) for r in rows)
    out = {
        "cache_hit_rate": round(hits / (hits + miss), 3) if (hits + miss) else None,
        "p95_latency_ms": int(_pct(lat, 0.95) * 1000) if lat else None,
        "first_pass_rate": round(strict / n, 3),
        "truncation_error_rate": round(trunc / n, 3),
        "net_token_efficiency": None,
        # this harness answers each item once; there is no rework loop to count
        "rework_rounds": None,
    }
    if baseline_tokens:
        out["net_token_efficiency"] = round((baseline_tokens - used) / max(1, strict), 1)
    return out
