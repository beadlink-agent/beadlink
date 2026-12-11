"""据实（知识库）的命令行入口：给别的 Bot 用，不必 import 这个包。

为什么是命令行而不是常驻服务：团队规矩是「工具优先做 CLI，一条命令能做的就不做服务」。
写入仍然只有一条路——`store.add_claim()` → `validate_claim()`，这里不复制任何规则。

用法（在任何工作目录都能跑，见项目根的 kb.py）：
    python kb.py add -                          # 从 stdin 读一条 JSON
    python kb.py add --json '{"text": "..."}'   # 直接给一段 JSON
    python kb.py get 3                          # 按 id 读回
    python kb.py verify 3 --by 鉴真             # 核一条：写核对痕迹与核对人

失败一律退出码非 0（1 = 被拒或不存在），错误原文打到 stderr，不吞。
"""
from __future__ import annotations

import argparse
import json
import os
import sys

from . import store


def _with_db(p: argparse.ArgumentParser) -> None:
    """每个子命令都带 --db：默认写项目根下的 kb.db，与当前工作目录无关。"""
    p.add_argument("--db", default=store.DEFAULT_DB, help="库文件路径")


def _read_stdin(source: str) -> str | None:
    if source not in ("-", ""):
        print(f"只接受从 stdin 读（用 - 或省略这个参数），收到 {source!r}", file=sys.stderr)
        return None
    data = sys.stdin.read().strip()
    if not data:
        print("stdin 是空的：没有断言可写", file=sys.stderr)
        return None
    return data


def _cmd_add(args) -> int:
    raw = args.json_text if args.json_text is not None else _read_stdin(args.source)
    if raw is None:
        return 1
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError as exc:
        print(f"读不懂这段 JSON：{exc}", file=sys.stderr)
        return 1
    if not isinstance(payload, dict):
        print("要的是一条断言（一个 JSON 对象），收到的不是对象", file=sys.stderr)
        return 1
    try:
        cid = store.add_claim(args.db, payload)
    except ValueError as exc:
        # 校验的原话直接给出去：调用方要能照着它改字段，不该看到「写入失败」这种糊话
        print(str(exc), file=sys.stderr)
        return 1
    self_checked = store.is_self_checked(payload)
    if self_checked:
        print(f"注意：id={cid} 的提交人就是核对人，已按「自核」记录", file=sys.stderr)
    print(json.dumps({"ok": True, "id": cid, "self_checked": self_checked}, ensure_ascii=False))
    return 0


def _cmd_get(args) -> int:
    row = store.get_claim(args.db, args.id)
    if row is None:
        print(f"没有 id={args.id} 这条断言", file=sys.stderr)
        return 1
    print(json.dumps({"ok": True, "claim": row}, ensure_ascii=False, default=str))
    return 0


def _cmd_verify(args) -> int:
    by = (args.by or "").strip()
    if not by:
        print("--by 必填：要写清谁核的", file=sys.stderr)
        return 1
    row = store.verify_claim(args.db, args.id, by, state=args.state, date=args.date)
    if row is None:
        print(f"没有 id={args.id} 这条断言", file=sys.stderr)
        return 1
    if row["self_checked"]:
        print("注意：核对人就是提交人，这条按「自核」记录，不能当独立核对用", file=sys.stderr)
    print(json.dumps({"ok": True, "id": row["id"], "check_state": row["check_state"],
                      "checked_by": row["checked_by"], "self_checked": row["self_checked"]},
                     ensure_ascii=False))
    return 0


def _cmd_health(args) -> int:
    """向量健康计数：active 几条、其中几条没有向量。上检索之前这个数必须是 0。"""
    counts = store.embedding_health(args.db)
    payload = {"ok": True, "db": os.path.abspath(args.db), **counts}
    if counts["active_without_embedding"]:
        payload["warning"] = ("这些条目还没有向量：能写得进、词法查得到，但向量检索永远查不到；"
                             "上检索之前必须先补向量")
    print(json.dumps(payload, ensure_ascii=False))
    return 0


def _cmd_refs(args) -> int:
    """反查：这条知识被哪些 skill 引用。查不到就明说，不返回一个空数组了事。"""
    if store.get_claim(args.db, args.claim_id) is None:
        print(f"没有 id={args.claim_id} 这条断言", file=sys.stderr)
        return 1
    rows = store.refs_of_claim(args.db, args.claim_id)
    payload = {"ok": True, "claim_id": args.claim_id, "skills": rows}
    if not rows:
        payload["message"] = "没有 skill 引用它"
    print(json.dumps(payload, ensure_ascii=False))
    return 0


