"""Interactive chat with the tiered-memory agent (the usable entry point).

  python chat.py                 # new session, memory on, extraction on
  python chat.py --session demo  # resume a named session
  python chat.py --no-extract    # read-only memory (nothing is written back)

In-chat commands:
  /facts [kind]   list active facts
  /history        show superseded (stale) facts
  /recall <q>     show the memory blocks a query would get (no model call)
  /stats          db counters
  /reset          clear this session's L3 tail (facts are kept)
  /quit
"""
import argparse
import json
import os
import sys
import time

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
os.chdir(here)

import agent
import config
import memory as memmod
from store import Store


def show_facts(store, kind=None):
    rows = [f for f in store.active_facts(limit=500) if not kind or f["kind"] == kind]
    if not rows:
        print("  (no facts yet)")
    for f in rows:
        print(f"  #{f['id']:<4} [{f['kind']:<10}] {f['ts'][:10]}  {f['text']}")
    print(f"  {len(rows)} active")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--session", default="default")
    ap.add_argument("--db", default=config.DB_PATH)
    ap.add_argument("--no-extract", action="store_true")
    ap.add_argument("--num-predict", type=int, default=None)
    ap.add_argument("--mode", choices=["auto", "compact", "long-context"], default=None,
                    help="覆盖路由器的记忆档位；auto = 历史比记忆块轻时只回放历史")
    args = ap.parse_args()

    os.makedirs(os.path.dirname(args.db), exist_ok=True)
    store = Store(args.db)
    bot = agent.Agent(store, extract=not args.no_extract, num_predict=args.num_predict)
    print(f"dbmt chat — session={args.session}  db={args.db}  mode={args.mode or 'router'}")
    print(f"tier: easy={config.TIER_MODEL['easy']} (local)  "
          f"normal={config.TIER_MODEL['normal']}  hard={config.TIER_MODEL['hard']}")
    print("命令：/facts /history /recall <q> /stats /reset /quit\n")

    while True:
        try:
            q = input("你 > ").strip()
        except (EOFError, KeyboardInterrupt):
            print()
            break
        if not q:
            continue
        if q in ("/help", "/?"):
            print("  /facts [kind]  /history  /recall <q>  /stats  /reset  /quit")
            continue
        if q in ("/quit", "/exit", ":q"):
            break
        if q == "/facts":
            show_facts(store)
            continue
        if q.startswith("/facts "):
            show_facts(store, q.split(None, 1)[1])
            continue
        if q == "/history":
            rows = store.db.execute(
                "SELECT id, ts, text, supersedes FROM facts WHERE status='superseded' ORDER BY id"
            ).fetchall()
            for r in rows:
                print(f"  #{r[0]} {r[1][:10]} {r[2]}")
            print(f"  {len(rows)} superseded")
            continue
        if q.startswith("/recall "):
            m = memmod.recall(store, q.split(None, 1)[1], args.mode or "compact",
                              session=args.session)
            print(f"blocks={m['blocks']} tokens={m['tokens']}/{m['budget']}\n{m['text']}\n")
            continue
        if q == "/stats":
            print(json.dumps(store.stats(), ensure_ascii=False, indent=2))
            continue
        if q == "/reset":
            store.db.execute("DELETE FROM l3 WHERE session=?", (args.session,))
            store.db.commit()
            print("  session tail cleared (facts kept)")
            continue

        t0 = time.time()
        try:
            rec = bot.run_turn(args.session, q, mode=args.mode)
        except Exception as e:
            print(f"  !! {type(e).__name__}: {str(e)[:200]}")
            continue
        ans = rec.get("answer", "")
        print(f"\n助手 > {ans}\n")
        print(f"  [{rec['tier']}/{rec['mode']} → {rec.get('actual_tier')}"
              f"{' degraded' if rec.get('degraded') else ''}"
              f"{' FAILED' if rec.get('failed') else ''}]"
              f" mem={rec.get('mem_tokens', 0)}tok prompt={rec.get('prompt_tokens', 0)}"
              f" facts+{rec.get('facts_written') or 0}"
              f" {time.time() - t0:.1f}s\n")


if __name__ == "__main__":
    main()
