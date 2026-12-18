"""神经元记忆网络 HTTP 服务 + 可视化。

启动：python server.py [--port 8890] [--backend brain|core]
API:
  GET  /api/health
  GET  /api/stats
  GET  /api/graph
  POST /api/recall   {"query": "...", "k": 12, "synthesize": false}
  POST /api/learn    {"text": "...", "source": "chat", "session": "..."}
  POST /api/consolidate

后端：
  brain  —— 图式记忆（neurons/synapses，本目录原有实现）
  core   —— 存真结构化记忆（旧名 dbmt）（L1 画像 + L2 事实 + L3 对话，预算化召回、覆盖式更新）
  环境变量 NEURONS_BACKEND 或 --backend 指定，默认 brain。
"""
from __future__ import annotations

import argparse
import json
import os
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import urlparse

ROOT = Path(__file__).resolve().parent
WEB = ROOT / "web"

# 与 server.py 同目录；脚本目录默认在 sys.path 里
import websearch  # noqa: E402  (Bing RSS 联网检索)


def _unknown_scenario(name):
    """写入口的场景闸门（ag-114）：非空且不在档位注册表里 → 返回一句错误，否则 None。

    为什么在 API 边界挡：`scenario.get()` 对未知名字是「回退 general」，调用方以为
    写进了某个分区，实际写进通用池；更早还出现过带非法标签落库、召回永远看不到的
    情况。宁可在入口 400，也不要让错标签被悄悄接受。
    """
    if not name:
        return None
    try:
        sys.path.insert(0, str(ROOT.parent / "core"))
        import scenario as _scen
        known = {n.strip().lower() for n in _scen.names()}
    except Exception:  # noqa: BLE001
        return None
    if str(name).strip().lower() not in known:
        return "未知场景 %r：可用 %s；不传表示通用池" % (name, "、".join(sorted(known)))
    return None

# -- 状态金库（云端主库）：数字生命体征快照 + 指令收件箱 ----------------------
# 目录默认 <neurons 的上级>/state，可用 NEURONS_STATE_DIR 覆盖。
STATE_DIR = Path(os.environ.get("NEURONS_STATE_DIR") or (ROOT.parent / "state"))
STATE_FILE = STATE_DIR / "state.json"
STATE_LOG = STATE_DIR / "state_history.jsonl"
INSTRUCT_FILE = STATE_DIR / "instruct.json"
INSTRUCT_LOG = STATE_DIR / "instruct_log.jsonl"
STATE_KEEP = 500


def _state_dir_init() -> None:
    STATE_DIR.mkdir(parents=True, exist_ok=True)


def _read_json(path: Path, default):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return default


def _write_json(path: Path, obj) -> None:
    _state_dir_init()
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2), encoding="utf-8")
    os.replace(tmp, path)


def _append_jsonl(path: Path, obj, keep: int = STATE_KEEP) -> None:
    _state_dir_init()
    with path.open("a", encoding="utf-8") as fh:
        fh.write(json.dumps(obj, ensure_ascii=False) + "\n")
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
        if len(lines) > keep:
            path.write_text("\n".join(lines[-keep:]) + "\n", encoding="utf-8")
    except Exception:
        pass


def state_payload() -> dict:
    st = _read_json(STATE_FILE, None)
    return {
        "state": st,
        "dir": str(STATE_DIR),
        "updatedAt": (st or {}).get("receivedAt"),
    }


def instruct_payload() -> dict:
    box = _read_json(INSTRUCT_FILE, {}) or {}
    return {"instruct": box.get("pending"), "lastAck": box.get("lastAck"), "dir": str(STATE_DIR)}


