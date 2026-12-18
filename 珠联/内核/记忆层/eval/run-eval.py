# 存真记忆层的回归跑分。题库在 questions.json，判据也写在那里面。
#
# 为什么分成两半：检索归存真，判断归裁判。
# 裁判只拿「问题 + 召回来的材料」，看不到库里的正确答案，也不知道我期望什么答案。
# 它判的是「这些材料够不够回答问题」，不是「答得对不对」——这个判断它有资格做，
# 超出材料的东西它管不着，所以也不能让它顺手把题答了。
#
# 用法：
#   set DSH_SECRET_MODELGO_API_KEY 或从保险箱取，然后
#   python run-eval.py                跑全量 25 题
#   python run-eval.py --limit 5      只跑前 5 题（调脚本时用）
import json
import os
import sys
import time
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
BANK = os.path.join(HERE, "questions.json")
REPORTS = os.path.join(HERE, "reports")
RECALL_URL = "http://127.0.0.1:8890/api/recall"
BASE = "https://api.modelgo.ai/v1"

JUDGE_PROMPT = """你是一个严格的检索裁判。下面是一个问题，和系统从记忆库里找回来的若干条材料。

你只判一件事：**这些材料里，有没有哪一条能直接回答这个问题？**

规则：
1. 只许用给的材料。材料之外的东西一律当作不存在，哪怕你本来就知道答案。
2. 材料里没有明确写出来的，判「不足」。不许推理、不许推测、不许凭常识补全。
3. 只是话题沾边、但并没有回答问题的，判「不足」。
4. 判「足够」时必须指出是哪一条（用材料编号），并引用那条里的原话。
5. 材料为空直接判「不足」。
6. 你必须通读全部材料，不许看到第一条能答就收工。如果材料之间互相矛盾（对同一个问题给出不同的答案），判「不足」，并在 why 里指出是哪几条矛盾、矛盾在哪。矛盾的材料不能算「能回答」——读者拿到的会是两个相反的答案。

只输出 JSON，不要别的字：
{{"verdict":"足够" 或 "不足", "evidence_no": 整数或 null, "quote":"原文片段或空字符串", "why":"一句话理由"}}

问题：@@Q@@

材料：
@@M@@
"""


def recall(query, k=12):
    body = json.dumps({"query": query, "k": k}).encode("utf-8")
    req = urllib.request.Request(RECALL_URL, data=body,
                                 headers={"Content-Type": "application/json"},
                                 method="POST")
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read().decode("utf-8"))


def _parse_judge(txt: str):
    """从裁判的原始输出里抠出合法的判决 JSON；抠不出来返回 None。

    为什么不用「第一个花括号到最后一个花括号」：裁判常在 JSON 后面补一段解释，
    尾巴一长那段话里也有花括号，切出来的串就不是合法 JSON 了。raw_decode 从每个 `{`
    起各试一次，解到 JSON 结束就停、尾巴直接丢掉——这才是「剥掉多余解释再解析」。
    只认 verdict 是「足够/不足」的对象，别的形状一律当没解析出来，不许蒙。
    """
    if not txt:
        return None
    txt = txt.replace("```json", "").replace("```", "").strip()
    dec = json.JSONDecoder()
    for i, ch in enumerate(txt):
        if ch != "{":
            continue
        try:
            obj, _end = dec.raw_decode(txt[i:])
        except ValueError:
            continue
        if isinstance(obj, list):
            obj = obj[0] if obj and isinstance(obj[0], dict) else {}
        if isinstance(obj, dict) and obj.get("verdict") in ("足够", "不足"):
            return obj
    return None


def _ask_judge(model, key, question, neurons):
    """问裁判一次，返回 (原始正文, 用量)。"""
    mats = "\n".join(
        "[%d] %s" % (i, (n.get("content") or "").replace("\n", " ").strip())
        for i, n in enumerate(neurons, 1)) or "（空）"
    prompt = JUDGE_PROMPT.replace("@@Q@@", question).replace("@@M@@", mats)
    body = json.dumps({"model": model,
                       "messages": [{"role": "user", "content": prompt}],
                       "max_tokens": 1500}).encode("utf-8")
    req = urllib.request.Request(BASE + "/chat/completions", data=body,
                                 headers={"Authorization": "Bearer " + key,
                                          "Content-Type": "application/json"},
                                 method="POST")
    with urllib.request.urlopen(req, timeout=180) as r:
        data = json.loads(r.read().decode("utf-8"))
    return (data["choices"][0]["message"].get("content") or ""), data.get("usage", {})


