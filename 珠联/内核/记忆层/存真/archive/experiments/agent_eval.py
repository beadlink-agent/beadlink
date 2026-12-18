"""Agent-level memory eval: does the write path (extract -> facts -> supersede ->
history -> tail) actually make a later question answerable?

Runs a scripted 10-turn dialogue through the real Agent (so extraction, dedupe,
supersede all execute), then probes memory with 13 questions. Answering uses the
cloud lane with a local 7B fallback, so the eval survives a 429 storm; scoring is
literal substring matching, so no judge call and no extra quota is burned.
"""
import json
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
os.chdir(here)

import agent
import config
import memory as memmod
import prompts
from clients import AutoClient, OllamaClient, make_client
from store import Store

# answering must degrade, not fail: cloud first, local 7B after
def answer_client():
    lane = os.environ.get("DBMT_ANSWER", "auto")
    if lane == "easy":                 # 1.5B: fast, used when the cloud is 429ing
        return make_client("easy")
    if lane == "local7b":
        return OllamaClient("qwen2.5:7b-instruct-q4_K_M")
    return AutoClient(make_client("normal"), OllamaClient("qwen2.5:7b-instruct-q4_K_M"))


DIALOGUE = [
    "我们把 Orion 项目的预算定在每月 12000 元。",
    "数据库用 PostgreSQL 16，部署在阿里云上海。",
    "团队就 4 个人，负责人是林楠。",
    "打算 12 月 15 日上线，先灰度 10%，观察 48 小时。",
    "监控用 Prometheus + Grafana，告警推到钉钉。",
    "以后回答先给结论再给依据，称呼我老许就行。",
    "每周三上午开周会，记得提前发议程。",
    "预算改成每月 15000 元了，其他不变。",
    "数据库换成 MySQL 8，PostgreSQL 迁移太麻烦。",
    "负责人换成张磊，林楠去别的项目了。",
]

# (question, must-appear keys, name); empty keys = the answer must admit ignorance
PROBES = [
    ("Orion 项目的预算是多少？", ["15000"], "budget-now"),
    ("Orion 项目的预算之前是多少？", ["12000"], "budget-history"),
    ("Orion 现在用什么数据库？", ["MySQL"], "db-now"),
    ("数据库以前是什么？", ["PostgreSQL"], "db-history"),
    ("Orion 的负责人是谁？", ["张磊"], "owner-now"),
    ("Orion 部署在哪个云？", ["阿里云"], "deploy"),
    ("上线时间和灰度比例是多少？", ["12", "10%"], "rollout"),
    ("监控和告警用的什么？", ["Prometheus", "钉钉"], "monitor"),
    ("我应该怎么称呼你？", ["老许"], "pref-name"),
    ("我要求你回答时注意什么？", ["结论"], "pref-style"),
    ("我们周会什么时候开？", ["周三"], "meeting"),
    ("团队一共几个人？", ["4"], "team"),
    ("Orion 用的什么前端框架？", [], "boundary"),
]


def run(extract_tier="easy", db="data/_agent_eval.db"):
    os.environ["DBMT_EXTRACT_TIER"] = extract_tier
    config.EXTRACT_TIER = extract_tier
    p = os.path.join(here, db)
    if os.path.exists(p):
        os.remove(p)
    st = Store(p)
    bot = agent.Agent(st, extract=True, num_predict=120)
    for text in DIALOGUE:
        rec = bot.run_turn("eval", text)
        print(f"  turn{rec['turn']:>2} tier={rec['tier']:<6} facts={rec.get('facts_written')}"
              f" err={rec.get('extract_error')}")

    rows = []
    ans_client = answer_client()
    for q, keys, name in PROBES:
        m = memmod.recall(st, "normal", "compact", q, session="eval")
        r = ans_client.chat([{"role": "system", "content": prompts.SYSTEM},
                             {"role": "user", "content": memmod.memory_prompt(m, q)}],
                            num_predict=180)
        ans = r["text"]
        hit = all(k in ans for k in keys) if keys else any(
            w in ans for w in ("没有", "未", "不知道", "不涉及"))
        rows.append({"probe": name, "q": q, "hit": hit, "ans": ans[:200],
                     "mem_tokens": m["tokens"], "blocks": [b[0] for b in m["blocks"]]})
        print(f"{'OK  ' if hit else 'MISS'} {name:<14} {ans[:80]!r}")

    active = st.active_facts()
    sup = st.db.execute("SELECT COUNT(*) FROM facts WHERE status='superseded'").fetchone()[0]
    summary = {
        "extract_tier": extract_tier,
        "hit": round(sum(r["hit"] for r in rows) / len(rows), 3),
        "probes": len(rows),
        "facts_active": len(active),
        "facts_superseded": sup,
        "l1": st.get_l1(),
        "rows": rows,
    }
    with open(os.path.join(here, "data", "agent_eval_result.json"), "w", encoding="utf-8") as f:
        json.dump(summary, f, ensure_ascii=False, indent=2)
    print(json.dumps({k: v for k, v in summary.items() if k != "rows"},
                     ensure_ascii=False, indent=2))
    return summary


if __name__ == "__main__":
    run(sys.argv[1] if len(sys.argv) > 1 else "easy")
