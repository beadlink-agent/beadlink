"""存真记忆后端：把核心的结构化记忆接到 neurons 的 HTTP 接口上。

设计要点
--------
* 不改核心的存储层：直接复用 `core/store.py`、`core/memory.py`、`core/agent.py`。
* 对外形状与 `brain.Brain` 完全一致（recall/learn/stats/graph/consolidate），
  这样 `web/index.html` 不用改一行。
* 召回走 DBMT 的预算化召回（L1/L2/L3 + 历史块），返回的 `neurons` 只是
  “这次召回命中的事实”，`content` 用事实原文，`cluster` 用主语——图视图因此
  天然按项目分簇。
* 写入走 DBMT 的抽取 + 去重 + 覆盖链（`Agent._extract_one` → `_store_facts`），
  不另写一套。

开关：`server.py --backend core` 或环境变量 `NEURONS_BACKEND=core`。
"""

from __future__ import annotations

import os
import sys
import threading
import time
from collections import deque
from pathlib import Path

ROOT = Path(__file__).resolve().parent
CORE_DIR = ROOT.parent / "core"   # 2026-12-02 由 dbmt 改名
if str(CORE_DIR) not in sys.path:
    sys.path.insert(0, str(CORE_DIR))

import config            # noqa: E402  (core/config.py)
import forgetting as dbmt_forgetting   # noqa: E402
import memory as dbmt_memory   # noqa: E402
import prompts           # noqa: E402
import scenario as dbmt_scenario  # noqa: E402  (档位注册表，用来判断场景标签认不认领)
import store as dbmt_store     # noqa: E402
import utils             # noqa: E402


EXTRACT_CHUNK_CHARS = int(os.environ.get("NEURONS_EXTRACT_CHUNK", "1200"))


def _split_for_extract(text: str, limit: int = 0) -> list[str]:
    """长文本按行切成不超过 limit 字的块。

    一次抽取的提示词只保留 EXTRACT_MAX_TOKENS 那么多字，整篇塞进去后半截会被
    丢掉；切块后每块都完整进提示词，代价是几次调用。2026-11-22 修：之前整篇
    塞进去，主抽取返回空，又落到本机不存在的 qwen2.5:1.5b，整次 learn 归零。
    """
    limit = limit or EXTRACT_CHUNK_CHARS
    text = (text or "").strip()
    if not text:
        return []
    if len(text) <= limit:
        return [text]
    chunks: list[str] = []
    cur = ""
    for line in text.splitlines(keepends=True):
        if len(line) > limit:
            line = line[:limit]
        if cur and len(cur) + len(line) > limit:
            chunks.append(cur)
            cur = ""
        cur += line
    if cur.strip():
        chunks.append(cur)
    return chunks


