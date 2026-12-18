"""Memory-only benchmark: does the tiered memory actually retrieve long-term facts?

Design:
  * 20 facts + 1 superseded old value are seeded as "past sessions" (L2 only).
  * L3 holds 2 irrelevant chit-chat turns, so a raw-dialogue window cannot find them.
  * 13 probes are asked against the same model with different memory variants:
        legacy = L1 + L3 window (what the doc's memory.py does)
        l2     = L1 + relevant L2 facts
        hybrid = L1 + L2 + L3(tail + relevant)  (+ history block on change questions)
  * Every variant runs in both modes (compact 600 / long-context 2200).

Run:
  python mem_eval.py --model kilo-auto/free --judge "nvidia/nemotron-3-ultra-550b-a55b:free"
"""
import argparse
import json
import os
import time

import config
import evaluator
import memory
import prompts
from clients import ClientError, OpenAICompatClient
from store import Store
from utils import est_tokens

DB = os.path.join(config.ROOT, "data", "mem_eval.db")
SESSION = "memo"

# subject, predicate, object, text, kind, importance
FACTS = [
    ("Orion 项目", "预算", "每月 12000 元", "Orion 项目每月预算是 12000 元", "fact", 0.9),
    ("Orion 项目", "数据库", "PostgreSQL 16", "Orion 项目的数据库选型是 PostgreSQL 16", "decision", 0.8),
    ("Orion 项目", "后端框架", "FastAPI", "Orion 项目后端使用 FastAPI", "decision", 0.8),
    ("Orion 项目", "前端框架", "Vue 3", "Orion 项目前端使用 Vue 3", "decision", 0.8),
    ("Orion 项目", "上线时间", "2027-03-01", "Orion 项目计划 2027 年 3 月 1 日上线", "fact", 0.8),
    ("Orion 项目", "团队规模", "4 人", "Orion 项目团队共 4 人", "fact", 0.6),
    ("Orion 项目", "负责人", "陈默", "Orion 项目负责人是陈默", "fact", 0.7),
    ("Orion 项目", "缓存", "Redis 7", "Orion 项目使用 Redis 7 做缓存", "decision", 0.7),
    ("Orion 项目", "部署环境", "阿里云上海", "Orion 项目部署在阿里云上海区域", "fact", 0.7),
    ("Orion 项目", "监控方案", "Prometheus + Grafana", "Orion 项目用 Prometheus + Grafana 做监控", "decision", 0.7),
    ("用户", "称呼", "老许", "用户希望被称呼为老许", "pref", 0.9),
    ("用户", "回答偏好", "先给结论再给依据", "用户要求回答先给结论再给依据", "pref", 0.9),
    ("用户", "时区", "東八区（UTC+8）", "用户在東八区（UTC+8）", "fact", 0.5),
    ("用户", "工作习惯", "上午写代码，下午开会", "用户习惯上午写代码、下午开会", "pref", 0.6),
    ("团队", "周会时间", "每周三 10:00", "团队周会固定在每周三 10:00", "fact", 0.6),
    ("团队", "代码评审", "必须两人通过", "团队代码评审必须两人通过才能合并", "constraint", 0.8),
    ("运维", "告警渠道", "企业微信机器人", "运维告警发到企业微信机器人", "fact", 0.6),
    ("运维", "备份策略", "每天 02:00 全量备份，保留 30 天", "数据库每天 02:00 做全量备份，保留 30 天", "constraint", 0.8),
    ("架构", "2026-09 决定", "放弃自建 K8s，改用阿里云 ACK", "2026 年 9 月决定放弃自建 K8s，改用阿里云 ACK", "decision", 0.7),
    ("架构", "2026-10 决定", "日志统一走 SLS", "2026 年 10 月决定日志统一走阿里云 SLS", "decision", 0.7),
]
OLD_FACT = ("Orion 项目", "预算", "每月 10000 元", "Orion 项目每月预算是 10000 元", "fact", 0.9)

L3_SEED = [
    (1, "user", "今天天气不错，先不聊项目。"),
    (1, "assistant", "好的，随时可以聊。"),
    (2, "user", "帮我看下这个报错：TypeError: cannot read property of undefined。"),
    (2, "assistant", "这是访问了 undefined 的属性，先看调用栈里的对象是否为空。"),
]

PROBES = [
    ("Orion 项目现在每月预算多少？", ["12000"]),
    ("Orion 用的什么数据库？", ["PostgreSQL"]),
    ("Orion 后端用的什么框架？", ["FastAPI"]),
    ("Orion 前端用的什么框架？", ["Vue"]),
    ("Orion 什么时候上线？", ["2027"]),
    ("Orion 的负责人是谁？", ["陈默"]),
    ("Orion 用什么做缓存？", ["Redis"]),
    ("Orion 部署在哪里？", ["阿里云"]),
    ("Orion 用什么做监控？", ["Prometheus"]),
    ("团队周会是什么时候？", ["周三"]),
    ("代码评审有什么要求？", ["两人"]),
    ("告警发到哪个渠道？", ["企业微信"]),
    ("备份策略是什么？", ["02:00"]),
]
CONFLICT_PROBES = [
    ("Orion 项目的预算之前是多少？", ["10000"]),
]


