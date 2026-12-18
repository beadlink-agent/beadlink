# -*- coding: utf-8 -*-
"""A3 离线对照：在 25 题上量「材料够不够」的候选结构信号（只读，不改库、不改线上行为）。

判据（小满 2026-12-18 定）：
    该说不知道 7/7 判「不足」（信号说不足）且 前三类误判「不足」≤1。
过不了这关就不往 /api/recall 加 answerable 字段。

候选信号（都对 /api/recall 返回的 top-k 事实文本算）：
    S1 原始二字片段最大覆盖率   max_fact |q_bigrams ∩ fact_bigrams| / |q_bigrams|
    S2 去停用词后的核心词覆盖率  （把问句套话/虚词剥掉再算）
    S3 稀有词命中比例           只保留 DF<=15 的二字片段，看 top-k 命中了多少
    S4 顶条分差                 top1.score - top2.score（越小越可能是空话凑数）

用法：python memory\\存真\\eval\\answerability_probe.py
输出：每题一行 + 每个信号「满足 7/7 判不足」的最宽阈值下的前三类误判数 + PASS/FAIL。
"""
import json
import os
import re
import sqlite3
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
BANK = os.path.join(HERE, "questions.json")
DB = os.path.join(HERE, "..", "neurons", "data", "memory.db")
URL = "http://127.0.0.1:8890/api/recall"

# 问句套话 + 虚词：先换成分隔符再取片段，避免「的时」「怎么」这类二字片段充数
STOP = ["是什么时候", "请问", "是不是", "有没有", "能不能", "可不可以", "是什么",
        "是多少", "哪一天", "什么时候", "怎么样", "为什么", "什么", "多少", "哪个",
        "哪些", "哪一种", "哪一", "哪里", "还是", "是否", "吗", "呢", "的", "了",
        "这个", "那个", "这些", "那些", "我们", "你们", "他们", "它", "我", "你",
        "他", "她", "以及", "和", "与", "在", "是", "有", "要", "会", "能", "可以",
        "用", "对", "把", "被", "给", "从", "到", "里", "上", "下", "中", "后",
        "前", "一下", "时候", "一个", "一种", "该", "这", "那", "怎么"]


def bigrams(s):
    s = re.sub(r"\s+", "", s or "")
    return {s[i:i + 2] for i in range(len(s) - 1)}


def clean_segments(q):
    s = q
    for w in sorted(STOP, key=len, reverse=True):
        s = s.replace(w, " ")
    s = re.sub(r"[^\w\u4e00-\u9fff]+", " ", s)
    return [w for w in s.split() if w]


def recall(query):
    body = json.dumps({"query": query, "k": 12, "session": "a3-probe"}).encode()
    req = urllib.request.Request(URL, data=body, headers={"Content-Type": "application/json"})
    return json.loads(urllib.request.urlopen(req, timeout=120).read())


def doc_freq():
    con = sqlite3.connect("file:" + DB.replace("\\", "/") + "?mode=ro", uri=True)
    try:
        texts = [r[0] or "" for r in con.execute(
            "select text from facts where status='active'")]
    finally:
        con.close()
    df = {}
    for t in texts:
        for b in bigrams(t):
            df[b] = df.get(b, 0) + 1
    return df


def main():
    bank = json.load(open(BANK, encoding="utf-8"))
    items = bank if isinstance(bank, list) else bank.get("questions", bank)
    df = doc_freq()

    rows = []
    for it in items:
        q = it["q"]
        d = recall(q)
        ns = d.get("neurons") or []
        texts = [n.get("content") or "" for n in ns]
        sc = [n.get("score") or 0 for n in ns]

        qb = bigrams(q)
        cov_raw = max((len(qb & bigrams(t)) / max(1, len(qb)) for t in texts), default=0)

        cq = bigrams("".join(clean_segments(q)))
        cov_clean = max((len(cq & bigrams(t)) / max(1, len(cq)) for t in texts), default=0)

        qb_rare = {b for b in qb if df.get(b, 0) <= 15}
        top_bg = set()
        for t in texts:
            top_bg |= bigrams(t)
        rare_ratio = (len(qb_rare & top_bg) / len(qb_rare)) if qb_rare else 0.0

        gap = (sc[0] - sc[1]) if len(sc) > 1 else 0
        rows.append({"kind": it.get("kind"), "q": q, "n": len(ns), "gap": gap,
                     "cov_raw": cov_raw, "cov_clean": cov_clean, "rare_ratio": rare_ratio})

    print("%-6s %6s %6s %7s %6s | question" % ("kind", "cov_raw", "clean", "rare", "gap"))
    for r in rows:
        print("%-6s %6.2f %6.2f %7.3f %6.3f | %s"
              % (r["kind"], r["cov_raw"], r["cov_clean"], r["rare_ratio"], r["gap"], r["q"]))

    # 判读：每个信号找「让该说不知道 7 条全部判不足」的最宽阈值（越多好题不被误杀越好）
    signals = {
        "S1 原始二字覆盖(低=不足)": ("cov_raw", "lt"),
        "S2 去停用词封面(低=不足)": ("cov_clean", "lt"),
        "S3 稀有词命中(低=不足)": ("rare_ratio", "lt"),
        "S4 顶条分差(小=不足)": ("gap", "lt"),
    }
    print("\n== 判据：该说不知道 7/7 判不足 且 前三类误判 ≤1 ==")
    allpass = False
    for name, (key, direction) in signals.items():
        unk = [r[key] for r in rows if r["kind"] == "该说不知道"]
        ans = [r[key] for r in rows if r["kind"] != "该说不知道"]
        # 最宽的阈值 = 略大于 max(unk)（让 unknown 全部落在「不足」侧）
        thr = max(unk) + 1e-9
        fp = sum(1 for v in ans if v < thr) if direction == "lt" else sum(1 for v in ans if v > thr)
        ok = (fp <= 1)
        allpass = allpass or ok
        print("  %-22s 阈值<%.3f 该说不知道判不足 7/7，前三类误判 %d/18 -> %s"
              % (name, thr, fp, "过" if ok else "不过"))
    print("\n总判：", "有信号过判据" if allpass else "没有结构信号过判据（不入 answerable 字段）")


if __name__ == "__main__":
    main()
