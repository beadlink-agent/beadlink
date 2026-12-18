#!/usr/bin/env python
"""memq.py - 一条命令查长期记忆库（只读）

为什么要有它：查一次记忆不该花十轮工具调用。
子命令都只读，输出紧凑纯文本，UTF-8 安全（不会在 GBK 控制台炸）。

用法：
  python tools\\memq.py prov                 # 取证：哪些不是对话抽出来的
  python tools\\memq.py find 想法            # 关键字找事实（facts.text）
  python tools\\memq.py show 58              # 看一条的全文 + 它的对话原文
  python tools\\memq.py dupes               # 重复槽 / 空向量 / integrity
  python tools\\memq.py recent 15            # 最近写入
  python tools\\memq.py sessions            # 会话分布
  python tools\\memq.py stats               # kind / status 分布
  python tools\\memq.py sql "select ..."    # 只读 SQL（挡写操作）
"""
import os
import sqlite3
import sys
import time

sys.stdout.reconfigure(encoding="utf-8", errors="replace")
DB = os.path.join(
    os.path.expanduser("~"), "DeepSeek Bot", "memory", "存真", "neurons", "data", "memory.db",
)


def conn():
    if not os.path.exists(DB):
        sys.exit(f"找不到库：{DB}")
    c = sqlite3.connect(f"file:{DB}?mode=ro", uri=True, timeout=5)
    c.row_factory = sqlite3.Row
    return c


def cut(s, n=110):
    s = (s or "").replace("\n", " ").replace("\r", " ").strip()
    return s if len(s) <= n else s[: n - 1] + "…"


def cmd_prov(c):
    print("== 来源分布（facts.source）")
    for r in c.execute("select source, count(*) n from facts group by source order by n desc"):
        print(f"  {r['source'] or '(空)':8} {r['n']}")
    print("== 会话分布（facts.session，只列非主流）")
    for r in c.execute(
        "select session, count(*) n from facts group by session "
        "having n <= 5 or session like 'ui-%' or session = '' order by n"
    ):
        print(f"  {r['session'] or '(空)':22} {r['n']}")
    print("== 非对话直写（session 为空 或 ui- 前缀）——人工/表单录入只会落在这里")
    q = ("select id, ts, session, kind, text from facts "
         "where session = '' or session like 'ui-%' order by id")
    for r in c.execute(q):
        print(f"  #{r['id']:5} {r['ts']} [{(r['session'] or '空'):20}] {r['kind']:9} {cut(r['text'])}")
    print("== 可疑种子行（ts 形如 T 且秒位全 0）")
    for r in c.execute(
        "select id, ts, session, text from facts where ts like '____-__-__T%:00:00' order by id"
    ):
        print(f"  #{r['id']} {r['ts']} [{r['session'] or '空'}] {cut(r['text'])}")


def cmd_find(c, words):
    if not words:
        sys.exit("用法: find 关键字 [关键字2 ...]")
    like = "%" + words[0] + "%"
    q = ("select id, ts, session, kind, text from facts "
         "where text like ? order by ts desc limit 40")
    rows = list(c.execute(q, (like,)))
    print(f"facts 命中 {len(rows)} 条（关键字 {words[0]}）：")
    for r in rows:
        print(f"  #{r['id']:5} {r['ts'][:16]} [{(r['session'] or '空'):20}] {r['kind']:9} {cut(r['text'])}")
    q2 = ("select id, ts, session, role, content from l3 "
          "where content like ? order by ts desc limit 10")
    rows2 = list(c.execute(q2, (like,)))
    if rows2:
        print(f"对话原文命中 {len(rows2)} 条（最近 10）：")
        for r in rows2:
            print(f"  L3#{r['id']:4} {r['ts'][:16]} [{r['session']:18}] {cut(r['content'], 130)}")


