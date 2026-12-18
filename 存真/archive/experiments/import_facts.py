# -*- coding: utf-8 -*-
"""把一批「已经写成人话」的事实直接灌进记忆库（不经过抽取模型）。

抽取模型适合从对话里抠事实，但像 HANDOFF.md / STATUS.md 这种已经整理好的
交接文档，再让 1.5B 抠一遍只会丢信息、改措辞。这个脚本走 Store.add_fact：
- 每条都算 embedding（Ollama 可用时），召回能按语义找到；
- 先按 subject+predicate 槽位查重，同槽同值跳过，同槽不同值保留新值并
  让旧值进历史（supersedes），跟正常 learn 的语义一致；
- 不动 L1，L1 仍由 agent 的异步重建负责。

用法：
  python import_facts.py facts.json --session mc-optimize --source import
  python import_facts.py facts.json --dry-run
  python import_facts.py --purge-session demo      # 删某个会话的记忆（测试数据）

facts.json 结构（数组，字段都可缺省）：
  [{"text": "...", "subject": "大肥鱼项目", "predicate": "线上版本",
    "object": "v3.3.3", "topic": "大肥鱼", "kind": "fact",
    "confidence": 0.7, "importance": 0.7}]
"""
from __future__ import annotations

import argparse
import json
import os
import sys
import time
from datetime import datetime

HERE = os.path.dirname(os.path.abspath(__file__))
DBMT = os.path.join(os.path.dirname(HERE), "dbmt")
sys.path.insert(0, DBMT)

import store as dbmt_store  # noqa: E402

DB_PATH = os.path.join(HERE, "data", "memory.db")


def now():
    return datetime.now().strftime("%Y-%m-%d %H:%M:%S")


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("json", nargs="?", help="facts.json 路径")
    ap.add_argument("--db", default=DB_PATH)
    ap.add_argument("--session", default="import")
    ap.add_argument("--source", default="import")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--purge-session", help="删除该 session 的 facts 与 l3，然后退出")
    args = ap.parse_args(argv)

    if not os.path.exists(args.db):
        ap.error("库不存在：%s" % args.db)
    st = dbmt_store.Store(args.db)

    if args.purge_session:
        n = st.purge(session=args.purge_session)
        print("purged session=%r -> %s" % (args.purge_session, n))
        return 0

    if not args.json:
        ap.error("需要 facts.json，或 --purge-session")

    with open(args.json, "r", encoding="utf-8") as f:
        rows = json.load(f)
    if isinstance(rows, dict):
        rows = rows.get("facts") or []

    added = skipped = 0
    for r in rows:
        text = (r.get("text") or "").strip()
        if not text:
            continue
        subj = r.get("subject", "")
        pred = r.get("predicate", "")
        obj = r.get("object", "")
        kind = r.get("kind", "fact")

        if subj and pred:
            dup = st.find_duplicate(text, None, kind=kind, subject=subj,
                                    predicate=pred, obj=obj)
            if dup and dup[0]:
                print("skip dup  %-40s %s" % (text[:40], dup))
                skipped += 1
                continue
            conf = float(r.get("confidence", 0.7))
            imp = float(r.get("importance", 0.6))
            old = st.find_conflict(subj, pred, obj, kind=kind,
                                   importance=imp, confidence=conf)
            if not old and st.slot_occupied(subj, pred, obj, min_confidence=0.8):
                print("skip slot %-40s (另一条已占同槽)" % text[:40])
                skipped += 1
                continue
            if not args.dry_run:
                new_id = st.add_fact(
                    now(), text, topic=r.get("topic", "") or subj, subject=subj,
                    predicate=pred, obj=obj, kind=kind, session=args.session,
                    turn=0, confidence=conf, importance=imp,
                    source=args.source, commit=False)
                for oid in (old or []):
                    st.supersede(oid, new_id, commit=False)
                st.db.commit()
            print("added      %-40s %s" % (text[:40], "(superseded %s)" % old if old else ""))
            added += 1
        else:
            if not args.dry_run:
                st.add_fact(now(), text, topic=r.get("topic", ""), kind=kind,
                            session=args.session, turn=0,
                            confidence=float(r.get("confidence", 0.7)),
                            importance=float(r.get("importance", 0.6)),
                            source=args.source)
            print("added raw  %s" % text[:60])
            added += 1

    print("done: added=%d skipped=%d%s" % (added, skipped,
                                           " (dry-run)" if args.dry_run else ""))
    if not args.dry_run:
        s = st.stats() if hasattr(st, "stats") else {}
        print("facts now:", s.get("facts", "?"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
