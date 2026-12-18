"""One-off: merge facts from dbmt/data/dbmt.db into neurons/data/memory.db (shared memory).

- backs up the target via SQLite backup API first
- copies facts rows whose text is not already present
- keeps ids new, preserves all fields
"""
import os
import sqlite3
import time

BASE = r"C:\Users\xiaoa\DeepSeek Bot"
SRC = os.path.join(BASE, "dbmt", "data", "dbmt.db")
DST = os.path.join(BASE, "neurons", "data", "memory.db")


def backup(path):
    stamp = time.strftime("%Y%m%d-%H%M%S")
    out = f"{path}.bak-merge-{stamp}"
    src = sqlite3.connect(path)
    dst = sqlite3.connect(out)
    src.backup(dst)
    dst.close()
    src.close()
    return out


def cols(con, table):
    return [r[1] for r in con.execute(f"pragma table_info({table})")]


def main():
    print("backup:", backup(DST))
    src = sqlite3.connect(f"file:{SRC}?mode=ro", uri=True)
    dst = sqlite3.connect(DST, timeout=15)
    src_cols = cols(src, "facts")
    dst_cols = cols(dst, "facts")
    common = [c for c in src_cols if c in dst_cols and c != "id"]
    existing = {r[0] for r in dst.execute("select text from facts")}
    rows = src.execute(f"select {','.join(common)} from facts").fetchall()
    ins = 0
    for row in rows:
        rec = dict(zip(common, row))
        if (rec.get("text") or "").strip() in existing:
            continue
        cols_sql = ",".join(common)
        ph = ",".join("?" for _ in common)
        dst.execute(f"insert into facts ({cols_sql}) values ({ph})",
                    [rec[c] for c in common])
        ins += 1
    dst.commit()
    print(f"src facts={len(rows)} inserted={ins} dst facts={dst.execute('select count(*) from facts').fetchone()[0]}")
    dst.close()
    src.close()


if __name__ == "__main__":
    main()