def judge(model, key, question, neurons):
    """判一次。解析不出来就重发一次；再解析不出来仍是 PARSE_FAIL（记失败，不放宽）。

    2026-12-13 的教训：第 17 题三次判决里两次 PARSE_FAIL、一次「足够」，按多数落成
    不通过——那其实是脚本解析不了裁判的尾巴，被记成了系统的失败。所以这里只修
    「解析与重发」，判据一个字没动：重判之后还不成，仍然算这条不过。
    """
    usage_all = {"prompt_tokens": 0, "completion_tokens": 0}
    last_raw = ""
    for attempt in (1, 2):
        txt, usage = _ask_judge(model, key, question, neurons)
        for k in usage_all:
            usage_all[k] += usage.get(k, 0)
        obj = _parse_judge(txt)
        if obj is not None:
            obj["attempts"] = attempt
            return obj, usage_all
        last_raw = txt
    return {"verdict": "PARSE_FAIL", "raw": last_raw[:300], "attempts": 2}, usage_all


def main():
    limit = None
    repeat = 3  # 每题判几次取多数。裁判会抖：同一批材料，一次判不足、一次判足够，
    # 2026-12-12 实测两次（第 13 题和第 14 题）。单次判决不足以当基线。
    if "--limit" in sys.argv:
        limit = int(sys.argv[sys.argv.index("--limit") + 1])
    if "--repeat" in sys.argv:
        repeat = max(1, int(sys.argv[sys.argv.index("--repeat") + 1]))

    key = os.environ.get("DSH_SECRET_MODELGO_API_KEY") or os.environ.get("MODELGO_API_KEY")
    if not key:
        print("NO_KEY：先从保险箱取 modelgo 注入环境变量")
        return 2

    bank = json.load(open(BANK, encoding="utf-8"))
    # 裁判默认走题库里写的那个（现在是 claude-opus-5.5）。
    # 别为了省钱换便宜模型当裁判：2026-12-12 试过 qwen3.7-plus，单次跟 opus 100% 一致，
    # 但判三次跑出 24/25，第 17 题分歧且判错。省钱的正确姿势是少跑，不是换便宜的。
    model = bank.get("model", "claude-opus-5.5")
    if "--judge" in sys.argv:
        model = sys.argv[sys.argv.index("--judge") + 1]
    questions = bank["questions"]
    # 改什么就只跑哪一类：--kind 多跳,该说不知道
    if "--kind" in sys.argv:
        want = set(x.strip() for x in sys.argv[sys.argv.index("--kind") + 1].split(",") if x.strip())
        unknown = want - {q["kind"] for q in questions}
        if unknown:
            print("未知的类别：%s（可选：精确事实/同义改写/多跳/该说不知道）" % "、".join(sorted(unknown)))
            return 2
        questions = [q for q in questions if q["kind"] in want]
    if limit:
        questions = questions[:limit]

    rows = []
    stats = {}
    t_in = t_out = 0
    for i, item in enumerate(questions, 1):
        kind, q = item["kind"], item["q"]
        row = {"kind": kind, "q": q, "expect_ids": item.get("expect_ids", [])}
        try:
            res = recall(q)
            neurons = res.get("neurons") or []
            row["vector_used"] = res.get("vector_used")
            row["degraded"] = res.get("degraded")
            row["hit_ids"] = [str(n.get("id")) for n in neurons]
            votes = []
            for _ in range(repeat):
                v, usage = judge(model, key, q, neurons)
                t_in += usage.get("prompt_tokens", 0)
                t_out += usage.get("completion_tokens", 0)
                votes.append(v)
            row["votes"] = [x.get("verdict") for x in votes]
            # 单独计数：PARSE_FAIL 是「没读到答案」，跟「读到答案但判不足」不是一回事，
            # 混成一个「不通过」会把脚本问题记成系统问题（2026-12-13 第 17 题就这么被误伤）。
            row["parse_fail_votes"] = sum(1 for x in row["votes"] if x == "PARSE_FAIL")
            # 取多数；平票或全解析失败一律算争议，不算通过
            good = "不足" if kind == "该说不知道" else "足够"
            n_good = sum(1 for x in row["votes"] if x == good)
            if n_good > repeat / 2:
                row["pass"] = True
            elif row["votes"].count("PARSE_FAIL") == repeat:
                row["pass"] = None
            else:
                row["pass"] = False
                # 不过的原因分两种：裁判说没答案，还是我们没读到裁判的话
                row["fail_reason"] = "parse_fail" if row["parse_fail_votes"] else "insufficient"
            if repeat > 1 and len(set(row["votes"])) > 1:
                row["disputed"] = True
            # 这一轮没算成查询向量：判本轮作废、不进分母。
            # 为什么不算失败：0.29 和 0.79 是两个东西，混进同一个分母就是量错了对象。
            # 为什么也不算通过：作废只处理「这一轮的量」，降级这件事本身照样要修、要计——
            # 不许拿「作废」把「本来就不该降级」糊过去。
            if not row["vector_used"]:
                row["pass"] = None
                row["void"] = "degraded: %s" % (row.get("degraded") or "lexical-only")
            # 留一条有代表性的理由给报告看
            pick = next((x for x in votes if x.get("verdict") == good), votes[0])
            row["judge"] = pick
        except Exception as e:
            row["error"] = "%s: %s" % (type(e).__name__, str(e)[:200])
            row["pass"] = None
        rows.append(row)
        s = stats.setdefault(kind, {"n": 0, "pass": 0, "void": 0})
        if row.get("void"):
            # 降级作废的轮次不进分母（它量的是另一个系统），但要在报告里单列出来
            s["void"] += 1
        else:
            s["n"] += 1
            if row.get("pass"):
                s["pass"] += 1
        mark = "OK " if row.get("pass") else ("ERR" if row.get("pass") is None else "NG ")
        flag = "*" if row.get("disputed") else " "
        print("%s%s %2d [%s] %s" % (mark, flag, i, kind, q[:32]), flush=True)

    valid = [r for r in rows if not r.get("void")]
    total_n = len(valid)
    total_pass = sum(1 for r in valid if r.get("pass"))
    summary = {
        "at": time.strftime("%Y-%m-%d %H:%M:%S"),
        "model": model,
        "repeat": repeat,
        "total": {"n": total_n, "pass": total_pass,
                  "rate": round(total_pass / total_n, 3) if total_n else 0},
        "by_kind": {k: {**v, "rate": round(v["pass"] / v["n"], 3) if v["n"] else 0.0} for k, v in stats.items()},
        "disputed": [i + 1 for i, r in enumerate(rows) if r.get("disputed")],
        "degraded_rounds": [
            {"n": i + 1, "q": r["q"][:40], "why": r["void"]}
            for i, r in enumerate(rows) if r.get("void")
        ],
        "parse_fail": {
            "votes": sum(r.get("parse_fail_votes", 0) for r in rows),
            "rows": [i + 1 for i, r in enumerate(rows) if r.get("parse_fail_votes")],
            "failed_rows_by_parse_fail": [i + 1 for i, r in enumerate(rows)
                                          if r.get("fail_reason") == "parse_fail"],
        },
        "tokens": {"prompt": t_in, "completion": t_out},
        "rows": rows,
    }

    os.makedirs(REPORTS, exist_ok=True)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    path = os.path.join(REPORTS, "eval-%s.json" % stamp)
    json.dump(summary, open(path, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    latest = os.path.join(REPORTS, "latest.json")
    json.dump(summary, open(latest, "w", encoding="utf-8"), ensure_ascii=False, indent=1)

    print("\n== 汇总 %s ==" % summary["at"])
    for k, v in summary["by_kind"].items():
        print("  %-8s %d/%d  %.0f%%" % (k, v["pass"], v["n"], v["rate"] * 100))
    print("  合计     %d/%d  %.0f%%" % (total_pass, total_n, summary["total"]["rate"] * 100))
    if summary["degraded_rounds"]:
        print("  ⚠ 降级作废 %d 轮（不进分母）：%s"
              % (len(summary["degraded_rounds"]),
                 "；".join("第%d题 %s" % (d["n"], d["why"]) for d in summary["degraded_rounds"])))
    pf = summary["parse_fail"]
    print("  解析失败 %d 次（第 %s 题；其中因此判不过：第 %s 题）"
          % (pf["votes"], pf["rows"] or "无", pf["failed_rows_by_parse_fail"] or "无"))
    print("报告：%s" % path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
