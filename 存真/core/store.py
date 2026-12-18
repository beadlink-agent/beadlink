"""L1 / L2 / L3 memory store on SQLite.

L1: one rolling profile string (hard cap 200 tokens at prompt time)
L2: atomic facts (subject-predicate-object + kind), with supersede history
L3: raw conversation turns, with embeddings for relevance retrieval

Everything is in one SQLite file, per the design doc.
"""
import json
import os
import re
import sqlite3
from datetime import datetime

import config
import embed
import scenario as _scenario


def _now_text():
    return datetime.now().strftime("%Y-%m-%d %H:%M:%S")


def _digits(s):
    return re.findall(r"\d+", s)

SCHEMA = """
CREATE TABLE IF NOT EXISTS l1 (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  summary TEXT NOT NULL DEFAULT '',
  updated TEXT
);
CREATE TABLE IF NOT EXISTS facts (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT, session TEXT, turn INTEGER,
  topic TEXT DEFAULT '', subject TEXT DEFAULT '', predicate TEXT DEFAULT '',
  object TEXT DEFAULT '', kind TEXT DEFAULT 'fact',
  confidence REAL DEFAULT 0.8, importance REAL DEFAULT 0.5,
  source TEXT DEFAULT '', status TEXT DEFAULT 'active',
  supersedes INTEGER DEFAULT 0, superseded_at TEXT, text TEXT, embedding BLOB,
  reps INTEGER DEFAULT 0, last_seen TEXT, scenario TEXT DEFAULT '',
  evidence TEXT DEFAULT '', verified INTEGER DEFAULT 1, hedged INTEGER DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_facts_status ON facts(status);
CREATE TABLE IF NOT EXISTS l3 (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts TEXT, session TEXT, turn INTEGER, role TEXT, content TEXT, embedding BLOB
);
CREATE INDEX IF NOT EXISTS idx_l3_session ON l3(session);
CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT);
-- 联想边：事实之间的结构关系，只连 active 行。
-- 方向统一按 (小 id, 大 id) 存一条：查邻居时两个方向都要取（见 neighbours）。
-- 事实被覆盖（superseded）后边留在这里不删，召回展开时按 facts.status 过滤，
-- 下一次 build_edges 重建时自然清掉。
CREATE TABLE IF NOT EXISTS edges (
  source_id INTEGER NOT NULL,
  target_id INTEGER NOT NULL,
  kind TEXT NOT NULL,            -- vec / subject / topic
  weight REAL NOT NULL DEFAULT 0,
  created TEXT,
  PRIMARY KEY (source_id, target_id)
);
CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_id);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id);
"""


def _norm(s):
    return " ".join((s or "").split()).lower()


# C0 controls (except tab/newline) are never legitimate in a memory sentence.
# They get in through JSON string escapes: "tools\backup-memory.ps1" typed into
# a JS/JSON literal turns into "tools<BS>ackup-memory.ps1", which the browser
# then renders as a tofu box. Strip them at the door instead of at the renderer.
_CTRL = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]")


def _clean(s):
    return _CTRL.sub("", s or "").strip()


# the extractor writes the same slot with drifting predicates ("数据库" vs
# "数据库选型", "负责人" vs "负责人更换"). Without normalisation the new value
# never supersedes the old one and two contradictory truths stay active — that
# is what kept L1 saying 12000 after the budget became 15000.
PRED_SUFFIXES = ("更换为", "更新为", "调整为", "设置为", "更换", "变更", "更改",
                 "更新", "选型", "配置", "设置", "偏好", "渠道", "方式", "工具",
                 "时间", "地点", "位置", "比例", "要求", "改为", "改成",
                 # 「预算上限」「预算额度」与「预算」是同一个槽位：自由文本抽取
                 # 常把限定词写进谓语，不归一就会让新旧值同时 active。
                 "上限", "下限", "额度", "总额")


def _pred_key(p):
    s = _norm(p)
    changed = True
    while changed and s:
        changed = False
        for suf in PRED_SUFFIXES:
            if s.endswith(suf) and len(s) - len(suf) >= 2:
                s = s[: -len(suf)]
                changed = True
                break
    return s


def _bigrams(s):
    s = _norm(s)
    return {s[i:i + 2] for i in range(len(s) - 1)} if len(s) > 1 else {s}


def object_similarity(a, b):
    """How much two slot values say the same thing (0..1).

    Digits must agree exactly ("15000" vs "150000", "PostgreSQL 16" vs
    "PostgreSQL 17"): substring containment gives 0.9 and would swallow a real
    value change. Once the numbers agree, containment is a safe paraphrase test
    ("PostgreSQL 16" vs "PostgreSQL 16 版").
    """
    a, b = _norm(a), _norm(b)
    if not a or not b:
        return 0.0
    ca, cb = a.replace(" ", ""), b.replace(" ", "")
    if ca == cb:
        return 1.0
    da, db_ = _digits(a), _digits(b)
    if da or db_:
        if da != db_:
            return 0.0
        if min(len(ca), len(cb)) >= 4 and (ca in cb or cb in ca):
            return 0.9
    elif min(len(a), len(b)) >= 4 and (a in b or b in a):
        return 0.9
    ga, gb = _bigrams(ca), _bigrams(cb)
    return len(ga & gb) / max(1, len(ga | gb))


