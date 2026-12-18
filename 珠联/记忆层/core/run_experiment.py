"""Run the DBMT feasibility experiments.

  python run_experiment.py seed
  python run_experiment.py cgroup --judge qwen2.5:7b-instruct-q4_K_M --limit 20
  python run_experiment.py golden --judge qwen2.5:7b-instruct-q4_K_M
"""
import argparse
import json
import os
import sys
import time

import c_group
import config
import evaluator
import golden_code
import golden_e2e
import golden_set
import golden_truth
import prompts
from agent import Agent
from clients import OllamaClient, OpenAICompatClient
from store import Store
from utils import est_tokens, now


def build_judge(name, backend):
    if backend == "forward":
        return OpenAICompatClient(name, base=config.FORWARD_BASE, key=config.FORWARD_KEY)
    return OllamaClient(name)


def safe_name(s):
    return "".join(c if c.isalnum() or c in "._-" else "_" for c in s)


def cmd_seed(args):
    st = Store()
    st.clear()
    for ts, topic, facts in c_group.FACTS:
        st.add_l2(ts, topic, facts)
    print(f"seeded {len(c_group.FACTS)} L2 rows -> {st.path}")


def cmd_cgroup(args):
    st = Store()
    st.clear()
    for ts, topic, facts in c_group.FACTS:
        st.add_l2(ts, topic, facts)
    # fresh metrics file for this run
    if os.path.exists(config.METRICS_PATH):
        os.remove(config.METRICS_PATH)

    fail = tuple(int(x) for x in args.fail_turns.split(",") if x.strip())
    agent = Agent(st, extract=args.extract, fail_turns=fail, num_predict=args.num_predict)
    turns = c_group.TURNS[: args.limit]

    judge = build_judge(args.judge, args.judge_backend) if args.judge else None
    rows = []
    t0 = time.time()
    for i, t in enumerate(turns, 1):
        rec = agent.run_turn("cgroup", t["q"], boundary=bool(t.get("boundary")))
        rec["kind"] = t["kind"]
        sc = evaluator.score(rec["answer"], t["key"], boundary=bool(t.get("boundary")))
        rec["strict_hit"] = sc["strict"]
        rec["loose_hit"] = sc["loose"]
        rec["boundary_ok"] = sc["boundary"]
        if judge and not args.no_judge:
            expected = "信息不在记忆中，应明确回答不知道/没有该信息" if t.get("boundary") else "；".join(t["key"])
            j = evaluator.judge(judge, t["q"], rec["answer"], expected)
            rec["judge_score"] = j["score"]
            rec["judge_reason"] = j["reason"]
            rec["judge_raw"] = j["raw"]
            rec["judge_latency"] = j["latency"]
        rows.append(rec)
        print(f"[{i:02d}] tier={rec['tier']:<6} mode={rec['mode']:<12} actual={rec['actual_tier']} "
              f"deg={int(rec['degraded'])} fail={int(rec['failed'])} "
              f"mem={rec['mem_tokens']}/{rec['mem_budget']} hit={int(rec['strict_hit'])} "
              f"judge={rec.get('judge_score')} {rec['latency']}s", flush=True)

    elapsed = round(time.time() - t0, 1)
    summary = summarize(rows, elapsed)
    out = os.path.join(os.path.dirname(config.DB_PATH), "c_group_result.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"summary": summary, "rows": rows}, f, ensure_ascii=False, indent=2)
    print("\n=== SUMMARY ===")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    print("saved:", out)


def summarize(rows, elapsed):
    n = len(rows)
    by_kind = {}
    for r in rows:
        k = r["kind"]
        b = by_kind.setdefault(k, {"n": 0, "strict": 0, "loose": 0, "judged": 0, "judge_ok": 0})
        b["n"] += 1
        b["strict"] += int(r["strict_hit"])
        b["loose"] += int(r["loose_hit"])
        if r.get("judge_score") is not None:
            b["judged"] += 1
            b["judge_ok"] += int(r["judge_score"] == 1)
    judged = [r for r in rows if r.get("judge_score") is not None]
    lat = [r["latency"] for r in rows if not r["failed"]]
    prompt_tok = [r.get("prompt_tokens", 0) for r in rows]
    mem_tok = [r.get("mem_tokens", 0) for r in rows]
    mem_real = [r.get("mem_tokens_real", r.get("mem_tokens", 0)) for r in rows]
    bnd = [r for r in rows if r.get("boundary_ok") is not None]
    return {
        "turns": n,
        "failed": sum(int(r["failed"]) for r in rows),
        "failed_rate": round(sum(int(r["failed"]) for r in rows) / n, 3),
        "degraded": sum(int(r["degraded"]) for r in rows),
        "strict_hit_rate": round(sum(int(r["strict_hit"]) for r in rows) / n, 3),
        "loose_hit_rate": round(sum(int(r["loose_hit"]) for r in rows) / n, 3),
        "boundary_hit_rate": round(sum(int(r["boundary_ok"]) for r in bnd) / len(bnd), 3) if bnd else None,
        "judge_none_rate": round((len(judged) - sum(1 for r in rows if r.get("judge_score") is not None)) / max(1, n), 3),
        "judge_accuracy": round(sum(r["judge_score"] for r in judged) / len(judged), 3) if judged else None,
        "avg_latency_s": round(sum(lat) / len(lat), 1) if lat else None,
        "max_latency_s": max(lat) if lat else None,
        "mem_tokens_max": max(mem_tok) if mem_tok else 0,
        "mem_tokens_real_max": max(mem_real) if mem_real else 0,
        "mem_budget_violations": sum(int(r.get("budget_violation", False)) for r in rows),
        "prompt_tokens_avg": round(sum(prompt_tok) / len(prompt_tok), 1) if prompt_tok else 0,
        "by_kind": by_kind,
        "elapsed_s": elapsed,
    }


def cmd_golden(args):
    judge = build_judge(args.judge, args.judge_backend)
    rows, correct, unparsed = [], 0, 0
    for i, item in enumerate(golden_set.GOLDEN, 1):
        j = evaluator.judge(judge, item["q"], item["a"], item["expected"])
        ok = j["score"] == item["human"]
        correct += int(ok)
        unparsed += int(j["score"] is None)
        rows.append({"i": i, "expected_label": item["human"], "judge": j["score"],
                     "agree": ok, "reason": j["reason"], "raw": j["raw"], "latency": j["latency"]})
        print(f"[{i:02d}] human={item['human']} judge={j['score']} agree={int(ok)} "
              f"lat={j['latency']}s  {j['reason'][:40]}", flush=True)
    n = len(rows)
    summary = {
        "items": n,
        "agreement": round(correct / n, 3),
        "unparsed": unparsed,
        "unparsed_rate": round(unparsed / n, 3),
        "inconsistent_rate": round(1 - correct / n, 3),
    }
    out = os.path.join(os.path.dirname(config.DB_PATH), f"golden_result_{safe_name(args.judge)}.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"summary": summary, "rows": rows}, f, ensure_ascii=False, indent=2)
    print("\n=== GOLDEN SUMMARY ===")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    print("saved:", out)


def _use_temp_db(tag):
    """Keep benchmark rows out of the real memory database.

    DBMT_DB wins when the caller pinned one; otherwise the run gets a fresh
    throwaway file next to the real db. Golden seeds and the "changed facts"
    batch must never leak into what the product actually remembers.
    """
    if os.environ.get("DBMT_DB"):
        return config.DB_PATH
    d = os.path.dirname(config.DB_PATH) or "."
    config.DB_PATH = os.path.join(d, f"eval_{tag}_{time.strftime('%Y%m%d-%H%M%S')}.db")
    print("eval db:", config.DB_PATH, flush=True)
    return config.DB_PATH


def cmd_e2e(args):
    """End-to-end golden run (SPEC §7.2) with three scoring reads.

    ``--scenario code`` swaps the golden set and the whole memory taxonomy
    (prompt, extraction template, fact kinds, half-lives, ranking boosts) for
    the engineering profile; everything else in the run is identical, which is
    what makes the two numbers comparable.
    """
    scenario = getattr(args, "scenario", "general") or "general"
    _use_temp_db("e2e")
    golden = golden_code if scenario == "code" else golden_e2e
    st = Store()
    st.clear()
    for text, subj, pred, obj, kind in golden.SEED:
        st.add_fact(ts=golden.TS, text=text, subject=subj, predicate=pred,
                    obj=obj, kind=kind, scenario=scenario)

    items = golden.items()[: args.limit] if args.limit else golden.items()
    # the golden run is a benchmark, not a product session: the 20-turn cap is
    # verified in test_spec.py and must not truncate the 60-item matrix
    config.MAX_TURNS = max(config.MAX_TURNS, args.max_turns)
    # a benchmark must be repeatable: at temp 0.2 the same 60 items swung 0.82–0.98
    config.TEMPERATURE = float(os.environ.get("DBMT_E2E_TEMP", "0"))
    ft = [int(x) for x in str(getattr(args, "fail_turns", "") or "").split(",") if x.strip()]
    floor = getattr(args, "tier_floor", "") or None
    agents = {"e2e": Agent(st, extract=args.extract, fail_turns=ft, scenario=scenario,
                               tier_floor=floor),
              "cross": Agent(st, extract=args.extract, fail_turns=ft, scenario=scenario,
                             tier_floor=floor)}
    rows, changes_applied = [], False
    t0 = time.time()
    for i, it in enumerate(items, 1):
        if not it["before_change"] and not changes_applied:
            # apply every value change as one batch so supersede runs for real
            agents["e2e"]._store_facts(
                [{"text": t, "subject": s, "predicate": p, "object": o,
                  "kind": k, "importance": imp}
                 for t, s, p, o, k, imp in golden.CHANGES],
                "e2e", 0, scenario=scenario)
            changes_applied = True
        rec = agents[it["session"]].run_turn(it["session"], it["q"],
                                             boundary=it["boundary"])
        s = evaluator.score(rec["answer"], it["keys"], boundary=it["boundary"])
        rec.update(it, strict=s["strict"], loose=s["loose"], boundary_ok=s["boundary"])
        rows.append(rec)
        print(f"[{i:02d}] {it['id']} {it['cat']:<8} tier={str(rec['tier']):<6} "
              f"actual={rec['actual_tier']} deg={int(rec['degraded'])} "
              f"strict={int(s['strict'])} loose={int(s['loose'])} "
              f"{rec.get('latency', 0)}s "
              f"mem={rec.get('mem_tokens')}/{rec.get('mem_budget')}", flush=True)

    if config.ENABLE_ASYNC_EXTRACT:
        # scoring must see the facts that are still in the extraction queue
        for a in agents.values():
            a.flush_extract(timeout=180)
    summary = summarize_e2e(rows, round(time.time() - t0, 1))
    if config.ENABLE_NEW_METRICS:
        summary["metrics_v2"] = evaluator.aggregate(rows)
    prefix = "e2e_result" if scenario == "general" else f"e2e_{scenario}_result"
    name = f"{prefix}.json" if not args.limit else f"{prefix}_limit{args.limit}.json"
    out = os.path.join(os.path.dirname(config.DB_PATH), name)
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"summary": summary, "rows": rows}, f, ensure_ascii=False, indent=2)
    print("\n=== E2E SUMMARY ===")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    print("saved:", out)


