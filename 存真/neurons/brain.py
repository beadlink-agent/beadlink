"""神经元记忆网络 — neuron memory engine.

节点 = 原子记忆（神经元），边 = 突触（语义/实体/时序/关系），
回忆 = 从种子神经元沿突触扩散激活，巩固 = 聚类 + 命名 + 合并 + 衰减。
小模型（Ollama）负责抽取、命名、判定关系；nomic-embed-text 负责向量。
"""
from __future__ import annotations

import argparse
import json
import math
import os
import re
import sqlite3
import sys
import threading
import time
import uuid
from pathlib import Path

import numpy as np
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parent
DEFAULT_DB = ROOT / "data" / "brain.db"
OLLAMA = os.environ.get("NEURON_OLLAMA", "http://127.0.0.1:11434")
EMBED_MODEL = os.environ.get("NEURON_EMBED_MODEL", "nomic-embed-text")
LLM_MODEL = os.environ.get("NEURON_LLM_MODEL", "qwen2.5:7b-instruct-q4_K_M")

if sys.stdout.encoding and sys.stdout.encoding.lower() != "utf-8":
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

EDGE_KIND_WEIGHT = {
    "semantic": 0.75,
    "entity": 0.95,
    "temporal": 0.40,
    "relation": 1.00,
    "member": 0.60,
}

EXTRACT_SYSTEM = """你是记忆抽取器，为一个长期记忆网络服务。
从给定内容中抽取值得长期记住的「原子记忆」。一条记忆只讲一件事，句子必须自包含、中文、能脱离上下文看懂。

示例输入：
昨天和产品开会，决定 Q4 把导出功能砍掉，因为维护成本太高。用户小林更喜欢深色主题。
示例输出：
{"memories":[
 {"content":"2026 年 Q4 产品会决定砍掉导出功能","kind":"decision","entities":["导出功能","Q4"],"importance":0.8},
 {"content":"砍掉导出功能的原因是维护成本太高","kind":"fact","entities":["导出功能"],"importance":0.7},
 {"content":"用户小林更喜欢深色主题","kind":"preference","entities":["小林","深色主题"],"importance":0.6}]}

只输出 JSON 对象，不要解释：
{"memories":[{"content":"一句自包含的中文陈述","kind":"fact|preference|decision|event|concept","entities":["实体1","实体2"],"importance":0.0-1.0}]}
规则：
- 保留具体的人名、项目名、路径、数字、版本号、偏好和结论。
- 一个句子里有几个独立事实就拆几条；数字、单位、地名都算信息。
- 跳过寒暄、重复、无信息量的内容；宁少勿滥，最多 12 条。
- 没有值得记住的内容就返回 {"memories":[]}。"""

REL_SYSTEM = """你判断两条记忆之间的关系。只输出 JSON：{"relations":[{"i":序号,"type":"causes|contradicts|refines|supports|example_of|part_of|related"}]}
i 是候选列表里的序号。没有明显关系就输出 {"relations":[]}。"""

NAME_SYSTEM = """你给一组记忆起一个简短的中文主题名。只输出 JSON：{"name":"2-6个字","summary":"一句话概括这组记忆的共同主题"}"""


# ---------------------------------------------------------------- Ollama
def _post(url: str, payload: dict, timeout: float = 600.0) -> dict:
    data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(url, data=data, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def embed(texts: list[str], kind: str = "document", timeout: float = 300.0) -> np.ndarray:
    # nomic-embed-text 用前缀区分文档/查询；bge-m3 等模型不需要，但不影响效果
    prefix = ""
    if EMBED_MODEL.startswith("nomic"):
        prefix = "search_document: " if kind == "document" else "search_query: "
    inputs = [prefix + t for t in texts]
    out = _post(f"{OLLAMA}/api/embed", {"model": EMBED_MODEL, "input": inputs}, timeout)
    vecs = np.asarray(out["embeddings"], dtype=np.float32)
    norms = np.linalg.norm(vecs, axis=1, keepdims=True)
    norms[norms == 0] = 1.0
    return vecs / norms


def chat_json(system: str, user: str, timeout: float = 900.0, temperature: float = 0.1) -> dict:
    payload = {
        "model": LLM_MODEL,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user},
        ],
        "stream": False,
        "format": "json",
        "options": {"temperature": temperature, "num_ctx": 8192},
    }
    out = _post(f"{OLLAMA}/api/chat", payload, timeout)
    raw = (out.get("message") or {}).get("content", "") or ""
    return _loads_loose(raw)


