#!/usr/bin/env python
# -*- coding: utf-8 -*-
"""抽词探针（ag-115 第一步）：从第一轮命中的前 3 条里，挑出值得拿去再搜一次的词。

只做抽词，**不改召回路径、不写扩展**。目的是让规则肉眼可核：
每个候选词都标出「原问题里有没有」「候选池里出现在几条事实里」——这两个数决定它该不该被拿去扩。

为什么要「池子里少见」优先（SAG2, arXiv:2610.22588）：池子里遍地都是的词（项目名、口头禅）
扩出去等于没扩，只会把一堆同类条目拉上来。区分度高的词才指得动第二段。

为什么不调模型：这一步不该花钱，也不该有随机性。分词 + 词频统计够用。

用法：
  python eval\\expand_probe.py --query "往记忆库里塞新条目该走哪个接口，为什么不能直接往数据库里插？" \\
         --seeds 164,1341,545 --top 12
"""
from __future__ import annotations

import argparse
import os
import re
import sqlite3
import sys

DB = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                  "neurons", "data", "memory.db")

# 虚词分两头看：这个词能不能用，主要看它结尾是不是助词/虚词（「…的」「…了」这种是碎片），
# 开头只挡最没信息的那几个。第一版把「向、到、用、要、能」也算虚词开头，
# 结果「向量化」被当成虚词开头直接丢了——那是这一版最大的错。
STOP_HEAD = set("的了是在和有与也就被这那我们你们他们它什么怎哪吗呢吧啊把给让对从")
STOP_TAIL = set("的了是在和有与也就被这那我们你们他们它什么怎哪吗呢吧啊把给让对为从到和或与")

_LATIN = re.compile(r"[A-Za-z][A-Za-z0-9_.\-]{1,}")
_CJK = re.compile(r"[\u4e00-\u9fff]+")


def terms_of(text: str, max_len: int = 4):
    """把一段文字切成候选词：拉丁词整词保留，汉字取 2..max_len 的 n-gram。"""
    out = set()
    for w in _LATIN.findall(text or ""):
        out.add(w.lower())
    for run in _CJK.findall(text or ""):
        for n in range(2, max_len + 1):
            for i in range(len(run) - n + 1):
                g = run[i:i + n]
                if g[0] in STOP_HEAD or g[-1] in STOP_TAIL:
                    continue
                out.add(g)
    return out


def load_facts(db: str, seed_ids):
    conn = sqlite3.connect(db)
    conn.row_factory = sqlite3.Row
    try:
        rows = conn.execute(
            "SELECT id, text FROM facts WHERE status='active'").fetchall()
    finally:
        conn.close()
    pool = [dict(r) for r in rows]
    by_id = {f["id"]: f for f in pool}
    seeds = [by_id[i] for i in seed_ids if i in by_id]
    return pool, seeds


def _phrases(text: str, df, max_len: int = 4):
    """把一段正文切成「在池子里还有别人用」的短语：每个位置取最长的那个能命中别的条目的片段。

    为什么这么切（第二轮抽词的教训）：按所有 n-gram 收候选，同一句话会吐出
    「记忆库写 / 库写入工 / 忆库写入」三个几乎一样的碎片，还会让 2 字的「量化」
    把 3 字的「向量化」挤下去。从左往右每次取最长命中片段、跳过去接着扫，
    一段话就只产出几个互不重叠的短语，接近「词」的样子。
    """
    out = []
    for run in _CJK.findall(text or ""):
        i = 0
        while i < len(run):
            for n in range(min(max_len, len(run) - i), 1, -1):
                cand = run[i:i + n]
                if cand[0] in STOP_HEAD or cand[-1] in STOP_TAIL:
                    continue
                if df.get(cand, 0) >= 2:
                    out.append(cand)
                    i += n
                    break
            else:
                i += 1
    for w in _LATIN.findall(text or ""):
        w = w.lower()
        if df.get(w, 0) >= 2:
            out.append(w)
    return out


