"""Tier router: base tier from the first turn, per-turn escalation, optional session lock."""
import re

import config


class SessionState:
    def __init__(self):
        self.base_tier = None
        self.locked = False
        self.turns = 0
        self.hits = 0
        self.streak = 0  # consecutive complex turns
        self.history = []  # (tier, mode, escalated)


def _hits(text):
    return [k for k in config.COMPLEX_KEYWORDS if k in text]


def classify_base(text: str) -> str:
    """Conservative first-turn classification: never start at easy unless clearly simple."""
    hits = _hits(text)
    long_text = len(text) > 60
    multi_part = bool(re.search(r"[，,、；;]\s*\S+[，,、；;]", text)) or text.count("？") + text.count("?") > 1
    if len(hits) >= 2 or (len(hits) >= 1 and long_text) or (multi_part and long_text):
        return "hard"
    if hits or long_text or multi_part:
        return "normal"
    return "easy"


def decide(state: SessionState, text: str):
    state.turns += 1
    if state.base_tier is None:
        state.base_tier = classify_base(text)

    hits = _hits(text)
    complex_turn = bool(hits) or len(text) > 80

    if complex_turn:
        state.hits += 1
        state.streak += 1
        # lock only after N *consecutive* complex turns, never on cumulative hits
        if config.LOCK_AFTER_STREAK and state.streak >= config.LOCK_AFTER_STREAK:
            state.locked = True
    else:
        state.streak = 0

    if state.locked:
        tier = "hard"
        mode = "long-context" if complex_turn else "compact"
    elif complex_turn:
        tier = config.ESCALATE[state.base_tier]
        mode = "long-context"
    else:
        tier = state.base_tier
        mode = "compact"

    # 原理1 hard constraint: long-context is never assigned to the easy tier
    if mode == "long-context" and tier == "easy":
        tier = "normal"

    state.history.append((tier, mode, complex_turn))
    return tier, mode


def shrink_for_degrade(tier: str, mode: str):
    """After a degrade, re-crop memory: a weaker model never receives a long context."""
    if tier != "hard":
        mode = "compact"
    return mode
