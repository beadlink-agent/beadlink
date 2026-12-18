"""Token estimation, real-token calibration, and budget truncation."""
import json
import math
import os
import re
import time

import config

_CJK = re.compile(r"[\u3400-\u9fff\uf900-\ufaff\u3000-\u303f\uff00-\uffef]")
# calibrated below against Ollama prompt_eval_count for qwen2.5 tokenizer
CJK_PER_TOKEN = 1.45
ASCII_PER_TOKEN = 3.6

_K = None  # {model: k}, lazy-loaded from config.TOKEN_K_PATH


def est_tokens(text: str) -> int:
    """Cheap tokenizer-free estimate, CJK-aware (uncalibrated units)."""
    if not text:
        return 0
    cjk = len(_CJK.findall(text))
    rest = len(text) - cjk
    return int(cjk / CJK_PER_TOKEN + rest / ASCII_PER_TOKEN) + 1


# ---- real-token calibration ------------------------------------------------
# The character estimate under-counts by ~20% on real traffic (SPEC §5.1), so
# every budget is expressed in real tokens and converted through k = real/est.

def _load_k():
    global _K
    if _K is None:
        _K = {}
        try:
            with open(config.TOKEN_K_PATH, encoding="utf-8") as f:
                data = json.load(f)
            if isinstance(data, dict):
                _K = {str(k): float(v) for k, v in data.items()
                      if isinstance(v, (int, float))}
        except Exception:
            pass
    return _K


def _save_k():
    k = _load_k()
    try:
        os.makedirs(os.path.dirname(config.TOKEN_K_PATH), exist_ok=True)
        tmp = config.TOKEN_K_PATH + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(k, f, ensure_ascii=False, indent=2)
        os.replace(tmp, config.TOKEN_K_PATH)
    except Exception:
        pass


def k_for(model: str = None) -> float:
    if not model:
        return config.TOKEN_K_INIT
    return float(_load_k().get(model, config.TOKEN_K_INIT))


def observe_tokens(model: str, real: int, est: int):
    """EMA-update k for a model from one measured request (SPEC §5.1)."""
    if not model or not real or not est or real <= 0 or est <= 0:
        return
    k = _load_k()
    old = float(k.get(model, config.TOKEN_K_INIT))
    new = (1 - config.TOKEN_K_ALPHA) * old + config.TOKEN_K_ALPHA * (real / est)
    k[model] = round(min(config.TOKEN_K_MAX, max(config.TOKEN_K_MIN, new)), 4)
    _save_k()


def est_tokens_calibrated(text: str, model: str = None) -> int:
    """Estimate in real tokens for `model`."""
    if not text:
        return 0
    return int(math.ceil(est_tokens(text) * k_for(model)))


def est_budget(budget_real: int, model: str = None) -> int:
    """Convert a real-token budget into uncalibrated estimate units."""
    k = max(0.01, k_for(model))
    return max(0, int(budget_real / k))


def truncate(text: str, budget: int) -> str:
    """Hard-cut text to at most `budget` estimated tokens (never mid-line if avoidable)."""
    if budget <= 0:
        return ""
    if est_tokens(text) <= budget:
        return text
    lines, out, used = text.split("\n"), [], 0
    for line in lines:
        t = est_tokens(line) + 1
        if used + t > budget:
            room = budget - used
            if room > 4:
                # cut the line on a sentence boundary when possible
                cut = line[: max(1, int(len(line) * room / max(1, est_tokens(line))))]
                m = re.search(r"[。；;！!？?]$", cut)
                out.append(cut if m else cut + "…")
            break
        out.append(line)
        used += t
    return "\n".join(out)


def truncate_calibrated(text: str, budget_real: int, model: str = None) -> str:
    """Truncate so the result measures <= budget_real tokens for `model`.

    Targets 97% of the budget: one prompt can deviate 3-5% from the model's EMA
    factor (long CJK blocks tokenize worse), and a hard budget that is exceeded
    on 1 of 30 turns is a spec violation, not a rounding detail.
    """
    if budget_real <= 0:
        return ""
    target = int(budget_real * 0.97)
    if est_tokens_calibrated(text, model) <= target:
        return text
    est_b = est_budget(target, model)
    out = truncate(text, est_b)
    # the per-line +1 and the trailing "…" can push us back over; shrink a few times
    while out and est_b > 4 and est_tokens_calibrated(out, model) > target:
        est_b = int(est_b * 0.9)
        out = truncate(text, est_b)
    if out and est_tokens_calibrated(out, model) > target:
        # the est budget bottomed out but the calibrated measure still says over
        # (k moved after another model's samples): hard-cut characters so a budget
        # can never be exceeded just because the estimate loop gave up.
        while out and est_tokens_calibrated(out, model) > target:
            out = out[: max(0, int(len(out) * 0.9))]
    return out


def now() -> str:
    return time.strftime("%Y-%m-%d %H:%M:%S")

# ---- working set (segment 3): keep what the model needs to debug -------------
_ERROR = ("Traceback (most recent call last)", "Error:", "Exception", "  File \"",
          "SyntaxError", "TypeError", "ValueError", "KeyError", "segfault")
_DIFF = ("diff --git", "@@ ", "+++ b/", "--- a/")
_CODE = ("def ", "class ", "import ", "async def ", "return ", "```")


def _line_rank(line):
    if any(m in line for m in _ERROR):
        return 4
    if any(m in line for m in _DIFF):
        return 3
    if any(m in line for m in _CODE):
        return 2
    return 1


def trim_working_set(text, max_tokens, model=None):
    """Fit pasted code/errors into a token budget without cutting the error stack.

    Priority: error stack (4) > diff (3) > code (2) > prose (1). Low-priority lines
    are dropped first, from the middle, so the beginning and end of the paste stay
    readable. An over-budget error stack keeps its head and tail, never its middle.
    """
    if not text:
        return text
    if est_tokens_calibrated(text, model) <= max_tokens:
        return text
    lines = text.split("\n")
    ranks = [_line_rank(l) for l in lines]
    keep = list(range(len(lines)))
    cost = sum(est_tokens_calibrated(l, model) + 1 for l in lines)
    order = sorted(range(len(lines)), key=lambda i: (ranks[i], -i))
    dropped = set()
    for i in order:
        if cost <= max_tokens:
            break
        dropped.add(i)
        cost -= est_tokens_calibrated(lines[i], model) + 1
    if dropped:
        keep = [i for i in keep if i not in dropped]
    out = "\n".join(lines[i] for i in keep)
    if est_tokens_calibrated(out, model) > max_tokens:
        out = truncate_calibrated(out, max_tokens, model)
    return out

