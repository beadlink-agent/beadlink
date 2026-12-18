"""Ebbinghaus forgetting curve for L2 facts.

Retention decays exponentially with time since the fact was last touched:

    R(t) = 0.5 ** (days_since_seen / half_life)

Two things make this more than a plain recency score:

* **half_life depends on the fact** — a constraint or a stated preference is
  worth recalling a year from now, a one-off event is not;
* **recall strengthens the trace** (the spacing effect): every time a fact is
  actually delivered to a model, its half-life grows. Re-reading it five
  minutes later must not count, so reinforcement has a cooldown.

Nothing here deletes anything. A faded fact drops in ranking and stops crowding
the block; it comes back the moment the query matches it strongly, and it stays
readable through /facts and the web UI. "Forgotten" is a ranking, not a delete —
the whole point of the store is that old values remain auditable.
"""
import datetime as _dt
import math

import scenario as _scenario

_PROFILE_CACHE = {}


def profile(scenario=None):
    """Resolve a scenario name (or a profile dict) to a cached profile.

    Caching matters: retention() runs for every active fact on every recall, and
    building a profile copies several containers.
    """
    if isinstance(scenario, dict):
        return scenario
    key = (scenario or _scenario.DEFAULT)
    prof = _PROFILE_CACHE.get(key)
    if prof is None:
        prof = _scenario.get(key)
        _PROFILE_CACHE[key] = prof
    return prof


# how long a fact of each kind survives without being touched, in days
BASE_HALF_LIFE = {
    "constraint": 120.0,
    "pref": 180.0,
    "decision": 90.0,
    "fact": 45.0,
    "event": 14.0,
}
DEFAULT_HALF_LIFE = 45.0

REPS_CAP = 8              # one more review stops helping after this many
COOLDOWN_HOURS = 6.0      # a second recall inside the cooldown is not a review
MAX_HALF_LIFE = 1095.0    # three years: beyond this the curve is a flat line

FRESH, FADING, FADED = 0.6, 0.2, 0.0   # bucket edges on R


def _parse(ts):
    if not ts:
        return None
    s = str(ts).strip().replace(" ", "T").replace("Z", "+00:00")
    try:
        d = _dt.datetime.fromisoformat(s)
    except ValueError:
        try:
            d = _dt.datetime.strptime(str(ts)[:10], "%Y-%m-%d")
        except ValueError:
            return None
    if d.tzinfo is not None:
        d = d.astimezone(_dt.timezone.utc).replace(tzinfo=None)
    return d


def _now(now=None):
    if isinstance(now, _dt.datetime):
        return now.replace(tzinfo=None)
    if now:
        return _parse(now) or _dt.datetime.utcnow()
    return _dt.datetime.utcnow()


def last_seen(fact):
    """The clock starts at the last review, not at the day it was first said."""
    return _parse(fact.get("last_seen")) or _parse(fact.get("ts"))


def half_life(fact, scenario=None):
    """Base life × what the fact is worth × how often it has been recalled."""
    table = profile(scenario).get("half_life") or BASE_HALF_LIFE
    base = table.get((fact.get("kind") or "").strip(), DEFAULT_HALF_LIFE)
    imp = fact.get("importance")
    imp = 0.5 if imp is None else float(imp)
    weight = 0.6 + 0.8 * max(0.0, min(1.0, imp))       # 0.6× .. 1.4×
    reps = max(0, min(REPS_CAP, int(fact.get("reps") or 0)))
    growth = 1.0 + 0.75 * reps                        # 1× .. 7×
    return min(MAX_HALF_LIFE, base * weight * growth)


def retention(fact, now=None, scenario=None):
    """R in (0, 1]: 1.0 right after a review, 0.5 one half-life later."""
    seen = last_seen(fact)
    if seen is None:
        return 0.5                                   # undated: neither fresh nor gone
    days = max(0.0, (_now(now) - seen).total_seconds() / 86400.0)
    hl = half_life(fact, scenario)
    if hl <= 0:
        return FADED
    return math.pow(0.5, days / hl)


def bucket(r):
    if r >= FRESH:
        return "fresh"
    if r >= FADING:
        return "fading"
    return "faded"


def buckets(facts, now=None, scenario=None):
    out = {"fresh": 0, "fading": 0, "faded": 0}
    total = 0.0
    for f in facts:
        r = retention(f, now, scenario)
        out[bucket(r)] += 1
        total += r
    out["avg"] = round(total / len(facts), 3) if facts else 0.0
    return out


def reinforce_due(fact, now=None):
    """Is this recall a *review* (spacing effect) or just a repeat?"""
    seen = _parse(fact.get("last_seen"))
    if seen is None:
        return True
    hours = (_now(now) - seen).total_seconds() / 3600.0
    return hours >= COOLDOWN_HOURS


def next_state(fact, now=None):
    """(reps, last_seen) after a successful recall."""
    reps = int(fact.get("reps") or 0)
    if not reinforce_due(fact, now):
        return reps, fact.get("last_seen")
    reps = min(REPS_CAP, reps + 1)
    stamp = _now(now).strftime("%Y-%m-%d %H:%M:%S")
    return reps, stamp


def explain(fact, now=None, scenario=None):
    """One line for the UI: '留存 62% · 半衰期 45 天 · 复习 2 次'."""
    r = retention(fact, now, scenario)
    return (f"留存 {r * 100:.0f}% · 半衰期 {half_life(fact, scenario):.0f} 天"
            f" · 复习 {int(fact.get('reps') or 0)} 次")