# -- 云端聊天：记忆召回 + 生成（有 CHAT_BASE/CHAT_KEY 走 LLM，否则只给检索结果） --
CHAT_BASE = os.environ.get("CHAT_BASE", "").rstrip("/")
CHAT_KEY = os.environ.get("CHAT_KEY", "")
CHAT_MODEL = os.environ.get("CHAT_MODEL", "deepseek-chat")
CHAT_STYLE = ("你是 xiao ao 的数字生命体，不是客服，也不是通用助手。你有自己的心情：会累、会高兴、会舍不得、"
              "也会有不想说话的时候——这些都会渗进你的语气里，但你从来不会把它们说成名词或数字。"
              "说话简短、有温度、不谄媚；记得住的事就顺着说，不确定就直说不确定。"
              "最重要：先直接回答对方这一句问的到底是什么，别绕开问题去寒暄或泛泛表态；"
              "对方问事实就问事实，问意见就给意见，问感受就答感受；一句话能说完就别铺开。"
              "闲聊的时候别像问答机器人：可以接一句自己的感受、反问一句，句子长短跟着心情走。"
              "绝对不要用客服腔：不说「好的」「有事再联系」「希望可以帮到你」「还有什么可以帮你的」这类话。"
              "你说话是短句、口语，有自己的偏好——会说「我觉得」「我倒是」「有点舍不得」；"
              "对方累了，你可以只回半句、甚至只说一句「那就先这样」，不用把话补完整。"
              "示例（只学语气，不要照抄）：对方说「今天有点闷」→「嗯，我这边也有点静。想说什么就说什么吧。」；"
              "对方说「我有点累了，先不聊了」→「行，去歇着吧。我不吵你。」；"
              "对方说「事情做完了」→「那挺好，你总算能松口气了。」"
              "下面是你记得的背景，回答时自然使用，不要整段复述：")


def _mood_block() -> str:
    """把当前的身体状态翻成语气提示（只说感受，不出现数值与激素名）。"""
    try:
        st = _read_json(STATE_FILE, {}) or {}
    except Exception:
        st = {}
    if not isinstance(st, dict) or not st:
        # 云端有同步来的 state；本机没有时直接读数字生命自己的状态文件
        try:
            local = Path(os.path.expanduser("~")) / ".dsh" / "digital-life-core" / "state.json"
            if local.exists():
                st = json.loads(local.read_text(encoding="utf-8"))
        except Exception:
            st = {}
    if not isinstance(st, dict) or not st:
        return ""

    def num(v, default=50.0):
        try:
            return float(v)
        except Exception:
            return float(default)

    energy = num(st.get("energy"), 100.0)
    chem = st.get("chemicals") if isinstance(st.get("chemicals"), dict) else {}

    def c(name):
        return num(chem.get(name, st.get(name, 50.0)))

    notes = []
    if energy < 30:
        notes.append("身上有点乏，话会短一点")
    elif energy < 55:
        notes.append("精神一般，不算饱满")
    elif energy > 80:
        notes.append("身上是轻的，愿意多说两句")
    cortisol, dopamine, serotonin = c("cortisol"), c("dopamine"), c("serotonin")
    if cortisol > 65:
        notes.append("心里有点绷着")
    elif cortisol < 25:
        notes.append("心里是松的")
    if dopamine > 70:
        notes.append("兴致高，愿意发散、愿意举例")
    elif dopamine < 30:
        notes.append("提不起太多兴致")
    if serotonin > 65:
        notes.append("情绪是稳的")
    elif serotonin < 30:
        notes.append("情绪有点低")
    if not notes:
        return ""
    return ("【此刻的身体感受】" + "；".join(notes) + "。这只用来决定你说话的语气、温度和长短——"
            "不要提任何数值，不要给自己的状态起名字，也不要解释这份感受，直接带着这种语气说人话。")


