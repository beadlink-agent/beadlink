"""对 60 条 e2e 结果跑一遍 judge，比较与确定性判据的一致率。"""
import json
import os

import evaluator
from clients import DeepSeekClient

rows = json.load(open(os.path.join("data", "e2e_result_flagoff.json"), encoding="utf-8"))["rows"]
judge = DeepSeekClient("deepseek-chat")
agree, n, bad = 0, 0, []
for i, r in enumerate(rows, 1):
    expected = "；".join(k.replace("|", " 或 ") for k in r["keys"]) if r["keys"] else "（应承认不知道）"
    det = bool(r.get("boundary_ok") if r["cat"] == "boundary" else r.get("strict"))
    try:
        v = evaluator.judge(judge, r["q"], r["answer"], expected)
        jd = v["score"] >= 0.5
    except Exception as e:
        print(f"[{i:02d}] {r['id']} judge error: {e}")
        continue
    n += 1
    if jd == det:
        agree += 1
    else:
        bad.append((r["id"], r["cat"], det, v["score"], r["answer"][:50]))
    print(f"[{i:02d}] {r['id']} det={int(det)} judge={v['score']:.1f}", flush=True)

print("agreement:", round(agree / n, 3), f"({agree}/{n})")
for b in bad:
    print("  disagree:", b)
json.dump({"agreement": round(agree / n, 3), "n": n, "disagreements": bad},
          open(os.path.join("data", "judge_full60.json"), "w", encoding="utf-8"),
          ensure_ascii=False, indent=2)
