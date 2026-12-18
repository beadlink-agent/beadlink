"""补齐记忆库里的向量（只补 embedding 为 NULL 的行，可重复跑）。

为什么需要：存真核心的 `store.add_fact` / `add_l3` 落盘时会算向量，但本机 Ollama
里一直没有 `nomic-embed-text`，所以每次 `embed.embed_one()` 抛错→返回 None，
结果入库的全是 NULL；连带 `store.find_duplicate()` 的余弦去重也从未生效
（这就是同一句话能堆出好几条的原因）。

用法：
    python reembed.py [--db <memory.db>] [--dry-run]

只写 `facts.embedding` 与 `l3.embedding` 两列，不动其它字段，不做删除。
"""
from __future__ import annotations

import argparse
import sqlite3
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent          # .../neurons
WS = HERE.parent                                # .../存真（旧名 default-workspace，2026-11-23 搬家后已废弃）
for p in (WS / "core", WS):                     # core 内部是扁平 import（import embed / config）
    if p.exists() and str(p) not in sys.path:
        sys.path.insert(0, str(p))

import embed  # noqa: E402


def fill(db_path: Path, table: str, text_col: str, where_extra: str, batch: int,
         dry_run: bool, want_bytes: int | None = None, force: bool = False) -> tuple[int, int]:
    con = sqlite3.connect(str(db_path), timeout=30)
    con.execute("PRAGMA busy_timeout = 30000")
    # 2026-11-20: 除了补 NULL，还要能把「维数不对」的行一起重算。
    # 查询维 768 / 库里 1024 会让 cosine 直接返回 0，语义召回整段失效。
    # 2026-11-21: --force 全表重算 —— 换向量模型时旧向量维数一样也没用，
    # 两个模型的空间不可比，必须整库重算。
    if force:
        where = f"1=1{where_extra}"
    elif want_bytes:
        where = (f"(embedding IS NULL OR length(embedding) <> {int(want_bytes)}){where_extra}")
    else:
        where = f"embedding IS NULL{where_extra}"
    rows = con.execute(
        f"SELECT id, {text_col} FROM {table} WHERE {where} ORDER BY id"
    ).fetchall()
    print(f"[{table}] 待补 {len(rows)} 行（{'含维数不符' if want_bytes else '仅空向量'}）")
    if dry_run or not rows:
        con.close()
        return len(rows), 0

    done = failed = 0
    for i in range(0, len(rows), batch):
        chunk = rows[i:i + batch]
        texts = [(r[1] or "").strip() for r in chunk]
        vecs = embed.embed(texts, "doc")
        if all(v is None for v in vecs):
            # 一次网络抖动（IncompleteRead）就会让 embed 进冷却期（默认 60s），
            # 冷却期里每批都瞬间返回 None —— 不重试的话整库重算白扔 76 行。
            cool = float(getattr(embed, "_COOLDOWN", 60)) + 5
            print(f"  整批失败，等 {cool:.0f}s 过冷却后重试这一批")
            time.sleep(cool)
            vecs = embed.embed(texts, "doc")
        for (rid, _text), vec in zip(chunk, vecs):
            blob = embed.pack(vec)
            if blob is None:
                failed += 1
                continue
            con.execute(f"UPDATE {table} SET embedding = ? WHERE id = ?", (blob, rid))
            done += 1
        con.commit()
        print(f"  {min(i + batch, len(rows))}/{len(rows)}  batch_ok={done} failed={failed}")
        if failed and failed == len(chunk) * (i // batch + 1):
            print("  连续整批失败，停手（检查 ollama / 模型）")
            break
        time.sleep(0.05)

    # 2026-12-01: 原来用同一个 where 再查一次「仍为空」。--force 时 where 是
    # "1=1"，于是「仍为空」永远等于全表行数，看着像整库重算失败。分开查。
    left = con.execute(
        f"SELECT COUNT(*) FROM {table} WHERE embedding IS NULL{where_extra}").fetchone()[0]
    total = con.execute(f"SELECT COUNT(*) FROM {table}{' WHERE ' + where_extra.strip(' AND') if where_extra.strip() else ''}").fetchone()[0]
    print(f"[{table}] 补完 {done}，失败 {failed}，仍为空 {left}（该统计范围共 {total} 行）")
    con.close()
    return left, done


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=str(HERE / "data" / "memory.db"))
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--batch", type=int, default=8)
    ap.add_argument("--fix-dims", action="store_true",
                    help="连维数不符的行一起重算（期望维数取 embed.EMBED_DIM）")
    ap.add_argument("--force", action="store_true",
                    help="全表重算（换向量模型后用；旧向量同维也不可比）")
    args = ap.parse_args()

    db_path = Path(args.db)
    if not db_path.exists():
        print(f"没有这个库：{db_path}")
        return 2

    # 2026-12-01: 以前只打本地 MODEL/BASE，实际走云端时（PROVIDER=dashscope）
    # 会显示成 bge-m3 + 127.0.0.1:11434，看着像还在用已经卸掉的 Ollama。
    if getattr(embed, "PROVIDER", "ollama") == "dashscope":
        print(f"向量通路=云端（{embed.CLOUD_MODEL}）  base={embed.CLOUD_BASE}"
              f"  batch={getattr(embed, '_MAX_BATCH', '?')}")
    else:
        print(f"向量通路=本机 模型={embed.MODEL}  base={embed.BASE}")
    probe = embed.embed_one("记忆体检探针", "doc")
    if probe is None:
        print("向量服务不可用：Ollama 没回向量（模型没装 / 服务没起）。先 ollama pull nomic-embed-text")
        return 3
    print(f"探针 OK，维度={len(probe)}")

    want = getattr(embed, "EMBED_DIM", 1024) * 4 if args.fix_dims else None
    # 补齐空向量时只动 active；修维数时全表扫（含 superseded），否则旧行会永远停在错维。
    facts_where = "" if (args.fix_dims or args.force) else " AND status = 'active'"
    fill(db_path, "facts", "text", facts_where, args.batch, args.dry_run, want, args.force)
    fill(db_path, "l3", "content", "", args.batch, args.dry_run, want, args.force)

    # 2026-12-09（ag-114）：store.add_fact 落空向量时会把 id 记进 meta.embed_pending。
    # 补完要销账，否则清单会一直挂着已经补好的 id，下次看还以为没补。
    if not args.dry_run:
        try:
            import store as _store
            st = _store.Store(str(db_path))
            pending = st.pending_embed_ids()
            if pending:
                q = ",".join("?" * len(pending))
                still = [r[0] for r in st.db.execute(
                    f"SELECT id FROM facts WHERE id IN ({q}) AND embedding IS NULL",
                    tuple(pending))]
                st.clear_embed_pending([i for i in pending if i not in set(still)])
                st.db.commit()
                print(f"[pending] 待补清单 {len(pending)} 条 → 仍缺 {len(still)} 条")
        except Exception as exc:  # noqa: BLE001
            print(f"[pending] 销账失败（不影响已补的向量）：{type(exc).__name__}: {exc}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
