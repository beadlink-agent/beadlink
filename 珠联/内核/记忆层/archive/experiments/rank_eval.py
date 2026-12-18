"""Ranking stress test: 20 real facts hidden among 200 look-alike decoys.

The 400-token L2 budget only fits ~12 facts, so recall has to *choose*. Decoys use
the same sentence templates with different projects — exactly what nomic embeds
almost identically. We check whether the one fact that answers the probe survives
the top-k cut.
"""
import json
import os
import random
import sys
import time

import config
import memory
from store import Store

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)

import mem_eval  # noqa: E402  (reuses the probe set and fact seeds)

DB = os.path.join(config.ROOT, "data", "rank_eval.db")

DECOY_TOPICS = ["Atlas", "Borealis", "Cobalt", "Dune", "Ember", "Falcon", "Garnet",
                "Harbor", "Iris", "Jade", "Kestrel", "Lumen", "Mica", "Nimbus", "Onyx"]
DECOY_VALUES = ["MySQL 8", "Django", "React 18", "Kafka", "GCP 东京", "ClickHouse",
                "每月 3000 元", "6 人", "2026-06-01", "Sentry", "每月第二个周五",
                "SLS", "GitHub Actions"]


def build(store, n_decoys=180, seed=7):
    store.clear()
    rnd = random.Random(seed)
    now = time.strftime("%Y-%m-%dT%H:%M:%S")
    for i, (subj, pred, obj, text, kind, imp) in enumerate(mem_eval.FACTS):
        ts = f"2026-{(i % 12) + 1:02d}-{(i * 3) % 27 + 1:02d}T09:00:00"
        store.add_fact(ts, text, topic="Orion", subject=subj, predicate=pred, obj=obj,
                       kind=kind, session="past", turn=i, importance=imp)
    for i in range(n_decoys):
        topic = rnd.choice(DECOY_TOPICS)
        value = rnd.choice(DECOY_VALUES)
        pred = rnd.choice(["数据库", "后端框架", "前端框架", "预算", "团队规模", "上线时间",
                           "监控方案", "部署环境", "缓存"])
        text = f"{topic} 项目的{pred}是 {value}"
        ts = f"2025-{(i % 12) + 1:02d}-{(i % 27) + 1:02d}T09:00:00"
        store.add_fact(ts, text, topic=topic, subject=f"{topic} 项目", predicate=pred,
                       obj=value, kind="fact", session="past", turn=100 + i,
                       importance=0.3)
    store.set_l1("- 用户叫老许，中文交流", now)
    return store.stats()


def main():
    if os.path.exists(DB):
        os.remove(DB)
    store = Store(DB)
    print("seeded:", json.dumps(build(store), ensure_ascii=False), flush=True)

    hit, rows = 0, []
    for q, keys in mem_eval.PROBES + mem_eval.CONFLICT_PROBES:
        m = memory.recall(store, "normal", "compact", q, "memo")
        ok = all(k in m["text"] for k in keys)
        hit += ok
        rows.append({"q": q, "found": ok, "facts": m["n_facts"], "tokens": m["tokens"]})
        print(f"{'FOUND' if ok else 'MISS '} facts={m['n_facts']:<3} tokens={m['tokens']:<4} {q}",
              flush=True)
    n = len(rows)
    print(json.dumps({"n": n, "hit": round(hit / n, 3), "facts_in_db": store.fact_count()},
                     ensure_ascii=False))
    with open(os.path.join(config.ROOT, "data", "rank_eval_result.json"), "w",
              encoding="utf-8") as f:
        json.dump({"hit": hit / n, "rows": rows}, f, ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