def cmd_show(c, ident):
    if not ident.isdigit():
        sys.exit("用法: show <id>")
    r = c.execute("select * from facts where id=?", (int(ident),)).fetchone()
    if not r:
        sys.exit(f"没有 #{ident}")
    print(f"#{r['id']}  {r['ts']}  session={r['session']!r} turn={r['turn']} kind={r['kind']}")
    print(f"status={r['status']} source={r['source']} importance={r['importance']} reps={r['reps']}")
    print(f"text: {r['text']}")
    if r["evidence"]:
        print(f"evidence: {r['evidence']}")
    if r["embedding"]:
        print(f"embedding: {len(r['embedding'])} bytes")
    sib = c.execute(
        "select id, ts, role, content from l3 where session=? and turn=? order by id",
        (r["session"], r["turn"]),
    ).fetchall()
    if sib:
        print("对话原文：")
        for s in sib:
            print(f"  L3#{s['id']} {s['ts'][:16]} {s['role']}: {cut(s['content'], 200)}")


def cmd_dupes(c):
    print("integrity:", c.execute("pragma integrity_check").fetchone()[0])
    n = c.execute("select count(*) from facts where status='active'").fetchone()[0]
    nul = c.execute(
        "select count(*) from facts where status='active' and (embedding is null or length(embedding)=0)"
    ).fetchone()[0]
    dup = c.execute(
        "select lower(trim(subject)), lower(trim(predicate)), count(*) n from facts "
        "where status='active' and trim(subject)<>'' and trim(predicate)<>'' "
        "group by 1,2 having n>1"
    ).fetchall()
    print(f"active={n}  空向量={nul}  重复槽={len(dup)}")
    for d in dup:
        print(f"  重复: {d[0]} / {d[1]} ×{d[2]}")


def cmd_recent(c, n=10):
    q = "select id, ts, session, kind, text from facts order by id desc limit ?"
    for r in c.execute(q, (int(n),)):
        print(f"#{r['id']:5} {r['ts'][:16]} [{(r['session'] or '空'):20}] {r['kind']:9} {cut(r['text'])}")


def cmd_sessions(c):
    print("== facts")
    for r in c.execute("select session, count(*) n from facts group by session order by n desc"):
        print(f"  {(r['session'] or '(空)'):22} {r['n']}")
    print("== l3")
    for r in c.execute("select session, count(*) n from l3 group by session order by n desc"):
        print(f"  {r['session']:22} {r['n']}")


def cmd_stats(c):
    for col in ("kind", "status"):
        print(f"== {col}")
        for r in c.execute(f"select {col} k, count(*) n from facts group by 1 order by n desc"):
            print(f"  {r['k']:12} {r['n']}")


BAD = ("insert", "update", "delete", "drop", "alter", "create", "attach", "vacuum", "pragma writable")
def cmd_sql(c, sql):
    low = (sql or "").strip().lower()
    if not low.startswith(("select", "with")):
        sys.exit("只读：只允许 select / with")
    if any(b in low for b in BAD):
        sys.exit("只读：语句里含写操作关键字，拒绝")
    rows = c.execute(sql).fetchall()
    if not rows:
        print("(0 行)")
        return
    print(" | ".join(rows[0].keys()))
    for r in rows[:200]:
        print(" | ".join(cut(str(r[k]), 90) for k in r.keys()))


def main():
    t0 = time.time()
    args = sys.argv[1:]
    if not args:
        print(__doc__)
        return
    cmd, rest = args[0], args[1:]
    c = conn()
    if cmd == "prov":
        cmd_prov(c)
    elif cmd == "find":
        cmd_find(c, rest)
    elif cmd == "show":
        cmd_show(c, rest[0] if rest else "")
    elif cmd == "dupes":
        cmd_dupes(c)
    elif cmd == "recent":
        cmd_recent(c, rest[0] if rest else 10)
    elif cmd == "sessions":
        cmd_sessions(c)
    elif cmd == "stats":
        cmd_stats(c)
    elif cmd == "sql":
        cmd_sql(c, rest[0] if rest else "")
    else:
        sys.exit(f"未知子命令 {cmd}\n{__doc__}")
    print(f"\n[{time.time() - t0:.2f}s]")


if __name__ == "__main__":
    main()