def _loads_loose(raw: str) -> dict:
    raw = raw.strip()
    try:
        return json.loads(raw)
    except Exception:
        pass
    start, end = raw.find("{"), raw.rfind("}")
    if start >= 0 and end > start:
        try:
            return json.loads(raw[start : end + 1])
        except Exception:
            pass
    m = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", raw, re.S)
    if m:
        try:
            return json.loads(m.group(1))
        except Exception:
            pass
    return {}


# ---------------------------------------------------------------- storage
SCHEMA = """
CREATE TABLE IF NOT EXISTS neurons (
    id TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'fact',
    source TEXT,
    session TEXT,
    strength REAL NOT NULL DEFAULT 1.0,
    importance REAL NOT NULL DEFAULT 0.5,
    embedding BLOB NOT NULL,
    cluster TEXT,
    created REAL NOT NULL,
    last_fired REAL,
    fired_count INTEGER NOT NULL DEFAULT 0,
    meta TEXT
);
CREATE TABLE IF NOT EXISTS synapses (
    src TEXT NOT NULL,
    dst TEXT NOT NULL,
    kind TEXT NOT NULL,
    weight REAL NOT NULL DEFAULT 0.5,
    cofire INTEGER NOT NULL DEFAULT 0,
    created REAL NOT NULL,
    last_fired REAL,
    PRIMARY KEY (src, dst, kind)
);
CREATE TABLE IF NOT EXISTS clusters (
    id TEXT PRIMARY KEY,
    name TEXT,
    summary TEXT,
    created REAL,
    updated REAL
);
CREATE TABLE IF NOT EXISTS episodes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts REAL NOT NULL,
    kind TEXT NOT NULL,
    payload TEXT
);
CREATE INDEX IF NOT EXISTS idx_syn_src ON synapses(src);
CREATE INDEX IF NOT EXISTS idx_syn_dst ON synapses(dst);
CREATE INDEX IF NOT EXISTS idx_neu_cluster ON neurons(cluster);
"""