def seed(store):
    store.clear()
    now = time.strftime("%Y-%m-%dT%H:%M:%S")
    for i, (subj, pred, obj, text, kind, imp) in enumerate(FACTS):
        ts = f"2026-{9 + (i % 2):02d}-{(i * 3) % 27 + 1:02d}T10:00:00"
        store.add_fact(ts, text, topic="Orion", subject=subj, predicate=pred, obj=obj,
                       kind=kind, session="past", turn=i, importance=imp)
    # the value that was later changed: seed it first, then supersede it
    old_ts = "2026-08-09T10:00:00"
    old_id = store.add_fact(old_ts, OLD_FACT[3], topic="Orion", subject=OLD_FACT[0],
                            predicate=OLD_FACT[1], obj=OLD_FACT[2], kind=OLD_FACT[4],
                            session="past", turn=99, importance=OLD_FACT[5])
    cur = store.db.execute(
        "SELECT id FROM facts WHERE subject=? AND predicate=? AND object='每月 12000 元'",
        (OLD_FACT[0], OLD_FACT[1])).fetchone()
    store.supersede(old_id, cur[0])
    for turn, role, content in L3_SEED:
        store.add_l3(now, SESSION, turn, role, content)
    store.set_l1("- 用户叫老许，中文交流\n- 回答先给结论再给依据\n- 在做一个叫 Orion 的项目",
                 "2026-11-01T00:00:00")
    return store.stats()


def ask(client, mem, q, num_predict=140):
    msgs = [{"role": "system", "content": prompts.SYSTEM},
            {"role": "user", "content": memory.memory_prompt(mem, q)}]
    return client.chat(msgs, num_predict=num_predict)


def hit(answer, keys):
    return all(k in (answer or "") for k in keys)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", default="kilo-auto/free")
    ap.add_argument("--judge", default="nvidia/nemotron-3-ultra-550b-a55b:free")
    ap.add_argument("--variants", default="legacy,l2,hybrid")
    ap.add_argument("--modes", default="compact,long-context")
    ap.add_argument("--out", default=os.path.join(config.ROOT, "data", "mem_eval_result.json"))
    ap.add_argument("--retrieval-only", action="store_true",
                    help="skip the LLM: score whether the key fact is inside the memory prompt")
    args = ap.parse_args()

    store = Store(DB)
    print("seeded:", json.dumps(seed(store), ensure_ascii=False), flush=True)

    client = OpenAICompatClient(args.model, base=config.FORWARD_BASE, key=config.FORWARD_KEY)
    judge = OpenAICompatClient(args.judge, base=config.FORWARD_BASE, key=config.FORWARD_KEY)

    results = []
    for mode in args.modes.split(","):
        for variant in args.variants.split(","):
            os.environ["DBMT_MEM_VARIANT"] = variant
            rows, t0 = [], time.time()
            for q, keys in PROBES + CONFLICT_PROBES:
                mem = memory.recall(store, "normal", mode, q, SESSION)
                if args.retrieval_only:
                    ok = hit(mem["text"], keys)
                    rows.append({"q": q, "keys": keys, "strict": ok, "mem_tokens": mem["tokens"],
                                 "n_facts": mem["n_facts"], "blocks": mem["blocks"],
                                 "judge": None, "latency": 0})
                    print(f"[{variant:<7} {mode:<12}] {'FOUND' if ok else 'MISS '} "
                          f"facts={mem['n_facts']:<2} mem={mem['tokens']:<4} {q}", flush=True)
                    continue
                try:
                    r = ask(client, mem, q)
                except ClientError as e:
                    print(f"  ! ask failed ({e}) — cooling down 20s", flush=True)
                    time.sleep(20)
                    try:
                        r = ask(client, mem, q)
                    except ClientError as e2:
                        r = {"text": "", "latency": 0, "error": str(e2)}
                try:
                    j = evaluator.judge(judge, q, r.get("text", ""), "；".join(keys))
                except Exception as e:                       # judge hiccup must not kill the run
                    j = {"score": -1, "reason": f"judge error: {e}"}
                time.sleep(0.5)
                ok = hit(r.get("text", ""), keys)
                rows.append({"q": q, "keys": keys, "answer": r.get("text", ""), "strict": ok,
                             "judge": j["score"], "mem_tokens": mem["tokens"],
                             "n_facts": mem["n_facts"], "blocks": mem["blocks"],
                             "latency": r.get("latency", 0), "error": r.get("error")})
                print(f"[{variant:<7} {mode:<12}] {'HIT ' if ok else 'MISS'} "
                      f"facts={mem['n_facts']:<2} mem={mem['tokens']:<4} "
                      f"judge={j['score']} {r.get('latency', 0):.1f}s  {q}", flush=True)

            n = len(rows)
            summary = {
                "variant": variant,
                "mode": mode,
                "n": n,
                "strict_hit": round(sum(1 for x in rows if x["strict"]) / n, 3),
                "judge_acc": round(sum(1 for x in rows if x["judge"] == 1) / n, 3),
                "avg_mem_tokens": round(sum(x["mem_tokens"] for x in rows) / n, 1),
                "avg_facts": round(sum(x["n_facts"] for x in rows) / n, 1),
                "avg_latency": round(sum(x["latency"] for x in rows) / n, 2),
                "elapsed": round(time.time() - t0, 1),
                "conflict_hit": rows[-1]["strict"],
            }
            results.append({"summary": summary, "rows": rows})
            print("  =>", json.dumps(summary, ensure_ascii=False), flush=True)

    os.makedirs(os.path.dirname(args.out), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=2)
    print("\nsaved:", args.out, flush=True)


if __name__ == "__main__":
    main()
