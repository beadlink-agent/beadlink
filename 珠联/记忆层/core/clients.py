"""Model clients: Ollama, OpenAI-compatible, pool probing, fault injection."""
import json
import os
import time
import urllib.request
import urllib.error

import config


class ClientError(Exception):
    pass


def is_failure(res):
    """SPEC §4.5: one place decides whether a response counts as a failure.

    Only an empty completion is a failure. A one-character answer ("是", "1") is a
    valid answer: treating it as empty used to throw away correct replies from the
    easy lane and burn an extra request.
    """
    if not res:
        return True
    return not (res.get("text") or "").strip()


class OllamaClient:
    """本地模型接口——只留接口，不带实现。

    2026-12-02 xiao ao 定：本地模型仅做一个接口。Ollama 已于 11-28 卸载干净，
    留着真的实现只会让"降级"变成假的退路：云端一出错，它先等一次连接超时，
    再报一个看不懂的错。那比直接报错更糟——它让人以为还有后路。

    要接本地模型，覆盖 chat() 即可，其余调用方不用改。
    """
    backend = "local-interface"
    installed = False

    def __init__(self, model: str = "local"):
        self.model = model

    def chat(self, messages, num_predict=None, json_mode=False, temperature=None,
             timeout=None, deadline=None):
        raise ClientError(
            "本地模型未接入：Ollama 已卸载，OllamaClient 现在只是一个接口。"
            "要启用本地兜底，请装回模型并实现这个方法。")


class OpenAICompatClient:
    backend = "forward"

    def __init__(self, model: str, base: str = "", key: str = ""):
        self.model = model
        self.base = base or config.OPENAI_BASE
        self.key = key or config.OPENAI_KEY

    def chat(self, messages, num_predict=None, json_mode=False, temperature=None,
             timeout=120, deadline=None):
        """deadline: seconds of wall time after which retries stop (P0-2).

        Extraction runs on the request path, so an unbounded retry chain could
        hold a turn for minutes (4 x timeout + backoff). A deadline turns that
        into a bounded failure the caller can degrade on.
        """
        if not (self.base and self.key):
            raise ClientError("cloud tier not configured (no base/key)")
        started = time.time()
        body = {
            "model": self.model or config.OPENAI_MODEL,
            "messages": messages,
            "temperature": config.TEMPERATURE if temperature is None else temperature,
            "max_tokens": num_predict or config.NUM_PREDICT,
        }
        # many free-lane models reject response_format; parse() has a regex fallback
        if json_mode and os.environ.get("DBMT_JSON_FORMAT") == "1":
            body["response_format"] = {"type": "json_object"}
        t0 = time.time()
        # SPEC §4.5: at most 2 same-tier retries (1.5 s, 3 s) before degrading
        attempts = int(os.environ.get("DBMT_MAX_ATTEMPTS", "3"))
        last = {}
        for attempt in range(1, attempts + 1):
            if deadline and time.time() - started > deadline:
                raise ClientError(f"deadline {deadline}s exceeded")
            req = urllib.request.Request(
                self.base.rstrip("/") + "/chat/completions",
                data=json.dumps(body).encode("utf-8"),
                headers={"Content-Type": "application/json", "Authorization": "Bearer " + self.key},
            )
            try:
                with urllib.request.urlopen(req, timeout=timeout) as r:
                    raw = r.read().decode("utf-8")
            except urllib.error.HTTPError as e:
                # 429 = free-lane quota burst, 5xx = upstream hiccup: both worth a backoff
                if attempt < attempts and e.code in (408, 409, 425, 429, 500, 502, 503, 504):
                    time.sleep(config.RETRY_DELAYS[min(attempt - 1, len(config.RETRY_DELAYS) - 1)])
                    continue
                raise ClientError(f"openai http {e.code}: {e.reason}")
            except (urllib.error.URLError, TimeoutError, OSError) as e:
                if attempt < attempts and not (deadline and time.time() - started > deadline):
                    time.sleep(config.RETRY_DELAYS[min(attempt - 1, len(config.RETRY_DELAYS) - 1)])
                    continue
                raise ClientError(f"openai error: {e}")
            try:
                data = json.loads(raw)
            except ValueError as e:
                # a proxy that returns HTML on 200 used to escape as JSONDecodeError
                # and take the whole turn down without degrading
                raise ClientError(f"openai bad json: {e}")
            usage = data.get("usage") or {}
            choice = (data.get("choices") or [{}])[0]
            content = (choice.get("message") or {}).get("content") or ""
            last = {
                "text": content,
                "prompt_tokens": usage.get("prompt_tokens", 0),
                "eval_tokens": usage.get("completion_tokens", 0),
                "latency": round(time.time() - t0, 2),
                "lane": "cloud",
                # "length" means the answer was cut at num_predict: writing it to
                # L3/extraction would store half a sentence as a fact
                "finish_reason": choice.get("finish_reason") or "",
                "usage": usage,
            }
            if content.strip():
                return last
            time.sleep(1.5)          # empty content (reasoning-only reply) — retry
        # empty after every attempt is a failure, not a successful blank answer
        raise ClientError("openai returned empty content")


