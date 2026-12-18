"""Judge 抽检表：分层抽 12 条（20%），跑一次 judge，生成人工核对表。

用法：python judge_sample.py [judge_model]
默认用 deepseek-chat（本地 7B judge 在 12 条上出现 3 次误判，见 data/judge_sample_qwen7b.md）。
"""
import json
import os
import sys

import config
import evaluator
from clients import DeepSeekClient, OllamaClient

model = sys.argv[1] if len(sys.argv) > 1 else "deepseek-chat"
SRC = os.environ.get("DBMT_SAMPLE_SRC") or os.path.join("data", "e2e_result.json")
tag = "deepseek" if "/" not in model else "qwen7b"
OUT = os.path.join("data", f"judge_sample_{tag}.md")

rows = json.load(open(SRC, encoding="utf-8"))["rows"]
by_cat = {}
for r in rows:
    by_cat.setdefault(r["cat"], []).append(r)

want = {"fact": 4, "change": 3, "history": 2, "cross": 1, "boundary": 2}
picked = []
for cat, n in want.items():
    picked.extend(by_cat.get(cat, [])[:n])
picked = picked[:12]

judge = DeepSeekClient(model) if "/" not in model else OllamaClient(model)
lines = [
    f"# Judge 抽检（12/60 = 20%，judge = {model}）",
    "",
    "最后一列留空，人工判断后填 对/错；与其前面两列（确定性判定 / judge 判定）对照即可。",
    "",
    "| # | 类别 | 问题 | 标准要点 | 模型答案 | 确定性判定 | judge 判定 | 你的判定 |",
    "|---|---|---|---|---|---|---|---|",
]
for i, r in enumerate(picked, 1):
    expected = "；".join(k.replace("|", " 或 ") for k in r["keys"]) if r["keys"] else "（应承认不知道）"
    det = "对" if (r.get("boundary_ok") if r["cat"] == "boundary" else r.get("strict")) else "错"
    jd = "err"
    for attempt in range(2):
        try:
            v = evaluator.judge(judge, r["q"], r["answer"], expected)
            jd = f"{v['score']:.1f}"
            break
        except Exception as e:
            jd = f"err:{str(e)[:30]}"
    ans = (r["answer"] or "").replace("\n", " ").replace("|", "／")
    q = r["q"].replace("|", "／")
    print(f"[{i:02d}] {r['id']} {r['cat']} judge={jd}", flush=True)
    lines.append(f"| {i} | {r['cat']} | {q} | {expected} | {ans} | {det} | {jd} |  |")

with open(OUT, "w", encoding="utf-8") as f:
    f.write("\n".join(lines) + "\n")

agree = []
for line in lines[4:]:
    cells = [c.strip() for c in line.strip("|").split("|")]
    if len(cells) >= 8 and cells[6].replace(".", "").isdigit():
        agree.append((float(cells[6]) >= 0.5) == (cells[5] == "对"))
print("agreement:", round(sum(agree) / len(agree), 3) if agree else "n/a", "n=", len(agree))
print("written:", OUT)
