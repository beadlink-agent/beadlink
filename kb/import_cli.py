"""导入口：从 JSON 文件写断言。

为什么它也算「一处入口」：写入路径只要多一条，就可能绕过校验。
这里逐条走 `store.add_claim()`（内部就是 `validate_claim()`），
一条不合格只跳过那一条，并把它自己的原因打出来——不静默、不整批失败。

用法：
    python -m kb.import_cli claims.json            # 写进 ./kb.db
    python -m kb.import_cli claims.json --db path  # 指定库文件
"""
from __future__ import annotations

import argparse
import json
import os
import sys

from . import store

DEFAULT_DB = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "kb.db")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="把 JSON 里的断言写进知识库（不合格的逐条拒收）")
    ap.add_argument("file", help="JSON 文件：一个对象，或对象数组")
    ap.add_argument("--db", default=DEFAULT_DB, help="库文件路径")
    args = ap.parse_args(argv)

    store.init_db(args.db)
    with open(args.file, "r", encoding="utf-8") as fh:
        data = json.load(fh)
    items = data if isinstance(data, list) else [data]

    ok, bad = 0, 0
    for i, item in enumerate(items, 1):
        try:
            cid = store.add_claim(args.db, item)
            ok += 1
            print(f"[{i}] 写入 id={cid}")
        except ValueError as exc:
            bad += 1
            print(f"[{i}] 拒收：{exc}")
    print(f"合计：写入 {ok} 条，拒收 {bad} 条，库里共 {store.count_claims(args.db)} 条")
    return 0 if bad == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