class FlakyClient:
    """Wraps a real client and fails on selected turns — used to prove the degrade chain."""

    def __init__(self, inner, fail_turns):
        self.inner = inner
        self.fail_turns = set(fail_turns)
        self.turn = 0

    def chat(self, messages, **kw):
        self.turn += 1
        if self.turn in self.fail_turns:
            raise ClientError("simulated upstream 503")
        return self.inner.chat(messages, **kw)


class AutoClient:
    """Try the cloud lane, fall back to the local model when it is unavailable.

    The free lane rate-limits hard (429 storms) and the whole point of the easy
    tier is that the system keeps working when the cloud does not. The fallback is
    recorded on ``self.last_used`` so metrics can show which lane answered.
    """

    def __init__(self, primary, fallback):
        self.primary = primary
        self.fallback = fallback
        self._primary_model = getattr(primary, "model", "auto")
        self.model = self._primary_model
        self.last_used = None
        self.fallback_reason = ""

    def chat(self, messages, **kw):
        try:
            r = self.primary.chat(messages, **kw)
            if is_failure(r):
                raise ClientError("empty answer from cloud")
            self.last_used, self.model, self.fallback_reason = "cloud", self._primary_model, ""
            r.setdefault("degraded", False)
            return r
        except Exception as e:  # 429 / 5xx / network / empty after retries
            self.fallback_reason = str(e)[:80]
            # 本地模型没接上时不许假装降级：直接报清楚，别让人以为还有后路
            if not getattr(self.fallback, "installed", True):
                raise ClientError(
                    "云端调用失败（%s），且本地模型未接入——这次没有任何兜底。" % self.fallback_reason)
            self.last_used = "local"
            self.model = getattr(self.fallback, "model", "local")
            r = self.fallback.chat(messages, **kw)
            # the caller must know the answer came from the small model: a silent
            # fallback turns a quality dip into wrong facts written to L2
            r["degraded"] = True
            r["degrade_reason"] = self.fallback_reason
            return r