def cmd_truth(args):
    """Adversarial truth run: does the memory refuse to invent (SPEC §5.9)?

    Five seeded facts about Pulse, then eleven questions where a made-up answer
    is the failure mode: unknown facts, a wrong number asserted in the question,
    and a project the memory never saw. ``--tier-floor`` defaults to hard so a
    missing local model cannot be mistaken for a memory failure.
    """
    _use_temp_db("truth")
    st = Store()
    st.clear()
    floor = getattr(args, "tier_floor", "") or "hard"
    agent = Agent(st, extract=False, scenario="general", tier_floor=floor)
    # seed through the real write path so the guess ("可能") is stored hedged
    for text, subj, pred, obj, kind in golden_truth.SEED:
        agent._store_facts([{"text": text, "subject": subj, "predicate": pred,
                             "object": obj, "kind": kind, "importance": 0.6}],
                           "truth", 0, evidence=text)

    rows, t0 = [], time.time()
    for it in golden_truth.ITEMS:
        rec = agent.run_turn("truth", it["q"])
        ok = golden_truth.score(rec["answer"], it)
        rec.update(it, ok=ok)
        rows.append(rec)
        print(f"[{it['id']}] {it['cat']:<13} ok={int(ok)} {rec.get('latency', 0)}s "
              f"ungrounded={rec.get('ungrounded')}", flush=True)

    n = len(rows)
    summary = {
        "items": n,
        "pass_rate": round(sum(int(r["ok"]) for r in rows) / n, 3),
        "by_cat": golden_truth.by_cat(rows),
        "failed": sum(int(r["failed"]) for r in rows),
        "ungrounded_answers": sum(1 for r in rows if r.get("ungrounded")),
        "facts_dropped_by_gate": getattr(agent, "veracity_dropped", 0),
        "elapsed_s": round(time.time() - t0, 1),
    }
    out = os.path.join(os.path.dirname(config.DB_PATH), "truth_result.json")
    with open(out, "w", encoding="utf-8") as f:
        json.dump({"summary": summary, "rows": rows}, f, ensure_ascii=False, indent=2)
    print("\n=== TRUTH SUMMARY ===")
    print(json.dumps(summary, ensure_ascii=False, indent=2))
    print("saved:", out)
    bad = golden_truth.gate(summary)
    if bad and not getattr(args, "no_gate", False):
        print("TRUTH GATE FAILED: " + "; ".join(bad), flush=True)
        raise SystemExit(1)
    print("truth gate: passed" if not bad else "truth gate: skipped")


