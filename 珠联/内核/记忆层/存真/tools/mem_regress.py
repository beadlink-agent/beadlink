#!/usr/bin/env python
"""记忆召回回归测试 —— 20 道题，答案必须是「库里真有的那条」。

为什么要这个：改打分、改缓存、换向量模型，任何一次都可能悄悄把某类问题打偏；
没有可重复的判据，「有没有变差」就只能靠感觉。

用法：
    python tools/mem_regress.py            # 跑一遍，低于 18/20 退出码 1
    python tools/mem_regress.py --json     # 顺带把这次结果追加到 regress-history.jsonl
    python tools/mem_regress.py --k 10 --verbose

判据：每题给出 must（全部出现才算过）与 any（任一出现即可），只比对
``/api/recall`` 返回的 neurons 正文，不看分数——分数怎么变不重要，能找到就行。
"""
from __future__ import annotations

import argparse
import datetime
import json
import statistics
import sys
import time
import urllib.request

BASE = "http://127.0.0.1:8890"
HISTORY = r"C:\Users\xiaoa\DeepSeek Bot\projects\products\beadlink\珠联\内核\记忆层\存真\neurons\data\regress-history.jsonl"

# (问题, 必须出现, 任一出现)
CASES = [
    ("我用的是什么笔记本", ["惠普"], []),
    ("记忆召回的延迟是多少", [], ["毫秒", "ms", "1.15 秒"]),
    ("向量模型用哪一个", ["bge-m3"], []),
    ("换向量模型之后要做什么", ["fix-dims"], []),
    ("工作区精简之后还剩几个", ["2 个"], []),
    ("删掉的是哪三个工作区", ["douyin-duty"], []),
    ("被删工作区的会话归到哪里", ["未分组"], []),
    ("宿舍几点断电", ["11 点"], []),
    ("周五周六几点断电", ["12 点"], []),
    ("宿舍几点来电", ["6 点"], []),
    ("我一般几点睡", ["11 点"], []),
    ("抖音刷的是推荐页还是精选页", ["推荐页"], []),
    ("抖音账号叫什么名字", ["河華河華"], []),
    ("评论区回复要怎么排", ["顶格"], []),
    ("RustCraft 的目标协议号是多少", ["777"], []),
    ("RustCraft 引擎能加第三方依赖吗", [], ["禁止第三方依赖", "只使用 std"]),
    ("动手改 RustCraft 之前要先做什么", ["快照"], []),
    ("大版本迭代需要评审吗", [], ["评判", "评审"]),
    ("原版机制可以近似吗", [], ["一模一样", "不许近似"]),
    ("云端算力几点关机", ["24 点"], []),
    # ---- 流程类（2026-11-20 加）：答案散在多条事实里，考的是「能不能拼出步骤」 ----
    ("上线新版 RustCraft 之前要过哪些关", ["快照"], ["评审", "多方"]),
    ("大肥鱼发布新版本要走哪几步", ["jar.new"], ["daofish.jar", "restart", "/api/stats"]),
    ("记忆改完之后怎么确认没变差", [], ["mem_regress", "回归", "20/20"]),
    ("换向量模型要按什么顺序做", ["fix-dims"], ["reembed", "bge-m3"]),
    ("每期项目做完要做什么", [], ["三方", "评审"]),
]
THRESHOLD = 18


def recall(query: str, k: int) -> tuple[dict, float]:
    body = json.dumps({"query": query, "k": k, "scenario": "general"}).encode("utf-8")
    req = urllib.request.Request(BASE + "/api/recall", data=body,
                                 headers={"Content-Type": "application/json"})
    start = time.perf_counter()
    with urllib.request.urlopen(req, timeout=120) as resp:
        payload = json.loads(resp.read())
    return payload, (time.perf_counter() - start) * 1000


def judge(text: str, must: list[str], any_of: list[str]) -> bool:
    if must and not all(m in text for m in must):
        return False
    if any_of and not any(m in text for m in any_of):
        return False
    return True


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--k", type=int, default=10)
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--verbose", action="store_true")
    args = ap.parse_args()

    passed, fails, latencies = 0, [], []
    for query, must, any_of in CASES:
        try:
            payload, ms = recall(query, args.k)
        except Exception as exc:  # noqa: BLE001 - 报出来比崩掉有用
            fails.append((query, f"调用失败: {exc}", []))
            print(f"ERR  {query}  {exc}")
            continue
        latencies.append(ms)
        neurons = payload.get("neurons") or []
        blob = "\n".join(n.get("content", "") for n in neurons)
        ok = judge(blob, must, any_of)
        passed += ok
        top = [n.get("content", "")[:40] for n in neurons[:3]]
        mark = "PASS" if ok else "MISS"
        print(f"{mark} {ms:5.0f}ms  {query}")
        if not ok:
            fails.append((query, f"期望 {must or any_of}", top))
        elif args.verbose:
            print(f"           -> {top[0] if top else ''}")

    total = len(CASES)
    p50 = statistics.median(latencies) if latencies else 0.0
    print(f"\n合计 {passed}/{total} 通过，p50 {p50:.0f} ms")
    if fails:
        print("\n没找到的：")
        for query, want, top in fails:
            print(f"  · {query}  {want}")
            for line in top:
                print(f"      got: {line}")

    if args.json:
        record = {
            "at": datetime.datetime.now().isoformat(timespec="seconds"),
            "passed": passed, "total": total, "p50_ms": round(p50, 1),
            "misses": [{"q": q, "want": w} for q, w, _ in fails],
        }
        with open(HISTORY, "a", encoding="utf-8") as fh:
            fh.write(json.dumps(record, ensure_ascii=False) + "\n")

    return 0 if passed >= THRESHOLD else 1


if __name__ == "__main__":
    sys.exit(main())