class Store:
    def __init__(self, path=None):
        self.path = path or config.DB_PATH
        d = os.path.dirname(os.path.abspath(self.path))
        if d:
            os.makedirs(d, exist_ok=True)
        # sqlite defaults: no WAL, 5s busy timeout, thread-affine connection —
        # all three break as soon as chat.py and an eval share a file
        self.db = sqlite3.connect(self.path, timeout=30, check_same_thread=False)
        self._vec_cache = {}  # fact id -> 解包后的向量（只在 active_facts/facts_by_ids 里填）
        # 每次召回都要重读 ~400 条 active（含排序与两次 unpack 的前置工作）。写入很少，
        # 所以按 (scenario, limit) 缓存整份结果，写入时整份作废；reinforce 只改
        # reps/last_seen，就地补进缓存，免得「每轮复习都让缓存失效」等于没有缓存。
        self._active_cache = {}  # (scenario, limit) -> [fact_dict, ...]
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute("PRAGMA synchronous=NORMAL")
        self.db.executescript(SCHEMA)
        self._migrate_columns()
        self.db.execute("INSERT OR IGNORE INTO l1(id, summary, updated) VALUES (1, '', '')")
        self.db.commit()
        self._migrate_legacy_l2()

    def _migrate_columns(self):
        cols = {r[1] for r in self.db.execute("PRAGMA table_info(facts)")}
        if "superseded_at" not in cols:
            self.db.execute("ALTER TABLE facts ADD COLUMN superseded_at TEXT")
        if "confidence" not in cols:
            self.db.execute("ALTER TABLE facts ADD COLUMN confidence REAL DEFAULT 0.8")
        if "embedding" not in cols:
            self.db.execute("ALTER TABLE facts ADD COLUMN embedding BLOB")
        if "reps" not in cols:
            self.db.execute("ALTER TABLE facts ADD COLUMN reps INTEGER DEFAULT 0")
        if "last_seen" not in cols:
            # backfill from ts: an old fact was last touched the day it was written
            self.db.execute("ALTER TABLE facts ADD COLUMN last_seen TEXT")
            self.db.execute("UPDATE facts SET last_seen = ts WHERE last_seen IS NULL")
        if "scenario" not in cols:
            # '' means "visible to every scenario". Rows written before scenarios
            # existed stay shared rather than being relabelled: a user preference
            # stated in the chat window must still reach the coding assistant.
            self.db.execute("ALTER TABLE facts ADD COLUMN scenario TEXT DEFAULT ''")
        if "evidence" not in cols:
            # the user sentence the fact was extracted from: without it a stored
            # paraphrase can never be traced back to what was actually said
            self.db.execute("ALTER TABLE facts ADD COLUMN evidence TEXT DEFAULT ''")
        if "verified" not in cols:
            # rows that predate the door check are trusted by default: the check
            # gates new writes, it does not retroactively condemn old memories
            self.db.execute("ALTER TABLE facts ADD COLUMN verified INTEGER DEFAULT 1")
        if "hedged" not in cols:
            self.db.execute("ALTER TABLE facts ADD COLUMN hedged INTEGER DEFAULT 0")
        l3_cols = {r[1] for r in self.db.execute("PRAGMA table_info(l3)")}
        # an older prototype created l3 without embeddings; CREATE TABLE IF NOT
        # EXISTS silently leaves the old shape, so recall crashed on INSERT
        if "embedding" not in l3_cols:
            self.db.execute("ALTER TABLE l3 ADD COLUMN embedding BLOB")
        self.db.commit()

    # ---- migration --------------------------------------------------------
    def _migrate_legacy_l2(self):
        """Old DBs had a `l2` table with JSON arrays; fold them into `facts`."""
        has = self.db.execute(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='l2'").fetchone()
        if not has:
            return
        done = self.db.execute("SELECT v FROM meta WHERE k='l2_migrated'").fetchone()
        if done:
            return
        rows = self.db.execute("SELECT ts, topic, facts, prefs FROM l2").fetchall()
        for ts, topic, facts, prefs in rows:
            for f in json.loads(facts or "[]"):
                self.add_fact(ts=ts, topic=topic or "", text=f, subject=topic or "", source="legacy")
            for p in json.loads(prefs or "[]"):
                self.add_fact(ts=ts, topic=topic or "", text=p, subject="用户", kind="pref", source="legacy")
        self.db.execute("INSERT OR REPLACE INTO meta(k, v) VALUES ('l2_migrated', '1')")
        self.db.commit()

    # ---- L1 ---------------------------------------------------------------
    def get_l1(self) -> str:
        row = self.db.execute("SELECT summary FROM l1 WHERE id=1").fetchone()
        return row[0] if row else ""

    def get_l1_updated(self) -> str:
        row = self.db.execute("SELECT updated FROM l1 WHERE id=1").fetchone()
        return (row[0] if row else "") or ""

    def set_l1(self, summary: str, ts: str):
        self.db.execute("UPDATE l1 SET summary=?, updated=? WHERE id=1", (summary, ts))
        self.db.commit()

    # ---- L2 facts ---------------------------------------------------------
    def add_fact(self, ts, text, topic="", subject="", predicate="", obj="",
                 kind="fact", session="", turn=0, confidence=0.8, importance=0.5,
                 source="user", vec=None, commit=True, scenario="",
                 evidence="", verified=1, hedged=0):
        # 2026-12-09（ag-114）：写入时挡住没人认领的场景标签。
        # 为什么必须挡：`active_facts(scenario=…)` 只收 `''` 或本档位名，带一个
        # 没人认领的标签写进去，事实就只写不读（库里曾有 9 条「幕:…」+ 7 条
        # 「archive:test-residue」），写入成功、召回永远看不到、日志一个字没有。
        # 宁可在写入口报错，也不要让错数据决定检索分区。
        si = (scenario or "").strip()
        if si:
            known = {n.strip().lower() for n in _scenario.names()}
            if si.lower() not in known:
                raise ValueError(
                    "未知场景 %r：可用 %s；不传（空串）表示通用池"
                    % (si, "、".join(sorted(known))))
        text, topic, subject, predicate, obj = (
            _clean(text), _clean(topic), _clean(subject), _clean(predicate), _clean(obj))
        vec = vec if vec is not None else (embed.embed_one(text, "doc") if embed.enabled() else None)
        blob = embed.pack(vec)
        cur = self.db.execute(
            "INSERT INTO facts(ts, session, turn, topic, subject, predicate, object, kind,"
            " confidence, importance, source, status, text, embedding, scenario,"
            " evidence, verified, hedged)"
            " VALUES (?,?,?,?,?,?,?,?,?,?,?, 'active', ?,?,?,?,?,?)",
            (ts, session, turn, topic, subject, predicate, obj, kind,
             confidence, importance, source, text, blob, scenario or "",
             (evidence or "")[:500], int(verified), int(hedged)),
        )
        if blob is None:
            # 向量没算出来（embed 冷却/失败）：记账，别让这一行悄悄只剩关键字那半边。
            self.mark_embed_pending(cur.lastrowid)
        if commit:
            self.db.commit()
        self._invalidate_active()
        if commit:
            # 联想边的增量维护：新事实落库时只算它自己的边（近邻 + 同主语/同主题），
            # 不重扫全库。边属于旁路数据，算失败也不许把写入带坏。
            try:
                import edges as _edges
                _edges.update_edges_for_fact(self, cur.lastrowid)
            except Exception:
                pass
        return cur.lastrowid

    # 列名固定下来，行就按名字取：少一列（embedding）不会让下标全错位
    _FACT_FIELDS = ("id", "ts", "session", "turn", "topic", "subject", "predicate",
                    "object", "kind", "confidence", "importance", "source", "text",
                    "supersedes", "reps", "last_seen", "scenario", "evidence",
                    "verified", "hedged")
    _FACT_COLS = ", ".join(_FACT_FIELDS)

    @classmethod
    def _fact_dict(cls, row, vec=None):
        d = dict(zip(cls._FACT_FIELDS, row))
        d["scenario"] = d["scenario"] or ""
        d["evidence"] = d["evidence"] or ""
        d["hedged"] = d["hedged"] or 0
        d["vec"] = vec
        return d

    def _fill_vecs(self, ids):
        """Batch-load and cache unpacked vectors for the ids we have not seen yet.

        一次召回要读 400 条 active，逐条 ``embed.unpack`` 是一万四千次
        ``array.tolist``，光解包就占了召回三分之一的墙钟时间。向量按 id 缓存后，
        只有新写入的行才需要解一次。
        """
        missing = [i for i in ids if i not in self._vec_cache]
        if not missing:
            return
        q = ",".join("?" * len(missing))
        for fid, blob in self.db.execute(
                f"SELECT id, embedding FROM facts WHERE id IN ({q})", tuple(missing)):
            self._vec_cache[fid] = embed.unpack(blob) if blob else None
        for fid in missing:  # 行已经不在了也记一笔，免得下次再查
            self._vec_cache.setdefault(fid, None)

    def facts_by_ids(self, ids):
        """Fetch a few facts by primary key in one query.

        ``active_facts()`` re-reads up to 2000 rows; doing that once per fact id was
        the whole cost of a recall (measured: 24 full scans per call).
        """
        ids = [int(i) for i in (ids or ())]
        if not ids:
            return []
        q = ",".join("?" * len(ids))
        rows = self.db.execute(
            f"SELECT {self._FACT_COLS} FROM facts WHERE id IN ({q})", tuple(ids)).fetchall()
        self._fill_vecs([r[0] for r in rows])
        by_id = {r[0]: self._fact_dict(r, self._vec_cache.get(r[0])) for r in rows}
        return [by_id[i] for i in ids if i in by_id]

    def _invalidate_active(self):
        """Drop the cached active-fact lists (call after any write to facts)."""
        self._active_cache.clear()

    def active_facts(self, limit=2000, scenario=None):
        """Active facts, optionally only those the caller's scenario can see.

        ``scenario=''`` is shared memory (user-level preferences, anything written
        before scenarios existed), so it is always included.

        ``limit=None`` means every active fact. Recall has to consider the whole
        store: a fixed 400-row cap left roughly half of it invisible to semantic
        search (the cap is on ids, so it is the oldest rows that vanish).

        The result is cached per (scenario, limit) until something writes to
        ``facts``. Callers must treat the returned dicts as read-only.
        """
        key = (scenario or "", "all" if limit is None else int(limit))
        cached = self._active_cache.get(key)
        if cached is not None:
            return cached
        where, args = "status='active'", []
        if scenario:
            where += " AND (scenario='' OR scenario=?)"
            args.append(scenario)
        sql = f"SELECT {self._FACT_COLS} FROM facts WHERE {where} ORDER BY id DESC"
        if limit is not None:
            sql += " LIMIT ?"
            args.append(limit)
        rows = self.db.execute(sql, tuple(args)).fetchall()
        self._fill_vecs([r[0] for r in rows])
        out = [self._fact_dict(r, self._vec_cache.get(r[0])) for r in rows]
        self._active_cache[key] = out
        return out

    # ---- 待补向量（embedding 没能算出来的行） -------------------------------
    #
    # 2026-12-09（ag-114）：`embed()` 在冷却期/失败时返回 None，`add_fact` 过去
    # 直接 `pack(None)`，于是落一行空向量且没有痕迹：关键字查得到、向量侧拿 0 分，
    # 同一条事实在两种查法下表现不同（实测 1357 名次 27/1129，k=12 看不到）。
    # 现在落库时把这个 id 记进 meta.embed_pending，交给 neurons/reembed.py 兜底。
    #
    # 为什么选「记账」不选「当场重试一次」：失败那一刻 embed 已经进冷却
    # （enabled() 变假），重试必然还是 None，只会把写入耗时翻倍；而补向量本来就是
    # 批量活，交给 reembed 一次扫更省事。
    _PENDING_KEY = "embed_pending"
    _PENDING_MAX = 1000

    def pending_embed_ids(self):
        row = self.db.execute("SELECT v FROM meta WHERE k=?", (self._PENDING_KEY,)).fetchone()
        if not row or not row[0]:
            return []
        try:
            return [int(x) for x in json.loads(row[0])]
        except Exception:
            return []

    def backfill_pending(self, limit=3, budget_s=0.8):
        """把「待补向量」的条目补上，返回补成几条。**不需要人跑脚本**：召回入口每次顺带扫几条。

        为什么要它：熔断期写入的事实虽然没有向量，但已经被 mark_embed_pending 记下来了；
        可清单只有 reembed.py 这个手工脚本会读——没人跑，那条事实就永远只能被词法查到。
        2026-12-13 的教训：记了账没人去补，等于没记。

        两条约束（它挂在召回热路径上，必须收住）：
        1. `budget_s` 总耗时封顶：超了就停手，不许把一次召回拖慢；
        2. 补成的条数写进日志，否则「补了几条」又是一个没人看得见的信号。
        """
        if not embed.enabled():
            return 0
        deadline = time.time() + float(budget_s)
        ids = self.pending_embed_ids()[:max(0, int(limit))]
        if not ids:
            return 0
        done = []
        for fid in ids:
            if time.time() > deadline:
                break                       # 超预算就停手，剩下的下次再补
            row = self.db.execute("SELECT text FROM facts WHERE id=?", (int(fid),)).fetchone()
            if not row:
                done.append(fid)            # 行都没了，从清单里划掉
                continue
            vec = embed.embed_one(row[0], "doc")
            blob = embed.pack(vec)
            if blob is None:
                break                       # 还是算不出来，别硬转，下次再说
            self.db.execute("UPDATE facts SET embedding=? WHERE id=?", (blob, int(fid)))
            done.append(fid)
        if done:
            self.clear_embed_pending(done)
            self.db.commit()
            self._invalidate_active()
            try:                            # 补了几条要能看见，不然等于没做
                with open(embed.EMBED_LOG, "a", encoding="utf-8") as fh:
                    fh.write("%s\t补向量\t补成 %d 条\t剩余待补 %d\n"
                             % (time.strftime("%Y-%m-%d %H:%M:%S"), len(done),
                                len(self.pending_embed_ids())))
            except Exception:
                pass
        return len(done)

    def mark_embed_pending(self, fact_id):
        """把这条事实记进「待补向量」清单（随写入同一个事务提交）。"""
        ids = self.pending_embed_ids()
        fid = int(fact_id)
        if fid in ids:
            return
        ids.append(fid)
        if len(ids) > self._PENDING_MAX:
            ids = ids[-self._PENDING_MAX:]
        self.db.execute("INSERT OR REPLACE INTO meta(k, v) VALUES (?, ?)",
                        (self._PENDING_KEY, json.dumps(ids)))

    def clear_embed_pending(self, ids=None):
        """补完向量后清账：给 ids 只去掉这些，给 None 则整条清单清空。"""
        if ids is None:
            self.db.execute("DELETE FROM meta WHERE k=?", (self._PENDING_KEY,))
            return
        left = [i for i in self.pending_embed_ids() if i not in set(int(x) for x in ids)]
        if left:
            self.db.execute("INSERT OR REPLACE INTO meta(k, v) VALUES (?, ?)",
                            (self._PENDING_KEY, json.dumps(left)))
        else:
            self.db.execute("DELETE FROM meta WHERE k=?", (self._PENDING_KEY,))

    # ---- 联想边（edges） ---------------------------------------------------
    #
    # 边只记录 active 事实之间的关系，方向统一存成 (小 id, 大 id)：查询时两个
    # 方向都取，等于无向图。同一对事实只会有一条边，kind 记最强的那个证据。
    def replace_edges(self, rows, kinds=None):
        """整批替换边；rows = [(source, target, kind, weight)]。

        ``kinds=None`` 清全部（重建）；给了 kinds 只换这几类，别类保留。
        返回写入条数。脚本可以反复跑：先清后写，不会重复插。
        """
        cur = self.db.cursor()
        if kinds:
            q = ",".join("?" * len(kinds))
            cur.execute(f"DELETE FROM edges WHERE kind IN ({q})", tuple(kinds))
        else:
            cur.execute("DELETE FROM edges")
        now = _now_text()
        payload = [(int(a), int(b), str(k), float(w), now) for a, b, k, w in rows]
        cur.executemany(
            "INSERT OR REPLACE INTO edges(source_id, target_id, kind, weight, created)"
            " VALUES (?,?,?,?,?)", payload)
        self.db.commit()
        return len(payload)

    def edge_count(self, kind=None):
        if kind:
            return self.db.execute("SELECT COUNT(*) FROM edges WHERE kind=?",
                                   (kind,)).fetchone()[0]
        return self.db.execute("SELECT COUNT(*) FROM edges").fetchone()[0]

    def neighbours(self, ids, kinds=None):
        """一批事实的邻居：{id: [(邻居 id, kind, weight)]}，两个方向都算。"""
        ids = [int(i) for i in (ids or ())]
        if not ids:
            return {}
        kinds = tuple(kinds) if kinds else None
        out = {}
        for i in range(0, len(ids), 400):        # sqlite 参数上限 999
            chunk = ids[i:i + 400]
            q = ",".join("?" * len(chunk))
            if kinds:
                kq = ",".join("?" * len(kinds))
                sql = (f"SELECT source_id, target_id, kind, weight FROM edges"
                       f" WHERE source_id IN ({q}) AND kind IN ({kq})")
                rev = (f"SELECT target_id, source_id, kind, weight FROM edges"
                       f" WHERE target_id IN ({q}) AND kind IN ({kq})")
                args = tuple(chunk) + kinds
            else:
                sql = (f"SELECT source_id, target_id, kind, weight FROM edges"
                       f" WHERE source_id IN ({q})")
                rev = (f"SELECT target_id, source_id, kind, weight FROM edges"
                       f" WHERE target_id IN ({q})")
                args = tuple(chunk)
            for a, b, k, w in self.db.execute(sql, args):
                out.setdefault(a, []).append((b, k, float(w)))
                out.setdefault(b, []).append((a, k, float(w)))
            for b, a, k, w in self.db.execute(rev, args):
                out.setdefault(b, []).append((a, k, float(w)))
                out.setdefault(a, []).append((b, k, float(w)))
        # 同一条边会从两个查询里各出现一次，去重
        for k, lst in out.items():
            seen, uniq = set(), []
            for b, kind, w in lst:
                if b in seen:
                    continue
                seen.add(b)
                uniq.append((b, kind, w))
            out[k] = uniq
        return out

    def active_ids(self, ids):
        """这批 id 里还活着（status='active'）的那些。"""
        ids = [int(i) for i in (ids or ())]
        if not ids:
            return set()
        alive = set()
        for i in range(0, len(ids), 400):
            chunk = ids[i:i + 400]
            q = ",".join("?" * len(chunk))
            alive |= {r[0] for r in self.db.execute(
                f"SELECT id FROM facts WHERE status='active' AND id IN ({q})",
                tuple(chunk))}
        return alive

    def expand(self, seeds, hops=2, decays=(0.6, 0.35), kinds=None, per_node=8):
        """沿边走 hops 跳，返回 {fact_id: (score, hop)}，不含种子。

        一跳 = 种子的召回分 × decays[0] × 边权，二跳 = 一跳分 × decays[1] × 边权；
        同一节点被多条路径摸到时取最高分。``per_node`` 是每个节点每跳最多走几条，
        防止热门节点把候选炸开。
        """
        if not seeds or hops <= 0:
            return {}
        frontier = {int(k): float(v) for k, v in seeds.items()}
        best = {k: (v, 0) for k, v in frontier.items()}
        for hop in range(1, hops + 1):
            if not frontier:
                break
            decay = decays[min(hop, len(decays)) - 1]
            nb = self.neighbours(list(frontier.keys()), kinds)
            cand = {}
            for src, score in frontier.items():
                for dst, _kind, w in sorted(nb.get(src, []), key=lambda t: -t[2])[:per_node]:
                    if dst in seeds:
                        continue
                    s = score * decay * w
                    if s <= cand.get(dst, 0.0):
                        continue
                    cand[dst] = s
            # 作废的节点不许进前沿：以前走完才在 memory.l2_block 里过 active_ids，
            # 它自己拿不到加分，却仍能当二跳的中转（A—B—C，B 被作废照样把 C 带出来）。
            # 每跳先刨掉非 active 的候选，再更新 best / frontier。
            alive = self.active_ids(list(cand))
            if len(alive) != len(cand):
                cand = {k: s for k, s in cand.items() if k in alive}
            for dst, s in cand.items():
                if s > best.get(dst, (-1.0, 0))[0]:
                    best[dst] = (s, hop)
            frontier = cand
        return {k: v for k, v in best.items() if k not in seeds}

    def reinforce(self, ids, now=None):
        """One review per fact per cooldown window — the spacing effect, not a counter."""
        import datetime as _dt

        import forgetting
        if not ids:
            return 0
        stamp = (now or _dt.datetime.utcnow()).strftime("%Y-%m-%d %H:%M:%S")
        rows = self.db.execute(
            "SELECT id, reps, last_seen, ts FROM facts WHERE id IN (%s)"
            % ",".join("?" * len(ids)), tuple(ids)).fetchall()
        bumped = 0
        bumped_ids = []
        for fid, reps, seen, ts in rows:
            # pass `now` through: comparing the stamp against the wall clock made
            # the cooldown wrong whenever a caller supplied its own clock
            if not forgetting.reinforce_due({"last_seen": seen, "ts": ts}, now):
                continue
            self.db.execute(
                "UPDATE facts SET reps=?, last_seen=? WHERE id=?",
                (min(forgetting.REPS_CAP, int(reps or 0) + 1), stamp, fid))
            bumped_ids.append(fid)
            bumped += 1
        if bumped:
            self.db.commit()
            # 就地更新缓存里的那几条：复习每轮都发生，整份作废等于没缓存
            for cache in self._active_cache.values():
                for d in cache:
                    if d["id"] in bumped_ids:
                        d["reps"] = min(forgetting.REPS_CAP, int(d.get("reps") or 0) + 1)
                        d["last_seen"] = stamp
        return bumped

    def _active_rows(self, scenario=None):
        """Light rows for dedupe/conflict: no embedding unpack, no 500-row cap.

        The old cap meant the 501st fact silently stopped being deduped or
        superseded — a memory that quietly stops updating is worse than one that
        errors. These tables stay small (thousands), so a full scan is fine; only
        recall caps its window.
        """
        where, args = "status='active'", []
        if scenario:
            where += " AND (scenario='' OR scenario=?)"
            args.append(scenario)
        return self.db.execute(
            "SELECT id, subject, predicate, object, kind, importance, confidence, text"
            f" FROM facts WHERE {where} ORDER BY id DESC", tuple(args)).fetchall()

    def find_duplicate(self, text, vec, kind="fact", threshold=0.985,
                       subject="", predicate="", obj="", scenario=None):
        """Return (id, how) of an existing fact that means the same thing.

        Two facts collide only when they occupy the same slot (subject+predicate)
        and their values agree, or when the whole sentences are near-identical.
        Template sentences ('X 使用 Y') embed very close in nomic, so cosine alone
        must never merge facts — that collapsed 4-person team and user-name facts.
        """
        norm = _norm(text)
        slot_ok = bool(subject and predicate)
        rows = self._active_rows(scenario)
        exact_id = None
        for fid, fs, fp, fo, fk, _imp, _conf, ftext in rows:
            if _norm(ftext) == norm and fk == kind:
                exact_id = fid
                break
        if exact_id:
            return exact_id, "exact"
        if not slot_ok:
            return None, None
        # 同一槽的候选先筛出来，向量一次取完（原来在循环里逐条 SELECT，是 N+1）
        cand = [r for r in rows
                if r[4] == kind
                and _norm(r[1]) == _norm(subject)
                and _norm(r[2]) == _norm(predicate)]
        if not cand:
            return None, None
        vecs = {}
        if vec:
            ids = [r[0] for r in cand]
            marks = ",".join("?" * len(ids))
            for fid, blob in self.db.execute(
                    f"SELECT id, embedding FROM facts WHERE id IN ({marks})", ids):
                if blob:
                    vecs[fid] = embed.unpack(blob)
        for fid, fs, fp, fo, fk, _imp, _conf, ftext in cand:
            if object_similarity(obj, fo) >= 0.8:
                return fid, "same-slot"
            fvec = vecs.get(fid)
            if fvec and embed.cosine(vec, fvec) >= threshold:
                return fid, "paraphrase"
        return None, None

    @staticmethod
    def _entity_match(a, b):
        """Same entity, allowing the extractor's generic suffix ("项目" / "系统")."""
        a, b = _norm(a), _norm(b)
        if not a or not b:
            return False
        if a == b:
            return True
        short, long_ = (a, b) if len(a) <= len(b) else (b, a)
        if short not in long_:
            return False
        extra = long_.replace(short, "", 1).strip()
        return extra in ("", "项目", "系统", "用户", "团队", "产品", "服务")

    def find_conflict(self, subject, predicate, obj, kind="fact",
                      importance=0.5, confidence=0.8, scenario=None):
        """Active facts this new one replaces (strict slot match, may be several).

        An empty subject/predicate never conflicts: the first version let an
        extractor slip ("用户 预算 15000") silently overwrite "Aurora 预算 8000".
        """
        subj, pred = _norm(subject), _norm(predicate)
        if not subj or not pred:
            return []
        # an extraction that dropped the value ("周会时间是下午") cannot prove that
        # the old value changed: without this guard object_similarity("", old)=0
        # read as "different value" and superseded a correct fact
        if not _norm(obj):
            return []
        out = []
        for fid, fs, fp, fo, fk, fimp, fconf, _t in self._active_rows(scenario):
            if not self._entity_match(subj, fs):
                continue
            fpn = _norm(fp)
            if not fpn or _pred_key(fpn) != _pred_key(pred):
                continue
            if object_similarity(obj, fo) >= 0.8:
                continue
            # a low-confidence local extraction must not overwrite a hard decision
            if fk == "constraint" and (fimp or 0) > importance:
                continue
            if confidence < 0.6 and (fconf or 0.8) >= 0.8:
                continue
            out.append(fid)
        return out

    def slot_occupied(self, subject, predicate, obj=None, min_confidence=0.0, scenario=None):
        """True when another active fact already fills this slot with a value.

        Used to refuse two active truths for one slot: an empty object (extractor
        dropped the value) or a low-confidence local guess must not be added next
        to a confident cloud fact — both would be injected into L2 together and
        the wrong one can win on recency.
        """
        subj, pred = _norm(subject), _norm(predicate)
        if not subj or not pred:
            return False
        for _fid, fs, fp, fo, _fk, _fimp, fconf, _t in self._active_rows(scenario):
            if not self._entity_match(subj, fs):
                continue
            if not fp or _pred_key(_norm(fp)) != _pred_key(pred):
                continue
            if (fconf or 0.8) < min_confidence:
                continue
            if obj is not None and object_similarity(obj, fo) >= 0.8:
                continue          # same value: that is a duplicate, not a conflict
            return True
        return False

    def supersede(self, old_id, new_id, commit=True):

        self.db.execute(
            "UPDATE facts SET status='superseded', supersedes=?, superseded_at=?"
            " WHERE id=?", (new_id, _now_text(), old_id))
        if commit:
            self.db.commit()
        # The status changed, so every cached active list still holds the row that
        # was just replaced: without this a recall right after a supersede keeps
        # serving the old value. Supersedes are rare, so dropping the whole cache
        # is cheaper than patching the entries in place (what reinforce() does).
        self._invalidate_active()

    def fact_count(self):
        return self.db.execute("SELECT COUNT(*) FROM facts WHERE status='active'").fetchone()[0]

    def fact_history(self, subject, predicate):
        rows = self.db.execute(
            "SELECT ts, text, status FROM facts WHERE subject=? AND predicate=? ORDER BY id",
            (subject, predicate)).fetchall()
        return [{"ts": r[0], "text": r[1], "status": r[2]} for r in rows]

    def history_facts(self, subjects, limit=8):
        """Superseded values for the given subjects — used by 'what changed' queries."""
        subjects = [s for s in subjects if s]
        if not subjects:
            return []
        marks = ",".join("?" * len(subjects))
        rows = self.db.execute(
            f"SELECT id, ts, subject, text, kind, superseded_at, predicate, object FROM facts"
            f" WHERE status='superseded' AND subject IN ({marks})"
            f" ORDER BY id DESC LIMIT ?",
            (*subjects, limit)).fetchall()
        return [{"id": r[0], "ts": r[1], "subject": r[2], "text": r[3],
                 "kind": r[4], "superseded_at": r[5], "predicate": r[6],
                 "object": r[7]} for r in reversed(rows)]

    # ---- legacy L2 API (compat with seed/c_group) --------------------------
    def add_l2(self, ts, topic, facts, prefs=None, raw_ref=""):
        for f in facts:
            self.add_fact(ts=ts, topic=topic or "", text=f, subject=topic or "", source="seed")
        for p in (prefs or []):
            self.add_fact(ts=ts, topic=topic or "", text=p, subject="用户", kind="pref", source="seed")

    def all_l2(self):
        grouped = {}
        for f in self.active_facts():
            g = grouped.setdefault(f["topic"] or "其他", {
                "id": f["id"], "ts": f["ts"], "topic": f["topic"], "facts": [], "prefs": []})
            (g["prefs"] if f["kind"] == "pref" else g["facts"]).append(f["text"])
        return list(grouped.values())

    # ---- L3 ---------------------------------------------------------------
    def add_l3(self, ts, session, turn, role, content, vec=None):
        if vec is None and embed.enabled():
            vec = embed.embed_one(content, "doc")
        self.db.execute(
            "INSERT INTO l3(ts, session, turn, role, content, embedding) VALUES (?,?,?,?,?,?)",
            (ts, session, turn, role, content, embed.pack(vec)),
        )
        self.db.commit()

    def recent_l3(self, session, limit=40):
        rows = self.db.execute(
            "SELECT ts, turn, role, content FROM l3 WHERE session=? ORDER BY id DESC LIMIT ?",
            (session, limit),
        ).fetchall()
        return list(reversed(rows))

    def l3_rows(self, session, limit=400):
        rows = self.db.execute(
            "SELECT id, ts, turn, role, content, embedding FROM l3 WHERE session=?"
            " ORDER BY id DESC LIMIT ?", (session, limit)).fetchall()
        out = [{"id": r[0], "ts": r[1], "turn": r[2], "role": r[3], "content": r[4],
                "vec": embed.unpack(r[5])} for r in reversed(rows)]
        return out

    def count_l3(self, session):
        return self.db.execute("SELECT COUNT(*) FROM l3 WHERE session=?", (session,)).fetchone()[0]

    # ---- maintenance ------------------------------------------------------
    def purge(self, session=None, before=None):
        """Delete stored memory (SPEC §6.4). Returns what was removed.

        `before` is an ISO-ish 'YYYY-MM-DD' or full timestamp; rows with ts NULL
        are kept unless a full purge (no filters) is requested.
        """
        where, args = [], []
        if session:
            where.append("session=?")
            args.append(session)
        if before:
            where.append("ts < ?")
            args.append(before)
        clause = (" WHERE " + " AND ".join(where)) if where else ""
        counts = {}
        for table in ("facts", "l3"):
            counts[table] = self.db.execute(
                f"SELECT COUNT(*) FROM {table}{clause}", args).fetchone()[0]
            self.db.execute(f"DELETE FROM {table}{clause}", args)
        if not where:                      # full purge also clears the profile
            self.db.execute("UPDATE l1 SET summary='', updated='' WHERE id=1")
        self.db.commit()
        # Rows were deleted: a cached active list would keep serving memory the
        # caller was told no longer exists.
        self._invalidate_active()
        return counts

    def clear(self):
        for t in ("l1", "facts", "l3"):
            self.db.execute(f"DELETE FROM {t}")
        self.db.execute("INSERT OR IGNORE INTO l1(id, summary, updated) VALUES (1,'','')")
        self.db.commit()
        self._invalidate_active()

    def stats(self):
        return {
            "facts": self.fact_count(),
            "superseded": self.db.execute("SELECT COUNT(*) FROM facts WHERE status='superseded'").fetchone()[0],
            "l3": self.db.execute("SELECT COUNT(*) FROM l3").fetchone()[0],
            "l1_chars": len(self.get_l1()),
            "db_kb": round(os.path.getsize(self.path) / 1024, 1) if os.path.exists(self.path) else 0,
        }