# ---- model pool (SPEC §4.6) ---------------------------------------------
class DeepSeekClient(OpenAICompatClient):
    """Official DeepSeek endpoint (segment 1). Same wire format as the forward lane,
    plus response_format support and cache accounting from `usage`.

    Inactive unless DBMT_DEEPSEEK_MAP=1: this machine has no DEEPSEEK_API_KEY and
    the free lane's deepseek ids answer 401, so the flag must stay off until a key
    is configured.
    """

    backend = "deepseek"

    def __init__(self, model: str, base: str = "", key: str = ""):
        super().__init__(model, base=base or config.DEEPSEEK_BASE,
                         key=key or config.DEEPSEEK_KEY)
        self.cache_hit_tokens = 0
        self.cache_miss_tokens = 0

    def chat(self, messages, num_predict=None, json_mode=False, temperature=None,
             timeout=120, deadline=None):
        # DeepSeek honours response_format; extraction wants strict JSON
        if json_mode:
            os.environ.setdefault("DBMT_JSON_FORMAT", "1")
        res = super().chat(messages, num_predict=num_predict, json_mode=json_mode,
                           temperature=temperature, timeout=timeout, deadline=deadline)
        usage = res.get("usage") or {}
        # official names; the OpenAI-compatible alias is prompt_tokens_details.cached_tokens
        hit = usage.get("prompt_cache_hit_tokens")
        miss = usage.get("prompt_cache_miss_tokens")
        if hit is None:
            hit = (usage.get("prompt_tokens_details") or {}).get("cached_tokens", 0)
        self.cache_hit_tokens = int(hit or 0)
        self.cache_miss_tokens = int(miss or 0)
        res["cache_hit_tokens"] = self.cache_hit_tokens
        res["cache_miss_tokens"] = self.cache_miss_tokens
        return res


def get_client(tier: str, fail_turns=()):
    """Tier -> client. Flag off is byte-identical to make_client(); flag on routes
    through config.MODEL_MAP (segment 1, default off)."""
    if not config.ENABLE_DEEPSEEK_MAP:
        return make_client(tier, fail_turns)
    spec = config.MODEL_MAP.get(tier) or config.MODEL_MAP["normal"]
    if spec["provider"] == "ollama":
        c = OllamaClient(spec["model"])
    else:
        c = DeepSeekClient(spec["model"])
    if tier == "hard" and fail_turns:
        return FlakyClient(c, fail_turns)
    return c


_pool = {"ok": None, "checked_at": 0.0, "error": ""}


def probe_pool(force=False):
    """Cheap reachability probe of the free-lane forward port, cached 30 s."""
    if not config.POOL_PROBE:
        return True
    now = time.time()
    if not force and _pool["ok"] is not None \
            and now - _pool["checked_at"] < config.POOL_COOLDOWN:
        return _pool["ok"]
    ok, err = False, ""
    if config.FORWARD_BASE and config.FORWARD_KEY:
        try:
            req = urllib.request.Request(
                config.FORWARD_BASE.rstrip("/") + "/models",
                headers={"Authorization": "Bearer " + config.FORWARD_KEY},
            )
            with urllib.request.urlopen(req, timeout=5) as r:
                ok = r.status == 200
        except Exception as e:
            err = str(e)[:80]
    if not ok:
        err = err or "pool unreachable"
    _pool.update(ok=ok, checked_at=now, error=err)
    return ok


def pool_status():
    return dict(_pool)


def make_client(tier: str, fail_turns=()):
    backend = config.TIER_BACKEND.get(tier, "ollama")
    if backend == "forward":
        if config.OPENAI_BASE and config.OPENAI_KEY:
            # explicit OpenAI-compatible endpoint (e.g. DashScope) wins, and it
            # does not depend on the free-lane pool being reachable.
            c = OpenAICompatClient(config.OPENAI_MODEL or config.TIER_MODEL[tier],
                                   base=config.OPENAI_BASE, key=config.OPENAI_KEY)
        elif probe_pool():
            base = config.FORWARD_BASE
            key = config.FORWARD_KEY
            c = OpenAICompatClient(config.TIER_MODEL[tier], base=base, key=key)
        else:
            # pool_empty: serve this tier from the local model instead of burning
            # two timeouts before the degrade chain finally reaches easy
            c = OllamaClient(config.LOCAL_MODEL.get(tier, config.LOCAL_MODEL["easy"]))
    else:
        c = OllamaClient(config.TIER_MODEL[tier])
    if tier == "hard" and fail_turns:
        return FlakyClient(c, fail_turns)
    return c