def extract(query: str, seeds, pool, top: int = 10, max_df: int = 6, min_df: int = 2):
    """返回 [(词, 池内文档数, 是否在原问题里, 来自第几条种子, 长度)]，按该不该用排序。

    三条规则（都是跑出来才看清的）：
    1. **池内文档数必须 >= 2**：扩展是为了搜到**别的**段落，只出现在种子自己身上的
       词扩出去还只命中它自己。第一版把 df==1 也收进来，前十名全是碎片。
    2. **按位置取最长命中片段**，不按所有 n-gram 收：否则同一句话的滑动窗口会占满榜（见 _phrases）。
    3. **原问题里已有的词不算扩展**，池子里遍地都是的（df>max_df）也不要，没有区分度。
    """
    q_terms = terms_of(query)
    df = {}
    for f in pool:
        for t in terms_of(f["text"]):
            df[t] = df.get(t, 0) + 1

    cand = {}
    for si, f in enumerate(seeds, 1):
        for t in _phrases(f["text"], df):
            info = cand.setdefault(t, {"df": df.get(t, 0), "in_query": t in q_terms,
                                       "len": len(t), "seeds": set()})
            info["seeds"].add(si)

    kept = [(t, i) for t, i in cand.items()
            if not i["in_query"] and min_df <= i["df"] <= max_df]
    kept.sort(key=lambda kv: (kv[1]["df"], -kv[1]["len"], min(kv[1]["seeds"]), kv[0]))
    return [(t, i["df"], i["in_query"], min(i["seeds"]), i["len"]) for t, i in kept[:top]]


def extract_by_new_hits(query: str, seeds, pool, baseline_ids, top: int = 10,
                        max_df: int = 6, min_df: int = 2):
    """按「拿去搜一次能带回几条当前候选里没有的段落」排序（小满 2026-12-13 定的判据）。

    为什么换判据：按词频排时 wait / 必须通过 / 记忆库写 并列 2，彼此没有差别，
    而它们带回的还都是已经拿到的东西——真正有用的词，恰恰是能带出没见过的段落的那个。
    用效果本身当排序依据，比用词频猜靠谱。
    """
    base = extract(query, seeds, pool, top=10 ** 6, max_df=max_df, min_df=min_df)
    seen = set(str(x) for x in baseline_ids)
    rows = []
    for t, df, in_q, seed, ln in base:
        hits = [f for f in pool if t in (f["text"] or "")]
        new = [str(f["id"]) for f in hits if str(f["id"]) not in seen]
        rows.append({"term": t, "df": df, "seed": seed, "new": new,
                     "hit_total": len(hits)})
    rows.sort(key=lambda r: (-len(r["new"]), r["df"], -len(r["term"]), r["term"]))
    return rows[:top]


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="抽词探针（只抽词，不改召回）")
    ap.add_argument("--query", required=True)
    ap.add_argument("--seeds", default="", help="第一轮命中的前三条 id，逗号分隔")
    ap.add_argument("--baseline", default="",
                    help="第一轮实际返回的全部 id，逗号分隔（算『带回几条新的』要用）")
    ap.add_argument("--by", choices=("df", "new-hits"), default="df",
                    help="排序判据：df=池内少见优先；new-hits=能带回几条新条目优先")
    ap.add_argument("--top", type=int, default=10)
    ap.add_argument("--db", default=DB)
    args = ap.parse_args(argv)

    seed_ids = [int(x) for x in args.seeds.split(",") if x.strip()]
    pool, seeds = load_facts(args.db, seed_ids)
    got = {f["id"] for f in seeds}
    missing = [i for i in seed_ids if i not in got]
    if missing:
        print("这些种子 id 不在库里：%s" % missing, file=sys.stderr)
    if not seeds:
        print("一条种子都没有，没法抽词", file=sys.stderr)
        return 2

    print("问题：%s" % args.query)
    print("种子（%d 条，共 %d 条 active 事实当候选池）：" % (len(seeds), len(pool)))
    for f in seeds:
        print("  #%s %s" % (f["id"], (f["text"] or "")[:60]))
    print()

    if args.by == "new-hits":
        baseline = [x.strip() for x in args.baseline.split(",") if x.strip()]
        if not baseline:
            print("--by new-hits 需要 --baseline（第一轮实际返回的 id）", file=sys.stderr)
            return 2
        rows = extract_by_new_hits(args.query, seeds, pool, baseline, args.top)
        print("%-14s %4s %8s %8s  %s" % ("扩展词", "带回", "池内条数", "来自种子", "带回的新条目"))
        for r in rows:
            print("%-14s %4d %8d %8d  %s"
                  % (r["term"], len(r["new"]), r["df"], r["seed"], ",".join(r["new"]) or "（无）"))
        return 0

    rows = extract(args.query, seeds, pool, args.top)
    if not rows:
        print("抽不出任何词（候选全被『在问题里』或『过于常见/过于罕见』筛掉了）")
        return 1
    print("%-14s %6s %8s %8s" % ("扩展词", "池内条数", "在问题里", "来自种子"))
    for t, df, in_q, seed, _ln in rows:
        print("%-14s %6d %8s %8d" % (t, df, "是" if in_q else "否", seed))
    print()
    print("说明：池内条数越少越有区分度；「在问题里」为否才该拿去扩。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