class CoreBackend:
    name = "core"

    def __init__(self, db_path: str | Path | None = None):
        # 服务自己的库，避免和评测/聊天共用一个文件：core/data/dbmt.db 里常驻着
        # 黄金集的 Aurora/Orion 事实，对外服务不该把它们当成用户记忆。
        # 想让服务与 chat.py 共用记忆，传 --db ../core/data/dbmt.db。
        self.path = Path(db_path or os.environ.get("NEURON_DB")
                         or (ROOT / "data" / "memory.db"))
        self.store = dbmt_store.Store(str(self.path))
        self.lock = threading.RLock()
        # 抽取是重活（云端 1-30 s、本地 7B 更久），HTTP 请求里同步做会把
        # /api/learn 拖到超时，所以默认排队、后台单线程跑，接口立刻返回。
        self.async_learn = os.environ.get("NEURONS_LEARN_ASYNC", "1") not in ("0", "false", "no")
        self._queue: list[dict] = []
        self._worker: threading.Thread | None = None
        self._cv = threading.Condition()
        self._turns: dict[str, int] = {}
        self.last_result: dict = {}
        self._busy = False
        # 记忆活动流：网页/终端要能“边工作边看见”有没有写入、写了几条、
        # 这次召回命中了什么。只放内存环形缓冲，重启即清空，不写库。
        self._events: deque = deque(maxlen=400)
        self._seq = 0

    # ------------------------------------------------------------------ 内部
    def _agent(self):
        # 延迟导入：agent.py 会连带加载 clients/config，服务启动时不必付这份开销
        from agent import Agent
        return Agent(self.store, extract=False)

    def _event(self, kind: str, **kw) -> dict:
        with self.lock:
            self._seq += 1
            ev = {"seq": self._seq, "ts": time.strftime("%H:%M:%S"), "kind": kind}
            ev.update(kw)
            self._events.append(ev)
            return ev

    def events(self, since: int = 0, limit: int = 50) -> dict:
        with self.lock:
            if since:
                evs = [e for e in self._events if e["seq"] > since]
            else:
                evs = list(self._events)
            return {"events": evs[-max(1, limit):], "seq": self._seq}

    def _next_turn(self, session: str) -> int:
        with self.lock:
            n = self._turns.get(session, 0) + 1
            self._turns[session] = n
        return n

    def _fact_row(self, fid: int):
        rows = self.store.facts_by_ids([fid])
        return rows[0] if rows else None

    def _edges(self, facts: list[dict]) -> list[dict]:
        """同主语互连（subject 边）+ 覆盖关系（superseded 边）。"""
        out = []
        by_subject: dict[str, list[str]] = {}
        for f in facts:
            by_subject.setdefault((f.get("subject") or "（通用）"), []).append(str(f["id"]))
        for subject, ids in by_subject.items():
            for i in range(len(ids) - 1):
                out.append({"src": ids[i], "dst": ids[i + 1],
                            "kind": "subject", "weight": 0.6})
        ids = {str(f["id"]) for f in facts}
        if ids:
            q = ",".join("?" * len(ids))
            for r in self.store.db.execute(
                f"SELECT id, supersedes FROM facts WHERE id IN ({q}) AND supersedes IS NOT NULL",
                tuple(int(i) for i in ids),
            ).fetchall():
                if str(r[1]) in ids:
                    out.append({"src": str(r[1]), "dst": str(r[0]),
                                "kind": "superseded", "weight": 0.9})
        return out

    # ------------------------------------------------------------------ 读
    def recall(self, query: str, k: int = 12, synthesize: bool = False, session: str = "http",
               scenario: str = "", assoc=None, assoc_mode=None, mode: str = "",
               tier: str = "compact") -> dict:
        t0 = time.time()
        # 档位：compact（默认，只给 L1+L2）/ long-context（L1+L2+L3 原话）。
        # 以前把 "compact" 写死在下一处调用里，L3 永远进不来（2026-12-18 A1）。
        if tier not in ("compact", "long-context"):
            tier = "compact"
        # 评测专用的全排名通道（2026-12-09，W120）。生产路径走下面那条，一个字节都不变。
        if (mode or "").strip().lower() == "search":
            return self._recall_search(query, k=k, scenario=scenario, assoc=assoc,
                                       assoc_mode=assoc_mode, t0=t0)
        # 熔断恢复后自动补向量：每次召回顺带补几条，不等人跑脚本（2026-12-13 定）
        try:
            if self.store.pending_embed_ids():
                self.store.backfill_pending(limit=3)
        except Exception:
            pass
        mem = dbmt_memory.recall(self.store, "normal", tier, query, session,
                                 reinforce=True, scenario=scenario or None, assoc=assoc,
                                 assoc_mode=assoc_mode)
        facts = []
        rows_by_id = {r["id"]: r for r in
                      self.store.facts_by_ids((mem.get("fact_ids") or [])[:max(1, k)])}
        fact_scores = mem.get("fact_scores") or {}
        for fid in (mem.get("fact_ids") or [])[:max(1, k)]:
            row = rows_by_id.get(fid)
            if row:
                facts.append(self._neuron(row, scenario=scenario, score=fact_scores.get(int(fid))))
        out = {
            "query": query,
            "neurons": facts,
            "edges": self._edges([rows_by_id[int(f["id"])] for f in facts
                                  if int(f["id"]) in rows_by_id]),
            "ms": int((time.time() - t0) * 1000),
            "seeds": [f["id"] for f in facts[:3]],
            # DBMT 的预算化正文：调用方可以直接把它插进 system prompt
            "prompt": mem.get("text") or "",
            "tokens": mem.get("tokens") or 0,
            "budget": mem.get("budget") or 0,
            "blocks": mem.get("blocks") or [],
            "fact_ids": list(mem.get("fact_ids") or []),
            "assoc": mem.get("assoc") or {},
            # 本次召回有没有用上向量：False = 查询向量没算出来，走的是纯字面打分。
            # 以前这种情况静默降级，调用方以为语义也参与了（ag-114）。
            "vector_used": bool(mem.get("vector_used", True)),
            "degraded": mem.get("degraded"),
            "l3_included": (mem.get("n_l3") or 0) > 0,
        }
        self._event("recall", query=query[:40], hits=len(facts),
                    tokens=mem.get("tokens") or 0)
        if synthesize and out["prompt"]:
            out["answer"] = self._synthesize(query, out["prompt"])
        return out

    def _neuron(self, row, scenario: str = "", score=None) -> dict:
        """一条事实的对外形状。生产与评测两条路共用，免得两边字段慢慢长歪。

        `score`（2026-12-09，W124）：必须是决定排序的那个合成分。以前这里写的是
        `row["importance"]`——那是数据库里每条事实预标的静态权重，跟本次问什么无关，
        结果七道不相干的题榜首都报 0.9，调用方没法分辨「贴得近」和「不相干」。
        静态权重没丢，挪到单独的 `importance` 字段；`score_basis` 说明这次的 score
        是不是合成分（主题步骤块里的条目不走打分排序，只能退回来报 importance）。
        """
        imp = round(float(row.get("importance") or 0.5), 3)
        has_score = score is not None
        return {
            "id": str(row["id"]),
            "content": row.get("text") or "",
            "kind": row.get("kind") or "fact",
            "cluster": (row.get("subject") or "").strip() or "（通用）",
            "strength": round(float(row.get("confidence") or 0.5), 3),
            "similarity": None,
            "activation": None,
            "score": round(float(score), 4) if has_score else imp,
            "score_basis": "composite" if has_score else "importance",
            "importance": imp,
            "retention": round(dbmt_forgetting.retention(row, scenario=scenario or None), 3),
            "reps": int(row.get("reps") or 0),
            "created": row.get("ts") or "",
            "entities": [row.get("subject")] if row.get("subject") else [],
            "predicate": row.get("predicate") or "",
            "object": row.get("object") or "",
        }

    def _recall_search(self, query: str, k: int = 20, scenario: str = "", assoc=None,
                       assoc_mode=None, t0=None) -> dict:
        """评测通道：整库真实排名，不按 prompt 预算截断（W120）。

        响应里带 ``mode="search"``，调用方不可能把它当成生产结果；``k`` 只决定
        ``neurons`` 里放几条（带正文，给人看），全量名次在 ``ranking`` 里。
        刻意不出 ``edges``：那是给前端画图用的，1129 条事实的边既没用又会撞 SQL 变量上限。
        """
        t0 = t0 if t0 is not None else time.time()
        res = dbmt_memory.rank_facts(self.store, query, scenario=scenario or None,
                                     assoc=assoc, assoc_mode=assoc_mode)
        ranking = res.get("ranking") or []
        rank_of = {fid: rank for fid, rank, _s in ranking}
        score_of = {fid: score for fid, _r, score in ranking}
        top_ids = [fid for fid, _r, _s in ranking[:max(1, int(k))]]
        rows_by_id = {r["id"]: r for r in self.store.facts_by_ids(top_ids)}
        facts = []
        for fid in top_ids:
            row = rows_by_id.get(fid)
            if row:
                n = self._neuron(row, scenario=scenario, score=score_of.get(fid))
                n["rank"] = rank_of.get(fid)
                facts.append(n)
        out = {
            "mode": "search",
            "query": query,
            "neurons": facts,
            "edges": [],
            "fact_ids": res.get("fact_ids") or [],
            "ranking": ranking,
            "total_scored": res.get("total") or 0,
            "ms": int((time.time() - t0) * 1000),
            "vector_used": bool(res.get("vector_used", True)),
            "degraded": res.get("degraded"),
        }
        self._event("recall_search", query=query[:40], hits=len(facts),
                    total=out["total_scored"])
        return out

    def _synthesize(self, query: str, block: str) -> str:
        try:
            from clients import make_client
            c = make_client("normal")
            r = c.chat(
                [{"role": "system", "content": prompts.SYSTEM},
                 {"role": "user", "content": dbmt_memory.memory_prompt({"text": block}, query)}],
                num_predict=config.MAX_OUTPUT["normal"],
                timeout=config.CHAT_DEADLINE, deadline=config.CHAT_DEADLINE,
            )
            return (r.get("text") or "").strip()
        except Exception as exc:  # 合成失败不该让召回失败
            return f"（合成失败：{exc}）"

    def stats(self) -> dict:
        c = self.store.db
        active = c.execute("SELECT COUNT(*) FROM facts WHERE status='active'").fetchone()[0]
        sup = c.execute("SELECT COUNT(*) FROM facts WHERE status='superseded'").fetchone()[0]
        kinds = [{"kind": r[0], "n": r[1]} for r in c.execute(
            "SELECT kind, COUNT(*) FROM facts WHERE status='active' GROUP BY kind").fetchall()]
        subjects = [{"cluster": r[0] or "（通用）", "n": r[1]} for r in c.execute(
            "SELECT subject, COUNT(*) FROM facts WHERE status='active' GROUP BY subject"
            " ORDER BY COUNT(*) DESC").fetchall()]
        l1 = c.execute("SELECT summary FROM l1 WHERE id=1").fetchone()
        l3 = c.execute("SELECT COUNT(*) FROM l3").fetchone()[0]
        size = self.path.stat().st_size / 1e6 if self.path.exists() else 0.0
        decay = dbmt_forgetting.buckets(self.store.active_facts())
        # 2026-12-09（ag-114）：三只「静默失败」的眼睛。归零之前不开检索优化。
        #   zero_vector       —— active 但没向量的条数（只能走词法，余弦恒 0）
        #   scenario_filtered —— 带了一个没人认领的场景标签、任何召回都看不到的条数
        #   embed_pending     —— 写入口记账、等 reembed 补的条数
        # 档位名单从 scenario.names() 现取，不写死 general/code：以后新增档位不用改这里。
        known = [n.strip().lower() for n in dbmt_scenario.names()]
        places = ",".join("?" * len(known))
        zero_vec = c.execute(
            "SELECT COUNT(*) FROM facts WHERE status='active' AND embedding IS NULL").fetchone()[0]
        scenario_filtered = c.execute(
            "SELECT COUNT(*) FROM facts WHERE status='active' AND trim(scenario)<>''"
            " AND lower(trim(scenario)) NOT IN (%s)" % places, known).fetchone()[0]
        return {
            "backend": self.name,
            "neurons": active,
            "synapses": sum(len(v) - 1 for v in
                            self._by_subject().values() if len(v) > 1) + sup,
            "clusters": len(subjects),
            "kinds": kinds,
            "edge_kinds": [{"kind": "subject"}, {"kind": "superseded"}],
            "subjects": subjects,
            "superseded": sup,
            "l3_turns": l3,
            "decay": decay,
            "health": {
                "zero_vector": zero_vec,
                "scenario_filtered": scenario_filtered,
                "embed_pending": len(self.store.pending_embed_ids()),
            },
            "profile": (l1[0] if l1 else "") or "",
            "db": str(self.path), "db_mb": round(size, 2),
            "queue": len(self._queue) + (1 if self._busy else 0),
            "last_learn": self.last_result,
        }

    def _by_subject(self) -> dict[str, list[str]]:
        out: dict[str, list[str]] = {}
        for r in self.store.db.execute(
                "SELECT id, subject FROM facts WHERE status='active'").fetchall():
            out.setdefault((r[1] or "（通用）"), []).append(str(r[0]))
        return out

    def graph(self, limit: int = 800) -> dict:
        rows = self.store.db.execute(
            "SELECT id, text, kind, subject, confidence, importance, ts, reps, last_seen"
            " FROM facts WHERE status='active' ORDER BY id DESC LIMIT ?", (limit,)).fetchall()
        nodes = [{"id": str(r[0]), "content": r[1], "kind": r[2],
                  "cluster": (r[3] or "（通用）"), "strength": round(float(r[4] or 0.5), 3),
                  "fired": int(r[7] or 0), "created": r[6],
                  "retention": round(dbmt_forgetting.retention(
                      {"ts": r[6], "last_seen": r[8], "reps": r[7],
                       "kind": r[2], "importance": r[5]}), 3)} for r in rows]
        chosen = {n["id"] for n in nodes}
        links = []
        for subject, ids in self._by_subject().items():
            ids = [i for i in ids if i in chosen]
            for i in range(len(ids) - 1):
                links.append({"src": ids[i], "dst": ids[i + 1], "kind": "subject", "weight": 0.6})
        clusters = [{"id": i, "name": s, "size": len(ids)}
                    for i, (s, ids) in enumerate(self._by_subject().items())]
        return {"nodes": nodes, "links": links, "clusters": clusters}

    # ------------------------------------------------------------------ 写
    def learn(self, text: str, source: str = "http", session: str | None = None,
              scenario: str = "") -> dict:
        text = (text or "").strip()
        if not text:
            return {"added": [], "merged": [], "memories": 0}
        session = session or "http"
        turn = self._next_turn(session)
        self.store.add_l3(utils.now(), session, turn, "用户", text)
        item = {"text": text, "source": source, "session": session, "turn": turn,
                "ts": utils.now(), "scenario": scenario or ""}
        if self.async_learn:
            with self._cv:
                self._queue.append(item)
                if self._worker is None or not self._worker.is_alive():
                    self._worker = threading.Thread(target=self._worker_loop, daemon=True)
                    self._worker.start()
                self._cv.notify_all()
            self._event("learn", session=session, turn=turn, text=text[:60],
                        queued=len(self._queue) + 1)
            return {"accepted": True, "queued": len(self._queue), "session": session,
                    "turn": turn, "memories": 0,
                    "note": "抽取在后台进行；用 /api/stats 的 queue 或 /api/learn?wait=1 查看结果"}
        return self._learn_sync(item)

    def _learn_sync(self, item: dict) -> dict:
        chunks = _split_for_extract(item["text"])
        if not chunks:
            return {"added": [], "merged": [], "memories": 0}
        total = 0
        models: list[str] = []
        try:
            for chunk in chunks:
                n, model = self._agent()._extract_one(
                    item["session"], item["turn"], chunk, None,
                    scenario=item.get("scenario") or None)
                total += n
                models.append(model)
        except Exception as exc:
            self._event("error", text=item["text"][:60],
                        error=f"{type(exc).__name__}: {exc}")
            return {"added": [], "merged": [], "memories": total,
                    "error": f"{type(exc).__name__}: {exc}"}
        model_names = ", ".join(sorted(set(models)))
        self._event("stored", n=total, model=model_names, text=item["text"][:60],
                    session=item["session"], turn=item["turn"], chunks=len(chunks))
        return {"added": [{"content": item["text"][:80]}], "merged": [],
                "memories": total, "model": model_names,
                "session": item["session"], "turn": item["turn"],
                "chunks": len(chunks)}

    def _worker_loop(self):
        while True:
            with self._cv:
                while not self._queue:
                    self._cv.wait(0.5)
                item = self._queue.pop(0)
                self._busy = True
            try:
                self.last_result = self._learn_sync(item)
            except Exception as exc:
                # 以前这里静默 pass：抽取失败时 /api/learn 已经返回 accepted，
                # 调用方永远看不到为什么没写成。
                self.last_result = {"error": f"{type(exc).__name__}: {exc}",
                                    "session": item.get("session"), "turn": item.get("turn")}
            finally:
                # 队列在抽取开始前就 pop 了，只看 len(_queue) 会把“正在抽取”
                # 报成 0，调用方误以为已完成。
                with self._cv:
                    self._busy = False

    def flush(self, timeout: float = 60.0) -> bool:
        """等待后台抽取清空（测试与优雅退出用）。"""
        end = time.time() + timeout
        while time.time() < end:
            with self._cv:
                if not self._queue and not self._busy:
                    return True
            time.sleep(0.1)
        return False

    def consolidate(self) -> dict:
        """DBMT 没有图式衰减：这里做“去重 + 空值清理 + 重建画像”。"""
        fixed = 0
        rows = self.store.db.execute(
            "SELECT id, text FROM facts WHERE status='active'").fetchall()
        seen: dict[str, int] = {}
        for fid, text in rows:
            key = " ".join((text or "").split())
            if key in seen:
                self.store.supersede(seen[key], fid)
                fixed += 1
            else:
                seen[key] = fid
        self.store.db.commit()
        refreshed = False
        try:
            self._agent().refresh_profile()
            refreshed = True
        except Exception:
            pass
        self._event("consolidate", superseded=fixed, profile=refreshed)
        return {"superseded_duplicates": fixed, "profile_refreshed": refreshed}