class Brain:
    def __init__(self, db_path: str | Path = DEFAULT_DB):
        self.path = Path(db_path)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.lock = threading.RLock()
        self.conn = sqlite3.connect(str(self.path), check_same_thread=False)
        self.conn.row_factory = sqlite3.Row
        self.conn.executescript(SCHEMA)
        self.conn.commit()
        self._cache_ids: list[str] = []
        self._cache_mat: np.ndarray | None = None
        self._cache_n = -1

    # ------------------------------ vectors
    def _matrix(self) -> tuple[list[str], np.ndarray]:
        with self.lock:
            rows = self.conn.execute("SELECT id, embedding FROM neurons ORDER BY created").fetchall()
            if len(rows) != self._cache_n:
                ids = [r["id"] for r in rows]
                mat = (
                    np.vstack([np.frombuffer(r["embedding"], dtype=np.float32) for r in rows])
                    if rows
                    else np.zeros((0, 1), dtype=np.float32)
                )
                self._cache_ids, self._cache_mat, self._cache_n = ids, mat, len(rows)
            return self._cache_ids, self._cache_mat

    def _invalidate(self):
        self._cache_n = -1

    # ------------------------------ writes
    def add(self, content: str, kind: str = "fact", entities: list[str] | None = None,
            importance: float = 0.5, source: str = "", session: str | None = None,
            vec: np.ndarray | None = None, meta: dict | None = None) -> str:
        nid = uuid.uuid4().hex[:16]
        v = vec if vec is not None else embed([content])[0]
        now = time.time()
        with self.lock:
            self.conn.execute(
                "INSERT INTO neurons (id,content,kind,source,session,strength,importance,embedding,created,meta)"
                " VALUES (?,?,?,?,?,?,?,?,?,?)",
                (nid, content, kind, source, session, 1.0, float(importance),
                 v.astype(np.float32).tobytes(), now, json.dumps({"entities": entities or []}, ensure_ascii=False)),
            )
            self.conn.commit()
            self._invalidate()
        return nid

    def link(self, a: str, b: str, kind: str, weight: float):
        if a == b or weight <= 0:
            return
        weight = min(weight, 3.0)
        now = time.time()
        with self.lock:
            for s, d in ((a, b), (b, a)):
                self.conn.execute(
                    "INSERT INTO synapses (src,dst,kind,weight,created) VALUES (?,?,?,?,?)"
                    " ON CONFLICT(src,dst,kind) DO UPDATE SET weight=MIN(3.0, MAX(weight, excluded.weight))",
                    (s, d, kind, weight, now),
                )
            self.conn.commit()

    # ------------------------------ learn
    def learn(self, text: str, source: str = "manual", session: str | None = None,
              max_memories: int = 12) -> dict:
        text = text.strip()
        if not text:
            return {"added": [], "merged": [], "memories": 0}
        extracted = self.extract(text, max_memories)
        added, merged = [], []
        prev_in_session = self._last_in_session(session) if session else None

        for item in extracted:
            content = (item.get("content") or "").strip()
            if not content:
                continue
            kind = item.get("kind") or "fact"
            entities = [str(e).strip() for e in (item.get("entities") or []) if str(e).strip()]
            v = embed([content])[0]

            dup = self._find_duplicate(v, kind)
            if dup:
                self._reinforce(dup, 0.15)
                merged.append({"id": dup, "content": content})
                prev_in_session = prev_in_session or dup
                continue

            nid = self.add(content, kind=kind, entities=entities,
                           importance=float(item.get("importance") or 0.5),
                           source=source, session=session, vec=v)
            added.append({"id": nid, "content": content, "kind": kind})
            self._autolink(nid, v, entities, session, prev_in_session)
            prev_in_session = nid

        self.conn.execute(
            "INSERT INTO episodes (ts,kind,payload) VALUES (?,?,?)",
            (time.time(), "learn", json.dumps({"source": source, "added": len(added), "merged": len(merged)}, ensure_ascii=False)),
        )
        self.conn.commit()
        return {"added": added, "merged": merged, "memories": len(added) + len(merged)}

    def seed_lines(self, text: str, source: str = "seed", session: str | None = None) -> dict:
        """逐行灌入已经写好的原子记忆（跳过抽取），用于冷启动。"""
        added, merged = [], []
        prev = None
        for line in text.splitlines():
            content = line.strip().lstrip("-*0123456789. 、)）").strip()
            if len(content) < 6:
                continue
            kind = "fact"
            m = re.match(r"^【([^】]{1,10})】\s*", content)
            if m:
                tag = m.group(1)
                kind = {"决定": "decision", "偏好": "preference", "问题": "event",
                        "目标": "concept", "约束": "preference", "背景": "fact"}.get(tag, "fact")
                content = content[m.end():].strip()
            v = embed([content])[0]
            dup = self._find_duplicate(v, kind)
            if dup:
                self._reinforce(dup, 0.15)
                merged.append({"id": dup, "content": content})
                prev = prev or dup
                continue
            nid = self.add(content, kind=kind, source=source, session=session, vec=v)
            self._autolink(nid, v, [], session, prev)
            added.append({"id": nid, "content": content, "kind": kind})
            prev = nid
        self.conn.execute(
            "INSERT INTO episodes (ts,kind,payload) VALUES (?,?,?)",
            (time.time(), "seed", json.dumps({"added": len(added), "merged": len(merged)}, ensure_ascii=False)),
        )
        self.conn.commit()
        return {"added": added, "merged": merged, "memories": len(added) + len(merged)}

    def reembed(self, batch: int = 16, rebuild: bool = True,
                threshold: float = 0.50, topk: int = 3) -> dict:
        """换向量模型后重算所有神经元向量，并按相似度重建语义突触。"""
        rows = self.conn.execute("SELECT id, content FROM neurons ORDER BY created").fetchall()
        if not rows:
            return {"reembedded": 0, "model": EMBED_MODEL}
        for start in range(0, len(rows), batch):
            part = rows[start:start + batch]
            vecs = embed([r["content"] for r in part])
            for r, v in zip(part, vecs):
                self.conn.execute("UPDATE neurons SET embedding=? WHERE id=?",
                                  (v.astype(np.float32).tobytes(), r["id"]))
            print(f"  reembed {min(start + batch, len(rows))}/{len(rows)}", file=sys.stderr)
        self.conn.commit()
        self._invalidate()
        edges = 0
        if rebuild and len(rows) <= 5000:
            with self.lock:
                self.conn.execute("DELETE FROM synapses WHERE kind='semantic'")
                self.conn.commit()
            ids, mat = self._matrix()
            sims = mat @ mat.T
            np.fill_diagonal(sims, -1.0)
            for i, nid in enumerate(ids):
                for j in np.argsort(-sims[i])[:topk]:
                    s = float(sims[i][j])
                    if s < threshold:
                        break
                    self.link(ids[i], ids[j], "semantic", 0.25 + 0.75 * max(0.0, (s - 0.5) / 0.5))
                    edges += 1
            self._invalidate()
        return {"reembedded": len(rows), "model": EMBED_MODEL, "semantic_edges": edges}

    def extract(self, text: str, max_memories: int = 12) -> list[dict]:
        chunks = self._chunks(text, 4000)
        out: list[dict] = []
        for ch in chunks:
            try:
                res = chat_json(EXTRACT_SYSTEM, f"内容：\n{ch}\n\n最多 {max_memories} 条。")
            except Exception as exc:  # keep going on model errors
                print(f"[extract] model error: {exc}", file=sys.stderr)
                continue
            for m in (res.get("memories") or [])[:max_memories]:
                if isinstance(m, dict) and (m.get("content") or "").strip():
                    out.append(m)
        seen, uniq = set(), []
        for m in out:
            key = re.sub(r"\s+", "", m["content"]).lower()
            if key in seen:
                continue
            seen.add(key)
            uniq.append(m)
        return uniq[:max_memories]

    def _find_duplicate(self, vec: np.ndarray, kind: str) -> str | None:
        ids, mat = self._matrix()
        if not len(ids):
            return None
        sims = mat @ vec
        order = np.argsort(-sims)[:5]
        for idx in order:
            if sims[idx] < 0.90:
                break
            row = self.conn.execute("SELECT kind FROM neurons WHERE id=?", (ids[idx],)).fetchone()
            if row and row["kind"] == kind:
                return ids[idx]
        return None

    def _autolink(self, nid: str, vec: np.ndarray, entities: list[str],
                  session: str | None, prev: str | None):
        ids, mat = self._matrix()
        if len(ids) > 1:
            sims = mat @ vec
            sims[[i for i, x in enumerate(ids) if x == nid]] = -1
            order = np.argsort(-sims)[:6]
            cand = [(ids[i], float(sims[i])) for i in order if sims[i] >= 0.50]
            for other, sim in cand[:3]:
                self.link(nid, other, "semantic", 0.25 + 0.75 * max(0.0, (sim - 0.5) / 0.5))
            # entity overlap with wider candidates
            if entities:
                for other, _ in cand[:6]:
                    row = self.conn.execute("SELECT meta FROM neurons WHERE id=?", (other,)).fetchone()
                    try:
                        oe = set(json.loads(row["meta"] or "{}").get("entities") or []) if row else set()
                    except Exception:
                        oe = set()
                    if oe:
                        overlap = len(set(entities) & oe) / max(1, len(set(entities) | oe))
                        if overlap > 0:
                            self.link(nid, other, "entity", 0.3 + 0.7 * overlap)
        if prev:
            self.link(nid, prev, "temporal", 0.35)

    def _last_in_session(self, session: str) -> str | None:
        row = self.conn.execute(
            "SELECT id FROM neurons WHERE session=? ORDER BY created DESC LIMIT 1", (session,)
        ).fetchone()
        return row["id"] if row else None

    # ------------------------------ recall
    @staticmethod
    def _bigrams(s: str) -> set[str]:
        s = re.sub(r"\s+", "", s.lower())
        return {s[i:i + 2] for i in range(len(s) - 1)}

    def _lexical(self, query: str, ids: list[str]) -> np.ndarray:
        qb = self._bigrams(query)
        out = np.zeros(len(ids), dtype=np.float32)
        if not qb:
            return out
        rows = {r["id"]: r["content"] for r in
                self.conn.execute("SELECT id,content FROM neurons").fetchall()}
        for i, nid in enumerate(ids):
            cb = self._bigrams(rows.get(nid) or "")
            if not cb:
                continue
            inter = len(qb & cb)
            out[i] = inter / math.sqrt(len(qb) * len(cb))
        return out

    def recall(self, query: str, k: int = 12, hops: int = 3, synthesize: bool = False) -> dict:
        t0 = time.time()
        ids, mat = self._matrix()
        if not len(ids):
            return {"query": query, "neurons": [], "edges": [], "ms": 0}
        q = embed([query], kind="query")[0]
        sims = mat @ q
        lex = self._lexical(query, ids)
        mix = 0.70 * sims + 0.30 * lex
        order = np.argsort(-mix)
        seed_idx = [i for i in order[:6] if mix[i] >= 0.30]
        if not seed_idx:
            seed_idx = list(order[:3])

        act = np.zeros(len(ids), dtype=np.float32)
        for i in seed_idx:
            act[i] = max(0.1, float(max(0.0, sims[i])))

        adj = self._adjacency()
        for hop in range(max(1, hops)):
            nxt = np.zeros_like(act)
            for i, a in enumerate(act):
                if a <= 1e-4:
                    continue
                nb = adj.get(ids[i])
                if not nb:
                    continue
                tot = sum(w for _, w in nb) or 1.0
                for j, w in nb:
                    nxt[j] += a * (w / tot)
            act = np.clip(0.55 * act + 0.45 * nxt * (0.72 ** hop), 0.0, 1.0)
            for i in seed_idx:
                act[i] = max(act[i], float(sims[i]))

        strength = {r["id"]: float(r["strength"]) for r in
                    self.conn.execute("SELECT id,strength FROM neurons").fetchall()}
        score = 0.40 * act + 0.35 * np.clip(sims, 0, 1) + 0.15 * lex + 0.10 * np.array(
            [min(1.0, strength.get(i, 1.0) / 2.0) for i in ids], dtype=np.float32)
        score = score / (score.max() or 1.0)
        picked = [i for i in np.argsort(-score) if score[i] >= 0.12][:k]
        return self._pack(ids, sims, act, score, picked, query, t0, synthesize, q)

    def _pack(self, ids, sims, act, score, picked, query, t0, synthesize, q):
        nodes = []
        for i in picked:
            row = self.conn.execute("SELECT * FROM neurons WHERE id=?", (ids[i],)).fetchone()
            nodes.append({
                "id": row["id"], "content": row["content"], "kind": row["kind"],
                "cluster": row["cluster"], "strength": round(row["strength"], 3),
                "similarity": round(float(sims[i]), 3), "activation": round(float(act[i]), 3),
                "score": round(float(score[i]), 3), "created": row["created"],
                "entities": json.loads(row["meta"] or "{}").get("entities", []),
            })
        chosen = {n["id"] for n in nodes}
        edges = []
        if chosen:
            qmarks = ",".join("?" * len(chosen))
            for r in self.conn.execute(
                f"SELECT src,dst,kind,weight FROM synapses WHERE src IN ({qmarks}) AND dst IN ({qmarks})",
                (*chosen, *chosen),
            ):
                if r["src"] in chosen and r["dst"] in chosen:
                    edges.append({"src": r["src"], "dst": r["dst"], "kind": r["kind"], "weight": round(r["weight"], 3)})
        # Hebbian: co-activated neurons wire together
        self._fire([n["id"] for n in nodes], edges)
        out = {
            "query": query, "neurons": nodes, "edges": edges,
            "ms": int((time.time() - t0) * 1000),
            "seeds": [ids[i] for i in picked[:3]],
        }
        if synthesize and nodes:
            out["answer"] = self._synthesize(query, nodes)
        return out

    def _adjacency(self) -> dict[str, list[tuple[int, float]]]:
        ids, _ = self._matrix()
        pos = {nid: i for i, nid in enumerate(ids)}
        adj: dict[str, list[tuple[int, float]]] = {}
        total = max(1, len(ids))
        for r in self.conn.execute("SELECT src,dst,kind,weight FROM synapses"):
            s, d = pos.get(r["src"]), pos.get(r["dst"])
            if s is None or d is None:
                continue
            w = min(1.0, float(r["weight"]) * EDGE_KIND_WEIGHT.get(r["kind"], 0.6) / max(1.0, total * 0.02))
            adj.setdefault(r["src"], []).append((d, w))
        return adj

    def _fire(self, top_ids: list[str], edges: list[dict]):
        if not top_ids:
            return
        now = time.time()
        with self.lock:
            for nid in top_ids:
                self.conn.execute(
                    "UPDATE neurons SET last_fired=?, fired_count=fired_count+1, strength=MIN(3.0, strength+0.03) WHERE id=?",
                    (now, nid),
                )
            for e in edges:
                b = 0.02 + 0.01 * min(3, e["weight"])
                for s, d in ((e["src"], e["dst"]), (e["dst"], e["src"])):
                    self.conn.execute(
                        "UPDATE synapses SET weight=MIN(3.0, weight+?), cofire=cofire+1, last_fired=? WHERE src=? AND dst=? AND kind=?",
                        (b, now, s, d, e["kind"]),
                    )
            self.conn.commit()

    def _synthesize(self, query: str, nodes: list[dict]) -> str:
        ctx = "\n".join(f"- {n['content']}" for n in nodes[:10])
        try:
            res = chat_json(
                "你是记忆网络的朗读器。只根据给出的记忆，用中文简洁回答；没有相关信息就说不知道。只输出 JSON：{\"answer\":\"...\"}",
                f"问题：{query}\n记忆：\n{ctx}",
            )
            return res.get("answer", "") if isinstance(res, dict) else ""
        except Exception:
            return ""

    # ------------------------------ consolidation
    def consolidate(self, decay_days: float = 30.0, prune: float = 0.08) -> dict:
        now = time.time()
        with self.lock:
            for r in self.conn.execute("SELECT rowid,kind,weight,last_fired,created FROM synapses").fetchall():
                last = r["last_fired"] or r["created"]
                age = max(0.0, (now - last) / 86400.0)
                w = r["weight"] * math.exp(-age / decay_days)
                if w < prune:
                    self.conn.execute("DELETE FROM synapses WHERE rowid=?", (r["rowid"],))
                elif w != r["weight"]:
                    self.conn.execute("UPDATE synapses SET weight=? WHERE rowid=?", (w, r["rowid"]))
            for r in self.conn.execute("SELECT id,strength,last_fired,created FROM neurons").fetchall():
                last = r["last_fired"] or r["created"]
                age = max(0.0, (now - last) / 86400.0)
                s = max(0.05, r["strength"] * math.exp(-age / 120.0))
                if s != r["strength"]:
                    self.conn.execute("UPDATE neurons SET strength=? WHERE id=?", (s, r["id"]))
            self.conn.commit()
        clusters = self._cluster_and_name()
        self.conn.execute(
            "INSERT INTO episodes (ts,kind,payload) VALUES (?,?,?)",
            (now, "consolidate", json.dumps({"clusters": len(clusters)}, ensure_ascii=False)),
        )
        self.conn.commit()
        return {"synapses": self.conn.execute("SELECT COUNT(*) c FROM synapses").fetchone()["c"],
                "neurons": self.conn.execute("SELECT COUNT(*) c FROM neurons").fetchone()["c"],
                "clusters": clusters}

    def _cluster_and_name(self) -> list[dict]:
        ids, mat = self._matrix()
        if len(ids) < 3:
            return []
        k = max(2, min(10, int(round(math.sqrt(len(ids) / 2)))))
        centroids, assign = self._kmeans(mat, k)
        groups: dict[int, list[int]] = {}
        for i, a in enumerate(assign):
            groups.setdefault(int(a), []).append(i)
        result = []
        for gi, members in groups.items():
            cid = f"c{gi:02d}"
            rows = [self.conn.execute("SELECT id,content FROM neurons WHERE id=?", (ids[i],)).fetchone() for i in members]
            rows = [r for r in rows if r]
            sample = "\n".join(f"- {r['content']}" for r in rows[:8])
            try:
                named = chat_json(NAME_SYSTEM, sample)
            except Exception:
                named = {}
            name = (named.get("name") or f"群落{gi}").strip()
            summary = (named.get("summary") or "").strip()
            self.conn.execute(
                "INSERT INTO clusters (id,name,summary,created,updated) VALUES (?,?,?,?,?)"
                " ON CONFLICT(id) DO UPDATE SET name=excluded.name, summary=excluded.summary, updated=excluded.updated",
                (cid, name, summary, time.time(), time.time()),
            )
            for r in rows:
                self.conn.execute("UPDATE neurons SET cluster=? WHERE id=?", (cid, r["id"]))
            result.append({"id": cid, "name": name, "summary": summary, "size": len(rows)})
        self.conn.commit()
        return result

    @staticmethod
    def _kmeans(mat: np.ndarray, k: int, iters: int = 25) -> tuple[np.ndarray, np.ndarray]:
        rng = np.random.default_rng(42)
        cent = mat[rng.choice(len(mat), size=k, replace=False)].copy()
        assign = np.zeros(len(mat), dtype=np.int32)
        for _ in range(iters):
            sims = mat @ cent.T
            new = np.argmax(sims, axis=1)
            if np.array_equal(new, assign):
                break
            assign = new
            for j in range(k):
                sel = mat[assign == j]
                if len(sel):
                    c = sel.mean(axis=0)
                    cent[j] = c / (np.linalg.norm(c) or 1.0)
        return cent, assign

    # ------------------------------ views
    def graph(self, limit: int = 800) -> dict:
        nodes = []
        for r in self.conn.execute(
            "SELECT id,content,kind,cluster,strength,fired_count,created FROM neurons ORDER BY created DESC LIMIT ?",
            (limit,),
        ):
            nodes.append({"id": r["id"], "content": r["content"], "kind": r["kind"],
                          "cluster": r["cluster"], "strength": round(r["strength"], 3),
                          "fired": r["fired_count"], "created": r["created"]})
        chosen = {n["id"] for n in nodes}
        links = [{"src": r["src"], "dst": r["dst"], "kind": r["kind"], "weight": round(r["weight"], 3)}
                 for r in self.conn.execute("SELECT src,dst,kind,weight FROM synapses")
                 if r["src"] in chosen and r["dst"] in chosen]
        clusters = [dict(r) for r in self.conn.execute("SELECT * FROM clusters ORDER BY id")]
        return {"nodes": nodes, "links": links, "clusters": clusters}

    def stats(self) -> dict:
        c = self.conn.execute
        return {
            "neurons": c("SELECT COUNT(*) n FROM neurons").fetchone()["n"],
            "synapses": c("SELECT COUNT(*) n FROM synapses").fetchone()["n"],
            "clusters": c("SELECT COUNT(*) n FROM clusters").fetchone()["n"],
            "kinds": [dict(r) for r in c("SELECT kind, COUNT(*) n FROM neurons GROUP BY kind")],
            "edge_kinds": [dict(r) for r in c("SELECT kind, COUNT(*) n, ROUND(AVG(weight),3) w FROM synapses GROUP BY kind")],
            "db": str(self.path), "db_mb": round(self.path.stat().st_size / 1e6, 2) if self.path.exists() else 0,
        }

    def _reinforce(self, nid: str, amount: float):
        with self.lock:
            self.conn.execute("UPDATE neurons SET strength=MIN(3.0, strength+?), last_fired=? WHERE id=?",
                              (amount, time.time(), nid))
            self.conn.commit()

    @staticmethod
    def _chunks(text: str, size: int) -> list[str]:
        if len(text) <= size:
            return [text]
        out, cur = [], ""
        for para in text.split("\n"):
            if len(cur) + len(para) + 1 > size and cur:
                out.append(cur)
                cur = para
            else:
                cur += ("\n" if cur else "") + para
        if cur:
            out.append(cur)
        return out