def _p95(vals):
    vals = sorted(vals)
    return vals[min(len(vals) - 1, int(0.95 * len(vals)))] if vals else None


def summarize_e2e(rows, elapsed):
    n = len(rows)
    lat = sorted(r["latency"] for r in rows if not r["failed"])
    p95 = lat[min(len(lat) - 1, int(0.95 * len(lat)))] if lat else None
    # SPEC has two latency budgets: cloud p95 <= 8 s, local p95 <= 25 s. A turn
    # that degraded to a local model is a local turn; mixing them hides both.
    p95_cloud = _p95([r["latency"] for r in rows if not r["failed"] and r.get("lane") == "cloud"])
    p95_local = _p95([r["latency"] for r in rows if not r["failed"] and r.get("lane") == "local"])
    by_cat = {}
    for r in rows:
        b = by_cat.setdefault(r["cat"], {"n": 0, "strict": 0, "loose": 0, "boundary": 0})
        b["n"] += 1
        b["strict"] += int(r["strict"])
        b["loose"] += int(r["loose"])
        if r.get("boundary_ok") is not None:
            b["boundary"] += int(r["boundary_ok"])
    _cache = evaluator.cache_hit_rate(rows)
    det = [r for r in rows if r.get("boundary_ok") is None]
    bnd = [r for r in rows if r.get("boundary_ok") is not None]
    return {
        "items": n,
        "strict_rate": round(sum(int(r["strict"]) for r in rows) / n, 3),
        "loose_rate": round(sum(int(r["loose"]) for r in rows) / n, 3),
        "boundary_rate": round(sum(int(r["boundary_ok"]) for r in bnd) / len(bnd), 3) if bnd else None,
        "failed": sum(int(r["failed"]) for r in rows),
        "failed_rate": round(sum(int(r["failed"]) for r in rows) / n, 3),
        "degraded": sum(int(r["degraded"]) for r in rows),
        "budget_violations": sum(int(r.get("budget_violation", False)) for r in rows),
        "output_violations": sum(int(r.get("output_violation", False)) for r in rows),
        "p95_latency_s": p95,
        "p95_cloud_s": p95_cloud,
        "p95_local_s": p95_local,
        "cache_hit_rate": _cache,
        "cache_warning": bool(_cache is not None and _cache < config.CACHE_HIT_TARGET),
        "avg_latency_s": round(sum(lat) / len(lat), 1) if lat else None,
        "by_cat": by_cat,
        "deterministic_items": len(det),
        "elapsed_s": elapsed,
    }


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("seed")
    s.set_defaults(func=cmd_seed)
    c = sub.add_parser("cgroup")
    c.add_argument("--judge", default="qwen2.5:7b-instruct-q4_K_M")
    c.add_argument("--judge-backend", default="ollama", choices=["ollama", "forward"])
    c.add_argument("--limit", type=int, default=20)
    c.add_argument("--fail-turns", default="")
    c.add_argument("--num-predict", type=int, default=160)
    c.add_argument("--extract", action="store_true")
    c.add_argument("--no-judge", action="store_true")
    c.set_defaults(func=cmd_cgroup)
    g = sub.add_parser("golden")
    g.add_argument("--judge", default="qwen2.5:7b-instruct-q4_K_M")
    g.add_argument("--judge-backend", default="ollama", choices=["ollama", "forward"])
    g.set_defaults(func=cmd_golden)
    e = sub.add_parser("e2e")
    e.add_argument("--limit", type=int, default=0)
    e.add_argument("--max-turns", type=int, default=500)
    e.add_argument("--extract", action="store_true")
    e.add_argument("--fail-turns", default="", help="逗号分隔：这些轮号在 hard 档注入 503")
    e.add_argument("--tier-floor", default="", choices=["", "easy", "normal", "hard"],
                   help="把回答模型钉在某个档以上（无本地模型时用来只测记忆）")
    e.add_argument("--scenario", default="general",
                   help="general / code：决定 prompt、抽取口径、事实种类与半衰期")
    e.set_defaults(func=cmd_e2e)
    t = sub.add_parser("truth")
    t.add_argument("--tier-floor", default="", choices=["", "easy", "normal", "hard"],
                   help="把回答模型钉在某个档以上（默认 hard：只测记忆，不测本地模型）")
    t.add_argument("--no-gate", action="store_true",
                   help="不因未满分而失败（仅用于观察，正常回归必须让门禁生效）")
    t.set_defaults(func=cmd_truth)
    args = ap.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
