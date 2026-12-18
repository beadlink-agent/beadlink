"""Memory maintenance + inspection CLI (the "sleep" pass of the tiered memory).

  python memory_cli.py stats
  python memory_cli.py facts [--kind decision]
  python memory_cli.py recall "Orion 的预算多少" [--mode long-context]
  python memory_cli.py remember "Orion 项目每周五发版" --subject "Orion 项目" --predicate "发版日"
  python memory_cli.py consolidate [--merge-threshold 0.95] [--prune-days 180]
"""
import argparse
import json
import os
import time

import config
import embed
import memory
from clients import OpenAICompatClient
from store import Store, object_similarity


def cmd_stats(store, args):
    print(json.dumps(store.stats(), ensure_ascii=False, indent=2))


def cmd_facts(store, args):
    rows = [f for f in store.active_facts(limit=500) if not args.kind or f["kind"] == args.kind]
    for f in rows:
        print(f"#{f['id']:<4} [{f['kind']:<10}] {f['ts'][:10]}  {f['text']}")
    print(f"\n{len(rows)} active facts")


def cmd_recall(store, args):
    m = memory.recall(store, "normal", args.mode, args.query, args.session)
    print(f"blocks={m['blocks']} tokens={m['tokens']}/{m['budget']} facts={m['n_facts']} l3={m['n_l3']}\n")
    print(m["text"])


def cmd_remember(store, args):
    vec = embed.embed_one(args.text, "doc") if embed.enabled() else None
    dup, how = store.find_duplicate(args.text, vec, args.kind)
    if dup:
        print(f"already known (#{dup}, {how})")
        return
    fid = store.add_fact(ts=time.strftime("%Y-%m-%dT%H:%M:%S"), text=args.text,
                         topic=args.subject or "", subject=args.subject or "",
                         predicate=args.predicate or "", kind=args.kind,
                         importance=args.importance, source="manual", vec=vec)
    print(f"stored #{fid}")


def cmd_purge(store, args):
    """Delete stored memory (SPEC §6.4). No filters = wipe everything."""
    if not args.session and not args.before and not args.yes:
        print("refusing to wipe all memory without --yes")
        return
    counts = store.purge(session=args.session or None, before=args.before or None)
    print(json.dumps({"removed": counts, "stats": store.stats()},
                     ensure_ascii=False, indent=2))


def cmd_consolidate(store, args):
    """Merge near-duplicates, flush stale low-value facts, rebuild L1."""
    facts = store.active_facts(limit=2000)
    merged = pruned = 0

    # 1) near-duplicate merging: same slot with an agreeing value, or近 identical text
    facts = sorted(store.active_facts(limit=2000), key=lambda f: (-f["importance"], -f["id"]))
    gone = set()
    for i, a in enumerate(facts):
        if a["id"] in gone:
            continue
        for b in facts[i + 1:]:
            if b["id"] in gone or a["kind"] != b["kind"]:
                continue
            same_slot = (a["subject"] and a["subject"] == b["subject"]
                         and a["predicate"] and a["predicate"] == b["predicate"]
                         and object_similarity(a["object"], b["object"]) >= 0.8)
            same_text = (a["vec"] and b["vec"]
                         and embed.cosine(a["vec"], b["vec"]) >= 0.995
                         and object_similarity(a["object"], b["object"]) >= 0.8)
            if same_slot or same_text:
                store.supersede(b["id"], a["id"])
                gone.add(b["id"])
                merged += 1

    # 2) prune: old + low importance + never superseded
    cutoff = time.time() - args.prune_days * 86400
    for f in store.active_facts(limit=2000):
        try:
            ts = time.mktime(time.strptime(f["ts"][:19], "%Y-%m-%dT%H:%M:%S"))
        except Exception:
            continue
        if ts < cutoff and f["importance"] < 0.35 and f["kind"] == "fact":
            store.db.execute("UPDATE facts SET status='archived' WHERE id=?", (f["id"],))
            pruned += 1
    store.db.commit()

    # 3) rebuild L1 with the hard tier (it is the quality ceiling)
    if args.skip_l1:
        print(json.dumps({"merged": merged, "pruned": pruned,
                          "active": store.fact_count(), "l1": store.get_l1()},
                         ensure_ascii=False, indent=2))
        return
    client = OpenAICompatClient(config.TIER_MODEL["hard"], base=config.FORWARD_BASE,
                                key=config.FORWARD_KEY)
    listing = "\n".join(f"- {f['text']}" for f in store.active_facts(limit=40)[:24]) or "（暂无）"
    import prompts
    try:
        r = client.chat([{"role": "user", "content": prompts.render(
            prompts.L1_PROFILE, old=store.get_l1() or "（无）", facts=listing)}],
            num_predict=config.L1_PREDICT,
            timeout=config.EXTRACT_DEADLINE_LOCAL,
            deadline=config.EXTRACT_DEADLINE_LOCAL)
        if r["text"].strip():
            store.set_l1(r["text"].strip()[:400], time.strftime("%Y-%m-%dT%H:%M:%S"))
    except Exception as e:                    # quota/offline must not undo the merge pass
        print(f"! L1 rebuild skipped: {e}")

    print(json.dumps({"merged": merged, "pruned": pruned,
                      "active": store.fact_count(), "l1": store.get_l1()},
                     ensure_ascii=False, indent=2))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=config.DB_PATH)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sub.add_parser("stats").set_defaults(func=cmd_stats)
    f = sub.add_parser("facts")
    f.add_argument("--kind", default="")
    f.set_defaults(func=cmd_facts)
    r = sub.add_parser("recall")
    r.add_argument("query")
    r.add_argument("--mode", default="long-context", choices=["compact", "long-context"])
    r.add_argument("--session", default="default")
    r.set_defaults(func=cmd_recall)
    m = sub.add_parser("remember")
    m.add_argument("text")
    m.add_argument("--subject", default="")
    m.add_argument("--predicate", default="")
    m.add_argument("--kind", default="fact")
    m.add_argument("--importance", type=float, default=0.6)
    m.set_defaults(func=cmd_remember)
    c = sub.add_parser("consolidate")
    c.add_argument("--merge-threshold", type=float, default=0.95)
    c.add_argument("--prune-days", type=int, default=180)
    c.add_argument("--skip-l1", action="store_true", help="offline mode: merge+prune only")
    c.set_defaults(func=cmd_consolidate)
    p = sub.add_parser("purge")
    p.add_argument("--session", default="")
    p.add_argument("--before", default="", help="YYYY-MM-DD or full timestamp")
    p.add_argument("--yes", action="store_true", help="required for a full wipe")
    p.set_defaults(func=cmd_purge)
    args = ap.parse_args()
    store = Store(args.db)
    args.func(store, args)


if __name__ == "__main__":
    main()