# ---------------------------------------------------------------- CLI
def main():
    ap = argparse.ArgumentParser(description="neuron memory engine")
    ap.add_argument("--db", default=str(DEFAULT_DB))
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("learn")
    p.add_argument("text", nargs="?")
    p.add_argument("--file")
    p.add_argument("--source", default="manual")
    p.add_argument("--session")

    p = sub.add_parser("recall")
    p.add_argument("query")
    p.add_argument("-k", type=int, default=12)
    p.add_argument("--answer", action="store_true")

    p = sub.add_parser("seed")
    p.add_argument("--file", required=True)
    p.add_argument("--source", default="seed")
    p.add_argument("--session")

    sub.add_parser("consolidate")
    p = sub.add_parser("reembed")
    p.add_argument("--no-rebuild", action="store_true")
    sub.add_parser("stats")
    p = sub.add_parser("graph")
    p.add_argument("--out")

    a = ap.parse_args()
    brain = Brain(a.db)
    if a.cmd == "learn":
        text = a.text or (Path(a.file).read_text(encoding="utf-8") if a.file else "")
        res = brain.learn(text, source=a.source, session=a.session)
        print(json.dumps(res, ensure_ascii=False, indent=2))
    elif a.cmd == "recall":
        res = brain.recall(a.query, k=a.k, synthesize=a.answer)
        for n in res["neurons"]:
            print(f"[{n['score']:.2f}] ({n['kind']}) {n['content']}")
        if res.get("answer"):
            print("\n--- answer ---\n" + res["answer"])
    elif a.cmd == "seed":
        text = Path(a.file).read_text(encoding="utf-8")
        res = brain.seed_lines(text, source=a.source, session=a.session)
        print(json.dumps(res, ensure_ascii=False, indent=2))
    elif a.cmd == "reembed":
        print(json.dumps(brain.reembed(rebuild=not a.no_rebuild), ensure_ascii=False, indent=2))
    elif a.cmd == "consolidate":
        print(json.dumps(brain.consolidate(), ensure_ascii=False, indent=2))
    elif a.cmd == "stats":
        print(json.dumps(brain.stats(), ensure_ascii=False, indent=2))
    elif a.cmd == "graph":
        g = brain.graph()
        if a.out:
            Path(a.out).write_text(json.dumps(g, ensure_ascii=False), encoding="utf-8")
            print(f"written {a.out}: {len(g['nodes'])} nodes, {len(g['links'])} links")
        else:
            print(json.dumps(g, ensure_ascii=False)[:2000])


if __name__ == "__main__":
    main()
