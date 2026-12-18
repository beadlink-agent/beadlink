"""Deterministic check of the long-context flaw: doc-faithful L3-only vs L2+L3.

No model calls — compares what the prompt actually contains for a complex query.
"""
import os
import tempfile

import c_group
import memory
from store import Store

QUERY = "帮我逐条核对 Aurora 的上线时间、灰度策略和预算上限，逐条列出。"
NEEDLES = ["12 月 15 日", "10%", "8000"]

HISTORY = [
    ("用户", "Aurora 的前端和后端分别用什么？"),
    ("助手", "前端 Vue 3，后端 FastAPI。"),
    ("用户", "数据库选型呢？"),
    ("助手", "PostgreSQL 16，部署在阿里云杭州区。"),
    ("用户", "团队怎么分工？"),
    ("助手", "5 人：2 后端 2 前端 1 测试。"),
    ("用户", "客服主管是谁？"),
    ("助手", "林楠。"),
]


def build():
    path = os.path.join(tempfile.gettempdir(), "dbmt_compare.db")
    if os.path.exists(path):
        os.remove(path)
    st = Store(path)
    for ts, topic, facts in c_group.FACTS:
        st.add_l2(ts, topic, facts)
    for turn, (role, content) in enumerate(HISTORY, 1):
        st.add_l3("2026-11-07", "cmp", turn, role, content)
    return st


def main():
    st = build()
    os.environ.pop("DBMT_LC_L2", None)
    doc = memory.recall(st, "hard", "long-context", QUERY, "cmp")
    os.environ["DBMT_LC_L2"] = "1"
    fixed = memory.recall(st, "hard", "long-context", QUERY, "cmp")

    print("=== doc-faithful (L3 only) ===")
    print("blocks:", doc["blocks"], "tokens:", doc["tokens"], "/", doc["budget"])
    print(doc["text"][:1200])
    print("\n=== fixed (L2 + L3) ===")
    print("blocks:", fixed["blocks"], "tokens:", fixed["tokens"], "/", fixed["budget"])
    print(fixed["text"][:1200])

    print("\n=== coverage of the 3 required facts ===")
    for name, m in (("doc-faithful", doc), ("fixed", fixed)):
        hits = [n for n in NEEDLES if n.replace(" ", "") in m["text"].replace(" ", "")]
        print(f"{name}: {len(hits)}/3 -> {hits}")


if __name__ == "__main__":
    main()