def _cmd_bind_skill(args) -> int:
    """把技能文件里的 [据实:#id] 同步进引用表：文件里有的留下、没有的删掉（幂等）。"""
    if not os.path.isfile(args.path):
        print(f"找不到这个文件：{args.path}", file=sys.stderr)
        return 1
    with open(args.path, "r", encoding="utf-8") as fh:
        text = fh.read()
    ids = store.parse_skill_refs(text)
    name = store.skill_name_from_path(args.path)
    result = store.sync_skill_refs(args.db, name, ids)
    for cid in result["missing"]:
        print(f"[据实:#{cid}] 指向的知识库里没有（id={cid}），这一条拒收", file=sys.stderr)
    if not ids:
        print(f"这个 skill 现在不引用任何知识（{name}）：表里原来的 {result['removed']} 条已清空",
              file=sys.stderr)
    print(json.dumps({"ok": not result["missing"], "skill": name,
                      "added": result["added"], "removed": result["removed"],
                      "kept": result["kept"], "claims": result["claims"]},
                     ensure_ascii=False))
    return 1 if result["missing"] else 0


def _cmd_check_skill(args) -> int:
    """逐条检查这个 skill 引用的知识现在还能不能当依据；有一条不正常就非 0 并报「待重审」。"""
    rows = store.check_skill(args.db, args.skill_name)
    if not rows:
        print(f"skill「{args.skill_name}」没有登记任何引用（先跑 bind-skill）", file=sys.stderr)
        return 0
    bad = 0
    for r in rows:
        mark = "正常" if r["ok"] else "待重审"
        print(f"#{r['claim_id']}  {mark}：{r['reason']}")
        bad += 0 if r["ok"] else 1
    if bad:
        print(f"待重审：skill「{args.skill_name}」引用的知识里有 {bad} 条不能当依据"
              f"（共 {len(rows)} 条）", file=sys.stderr)
        return 1
    print(f"skill「{args.skill_name}」：{len(rows)} 条引用全部正常")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="kb", description="据实（知识库）：写一条、按 id 读、核一条")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p_add = sub.add_parser("add", help="写一条断言（JSON，从 stdin 或 --json 读）")
    p_add.add_argument("source", nargs="?", default="-", help="`-` 或省略＝从 stdin 读")
    p_add.add_argument("--json", dest="json_text", help="直接给一段 JSON，不读 stdin")
    _with_db(p_add)

    p_get = sub.add_parser("get", help="按 id 读回一条")
    p_get.add_argument("id", type=int)
    _with_db(p_get)

    p_ver = sub.add_parser("verify", help="核一条：写核对痕迹与核对人")
    p_ver.add_argument("id", type=int)
    p_ver.add_argument("--by", required=True, help="核对人（谁核的，必填）")
    p_ver.add_argument("--state", default="cross_checked",
                       choices=("cross_checked", "two_sources"))
    p_ver.add_argument("--date", default=None, help="核对日期 YYYY-MM-DD，默认今天")
    _with_db(p_ver)

    p_refs = sub.add_parser("refs", help="反查：这条知识被哪些 skill 引用")
    p_refs.add_argument("claim_id", type=int)
    _with_db(p_refs)

    p_bind = sub.add_parser("bind-skill", help="扫一个技能文件里的 [据实:#id] 并登记（幂等）")
    p_bind.add_argument("path", help="技能文件路径，如 skills\\foo\\SKILL.md")
    _with_db(p_bind)

    p_health = sub.add_parser("health", help="向量健康计数：active 几条、几条还没有向量")
    _with_db(p_health)

    p_chk = sub.add_parser("check-skill", help="逐条检查这个 skill 引用的知识现在还能不能用")
    p_chk.add_argument("skill_name", help="技能名（skills\\<名字>\\SKILL.md 的目录名）")
    _with_db(p_chk)

    args = ap.parse_args(argv)
    store.init_db(args.db)  # 幂等：第一次用就在默认路径把库建好，调用方不用先建表

    if args.cmd == "add":
        return _cmd_add(args)
    if args.cmd == "get":
        return _cmd_get(args)
    if args.cmd == "health":
        return _cmd_health(args)
    if args.cmd == "refs":
        return _cmd_refs(args)
    if args.cmd == "bind-skill":
        return _cmd_bind_skill(args)
    if args.cmd == "check-skill":
        return _cmd_check_skill(args)
    return _cmd_verify(args)


if __name__ == "__main__":
    sys.exit(main())