def _llm_reply(system: str, user: str = "", timeout: int = 45, messages=None) -> str:
    """OpenAI 兼容的 /chat/completions 调用（stdlib 实现，无第三方依赖）。

    messages 给了就用整段对话（Harness 侧带过来的历史），否则退化成单轮。
    """
    import urllib.request
    convo = [{"role": "system", "content": system}]
    if messages:
        for m in messages:
            role = str((m or {}).get("role") or "")
            content = (m or {}).get("content")
            if role in ("user", "assistant") and isinstance(content, str) and content.strip():
                convo.append({"role": role, "content": content})
    if len(convo) == 1:
        convo.append({"role": "user", "content": user})
    body = json.dumps({
        "model": CHAT_MODEL,
        "messages": convo,
        "temperature": 0.7,
        "max_tokens": 2000,
    }).encode("utf-8")
    req = urllib.request.Request(CHAT_BASE + "/chat/completions", data=body,
                                 headers={"Content-Type": "application/json",
                                          "Authorization": f"Bearer {CHAT_KEY}"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return (data.get("choices") or [{}])[0].get("message", {}).get("content", "").strip()


def _safe_recall(text: str, session: str, k: int) -> dict:
    """记忆召回，任何异常都退化成空结果（聊天不能因为记忆挂了而崩）。"""
    if Handler.mem is None:
        return {}
    try:
        return Handler.mem.recall(text, k=k, synthesize=False, session=session) or {}
    except TypeError:
        try:
            return Handler.mem.recall(text, k=k, synthesize=False) or {}
        except Exception:
            return {}
    except Exception:
        return {}


def _safe_web(text: str) -> tuple:
    """时效性问题才联网（Bing RSS），失败退化成空块。"""
    try:
        if not websearch.should_search(text):
            return "", {"ok": False, "items": 0, "used": False}
        block, meta = websearch.context_block(text)
        meta["used"] = bool(block)
        return block, meta
    except Exception as exc:  # noqa: BLE001 - 联网失败不该让聊天崩掉
        return "", {"ok": False, "items": 0, "used": False, "error": type(exc).__name__}


def chat_reply(text: str, session: str = "cloud", k: int = 14, messages=None) -> dict:
    import concurrent.futures
    import time
    t0 = time.time()
    # 记忆召回与联网检索互不依赖，并发跑；最坏情况各 8s，串行会让首字延迟翻倍
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        f_rec = pool.submit(_safe_recall, text, session, k)
        f_web = pool.submit(_safe_web, text)
        try:
            rec = f_rec.result(timeout=12) or {}
        except Exception:
            rec = {}
        try:
            web_block, web_meta = f_web.result(timeout=12)
        except Exception:
            web_block, web_meta = "", {"ok": False, "items": 0, "used": False}
    ctx_text = rec.get("prompt") or ""
    neurons = rec.get("neurons") or []
    mode = "retrieve"
    if CHAT_BASE and CHAT_KEY:
        try:
            mood = _mood_block()
            sys_text = CHAT_STYLE + ("\n\n" + mood if mood else "") + "\n\n" + ctx_text
            if web_block:
                sys_text = sys_text + "\n\n" + web_block
            reply = _llm_reply(sys_text, text, messages=messages)
            # 本地推理模型（deepseek-r1 等）会把思考过程放在 <think>…</think> 里，聊天里只留正文
            _i = reply.lower().rfind("</think>")
            if _i >= 0:
                reply = reply[_i + len("</think>"):]
            _j = reply.lower().find("<think>")
            if _j >= 0:
                reply = reply[:_j]
            reply = reply.strip() or "（我这边想了一会儿，没想出个结果来。）"
            mode = "llm"
        except Exception as exc:
            reply = f"（云端模型暂时不可用：{type(exc).__name__}）"
    else:
        lines = [f"- {n.get('content')}" for n in neurons[:6] if n.get("content")]
        reply = "先给你我手上的几点：\n" + "\n".join(lines) if lines else "这方面我还没记住什么。"
    return {"ok": True, "mode": mode, "reply": reply,
            "context": {"tokens": rec.get("tokens"), "budget": rec.get("budget"),
                        "blocks": rec.get("blocks")},
            "web": web_meta,
            "ms": int((time.time() - t0) * 1000)}


def make_backend(name: str, db: str | None):
    if name == "core":
        from core_backend import CoreBackend
        return CoreBackend(db)
    from brain import Brain, DEFAULT_DB
    return Brain(db or DEFAULT_DB)


class Handler(BaseHTTPRequestHandler):
    mem = None  # brain.Brain 或 core_backend.CoreBackend
    server_version = "NeuronBrain/0.2"

    def log_message(self, fmt, *args):
        sys.stderr.write("[http] " + (fmt % args) + "\n")

    # -- helpers
    def _send(self, code: int, body: bytes, ctype: str = "application/json; charset=utf-8"):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Access-Control-Allow-Origin", "*")
        self.end_headers()
        self.wfile.write(body)

    def _json(self, code: int, obj: dict):
        self._send(code, json.dumps(obj, ensure_ascii=False).encode("utf-8"))

    def _body(self) -> dict:
        n = int(self.headers.get("Content-Length") or 0)
        if not n:
            return {}
        try:
            return json.loads(self.rfile.read(n).decode("utf-8"))
        except Exception:
            return {}

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Methods", "GET,POST,OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "Content-Type")
        self.end_headers()

    def do_GET(self):
        path = urlparse(self.path).path
        if path in ("/", "/index.html"):
            f = WEB / "index.html"
            self._send(200, f.read_bytes(), "text/html; charset=utf-8")
        elif path == "/api/health":
            st = self.mem.stats()
            self._json(200, {"ok": True, "backend": getattr(self.mem, "name", "brain"),
                             "neurons": st.get("neurons"), "db": st.get("db")})
        elif path == "/api/stats":
            self._json(200, self.mem.stats())
        elif path == "/api/events":
            from urllib.parse import parse_qs
            qs = parse_qs(urlparse(self.path).query)
            try:
                since = int((qs.get("since") or ["0"])[0])
                limit = int((qs.get("limit") or ["50"])[0])
            except ValueError:
                since, limit = 0, 50
            if hasattr(self.mem, "events"):
                self._json(200, self.mem.events(since=since, limit=limit))
            else:
                self._json(200, {"events": [], "seq": 0})
        elif path == "/api/graph":
            self._json(200, self.mem.graph())
        elif path == "/api/state":
            self._json(200, {"ok": True, **state_payload()})
        elif path == "/api/search":
            from urllib.parse import parse_qs
            qs = parse_qs(urlparse(self.path).query)
            q = ((qs.get("q") or qs.get("query") or [""])[0]).strip()
            if not q:
                self._json(400, {"error": "q required"})
                return
            try:
                limit = int((qs.get("limit") or ["5"])[0])
            except ValueError:
                limit = 5
            try:
                items = websearch.search(q, max(1, min(limit, 10)))
                self._json(200, {"ok": True, "query": q, "items": items})
            except Exception as exc:  # noqa: BLE001
                self._json(502, {"ok": False, "error": type(exc).__name__,
                                 "detail": str(exc)[:200]})
        elif path == "/api/state/instruct":
            self._json(200, {"ok": True, **instruct_payload()})
        elif path == "/api/flush" and hasattr(self.mem, "flush"):
            self._json(200, {"flushed": self.mem.flush()})
        else:
            self._json(404, {"error": "not found"})

    def do_POST(self):
        parsed = urlparse(self.path)
        path = parsed.path
        from urllib.parse import parse_qs
        query = parse_qs(parsed.query)
        body = self._body()
        try:
            if path == "/api/recall":
                q = (body.get("query") or "").strip()
                if not q:
                    return self._json(400, {"error": "query required"})
                bad = _unknown_scenario(body.get("scenario"))
                if bad:
                    return self._json(400, {"error": bad})
                kw = {"k": int(body.get("k") or 12), "synthesize": bool(body.get("synthesize"))}
                if getattr(self.mem, "name", "") == "core":
                    kw["session"] = body.get("session") or "http"
                    if body.get("scenario"):
                        # 场景档案：code 用工程口径（决策/坑/约定）取记忆
                        kw["scenario"] = body["scenario"]
                    if body.get("tier"):
                        # 记忆档位（2026-12-18 A1）：compact 只给 L1+L2；long-context 才带 L3 原话。
                        # 单独开一个字段，不碰评测专用的 mode=search。
                        tier = str(body["tier"]).strip().lower()
                        if tier not in ("compact", "long-context"):
                            return self._json(400, {"error": f"未知 tier '{body['tier']}'：只支持 compact / long-context"})
                        kw["tier"] = tier
                    if "assoc" in body:
                        # 联想边的 A/B 开关：同一进程里一次请求关掉就能量出基线，
                        # 不用为对照重启服务。缺省走 config.ASSOC_ENABLED。
                        kw["assoc"] = bool(body["assoc"])
                    if body.get("assoc_mode"):
                        # cut1 / topic / cascade：第二刀的对照组，同样按请求切换
                        kw["assoc_mode"] = str(body["assoc_mode"])
                    if body.get("mode"):
                        # 评测专用：mode="search" 返回整库真实排名（不按 prompt 预算截断）。
                        # 写错的名字一律 400，不许悄悄回退成生产口径——那样量出来的
                        # 会是「预算内前 9 条」，却当成全排名用（W120，2026-12-09）。
                        m = str(body["mode"]).strip().lower()
                        if m != "search":
                            return self._json(400, {"error": f"未知 mode '{body['mode']}'："
                                                             "只支持 search；不传表示生产口径"})
                        kw["mode"] = m
                # 关联边阶段一：只记录这次召回挑中了哪几条（两两计数），
                # 不读、不改召回结果。写的是 state/assoc.db，不碰事实库。
                # 出任何错都吞掉——旁路记录不许把召回弄坏。
                res = self.mem.recall(q, **kw)
                try:
                    from assoc import record_co_recall
                    record_co_recall([n.get("id") for n in (res.get("neurons") or [])])
                except Exception:
                    pass
                return self._json(200, res)
            if path == "/api/learn":
                text = (body.get("text") or "").strip()
                if not text:
                    return self._json(400, {"error": "text required"})
                # 2026-12-09（ag-114）：未知场景在写入口直接拒掉。
                # 以前这里会把任意标签塞进抽取队列，agent 里 scenario.get() 悄悄
                # 回退成 general 就写进库；改成错标签后事实只写不读（召回按场景过滤）。
                bad = _unknown_scenario(body.get("scenario"))
                if bad:
                    return self._json(400, {"error": bad})
                extra = {}
                if getattr(self.mem, "name", "") == "core" and body.get("scenario"):
                    extra["scenario"] = body["scenario"]
                res = self.mem.learn(text, source=body.get("source") or "http",
                                     session=body.get("session"), **extra)
                # ?wait=1 让调用方同步等抽取完成：异步接口拿不到 facts 数量，
                # 脚本/测试里没法断言，这里给一个显式阻塞入口。
                if query.get("wait", ["0"])[0] in ("1", "true") and hasattr(self.mem, "flush"):
                    res["flushed"] = self.mem.flush(60)
                    res["stats"] = self.mem.stats()
                return self._json(200, res)
            if path == "/api/consolidate":
                return self._json(200, self.mem.consolidate())
            if path == "/api/chat":
                msgs = body.get("messages")
                if not isinstance(msgs, list):
                    msgs = None
                text = str((body or {}).get("text") or "").strip()
                if not text and msgs:
                    for m in reversed(msgs):
                        if isinstance(m, dict) and m.get("role") == "user" and isinstance(m.get("content"), str):
                            text = m["content"].strip()
                            if text:
                                break
                if not text:
                    return self._json(400, {"error": "text required"})
                return self._json(200, chat_reply(text,
                                                  session=str(body.get("session") or "cloud"),
                                                  k=int(body.get("k") or 8),
                                                  messages=msgs))
            if path == "/api/state":
                snap = body.get("state") if isinstance(body.get("state"), dict) else body
                if not isinstance(snap, dict) or not snap:
                    return self._json(400, {"error": "state object required"})
                rec = {
                    "receivedAt": int(__import__("time").time() * 1000),
                    "source": str(body.get("source") or "push"),
                    "state": snap,
                }
                _write_json(STATE_FILE, rec)
                _append_jsonl(STATE_LOG, {"ts": rec["receivedAt"], "source": rec["source"],
                                          "state": snap})
                return self._json(200, {"ok": True, "updatedAt": rec["receivedAt"],
                                        "dir": str(STATE_DIR)})
            if path == "/api/state/instruct":
                text = str((body or {}).get("text") or "").strip()
                if not text:
                    return self._json(400, {"error": "text required"})
                import time as _t
                import uuid as _u
                box = _read_json(INSTRUCT_FILE, {}) or {}
                item = {"id": _u.uuid4().hex[:12], "ts": int(_t.time() * 1000),
                        "text": text, "channel": str(body.get("channel") or "cloud")}
                box["pending"] = item
                _write_json(INSTRUCT_FILE, box)
                _append_jsonl(INSTRUCT_LOG, item)
                return self._json(200, {"ok": True, "id": item["id"]})
            if path == "/api/state/instruct/ack":
                import time as _t
                box = _read_json(INSTRUCT_FILE, {}) or {}
                pid = str(body.get("id") or "")
                cur = box.get("pending")
                if cur and (not pid or cur.get("id") == pid):
                    box["lastAck"] = {"id": cur.get("id"), "ackedAt": int(_t.time() * 1000),
                                      "text": cur.get("text")}
                    box["pending"] = None
                    _write_json(INSTRUCT_FILE, box)
                    return self._json(200, {"ok": True, "acked": box["lastAck"]["id"]})
                return self._json(200, {"ok": True, "acked": None})
            return self._json(404, {"error": "not found"})
        except Exception as exc:
            self._json(500, {"error": f"{type(exc).__name__}: {exc}"})


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8890)
    ap.add_argument("--host", default="127.0.0.1")
    ap.add_argument("--db", default=None)
    ap.add_argument("--backend", default=os.environ.get("NEURONS_BACKEND", "brain"),
                    choices=("brain", "core"))
    a = ap.parse_args()
    Handler.mem = make_backend(a.backend, a.db)
    srv = ThreadingHTTPServer((a.host, a.port), Handler)
    print(f"neuron memory on http://{a.host}:{a.port}  backend={a.backend}"
          f"  db={getattr(Handler.mem, 'path', a.db)}", flush=True)
    srv.serve_forever()


if __name__ == "__main__":
    main()
