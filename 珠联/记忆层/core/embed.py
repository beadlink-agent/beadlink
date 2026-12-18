"""Local embeddings via Ollama (nomic-embed-text), with a graceful no-embed fallback.

Vectors are L2-normalised float32 blobs so cosine == dot product.
If Ollama is unreachable, every function degrades to None and recall falls back
to lexical scoring only.
"""
import array
import http.client
import json
import os
import sys
import time
import urllib.error
import urllib.request

import config

# 2026-11-21: 默认从 nomic-embed-text 换成 bge-m3 —— 本机 ollama 只装了后者
# （nomic 一直下不动），默认值对不上模型时 embed 会静默失效、相似度全 0，
# 页面层和召回都降级。库里现有 embedding 是 1024 维，与 bge-m3 一致。
MODEL = os.environ.get("DBMT_EMBED_MODEL", "bge-m3")
BASE = os.environ.get("DBMT_OLLAMA", config.OLLAMA_BASE)
# 2026-11-20: 本机 ollama 一直缺 nomic-embed-text（274 MB 下不动），而抽取本来就走云端，
# 所以允许把向量也换成 OpenAI 兼容的云端接口。默认仍是 ollama，行为不变。
# 2026-11-21: 向量也换到阿里百炼 text-embedding-v4。本机 ollama 的 bge-m3 要常驻
# 吃内存，且与云端写入侧不在同一空间；config 里有百炼 key 就默认走云端。
PROVIDER = os.environ.get("DBMT_EMBED_PROVIDER", config.EMBED_PROVIDER)
CLOUD_BASE = os.environ.get("DBMT_EMBED_BASE", config.EMBED_CLOUD_BASE)
CLOUD_KEY = os.environ.get("DBMT_EMBED_KEY", config.EMBED_CLOUD_KEY)
CLOUD_MODEL = os.environ.get("DBMT_EMBED_CLOUD_MODEL", "text-embedding-v4")
CLOUD_MAX_CHARS = int(os.environ.get("DBMT_EMBED_MAX_CHARS", "6000"))
# 2026-11-20: 云端 /embeddings 不传 dimensions 时用的是服务端默认维（实测 768），
# 而早先 backfill 那批是 1024 维 → cosine() 比到不同维直接返回 0，
# 结果 537/584 条记忆的语义检索等于没生效。既然两个维都只是存储/点积成本，
# 就统一钉死 1024（库里的老数据按这个维对齐），并显式告诉服务端。
EMBED_DIM = int(os.environ.get(
    "DBMT_EMBED_DIM",
    "1024" if (PROVIDER == "dashscope" or "bge-m3" in MODEL) else "768"))
# nomic 需要 search_document/search_query 前缀；bge-m3 是自己训练过的整句模型，
# 加前缀反而把指令词混进向量里。按模型选。
_PREFIX = ({"doc": "", "query": ""} if "bge-m3" in MODEL
           else {"doc": "search_document: ", "query": "search_query: "})
_disabled_until = [0.0]     # cooldown, not a permanent switch
# 2026-12-13：熔断本身不是错的，错在「一次失败就熔断 60 秒」。改成连续失败才拉长：
# 第一次 10 秒（一次抖动只遮蔽十秒），连续失败指数翻倍，60 秒封顶（端点真挂了还是会停）。
_COOLDOWN_BASE = float(os.environ.get("DBMT_EMBED_COOLDOWN_BASE", "10"))
_COOLDOWN_MAX = float(os.environ.get("DBMT_EMBED_COOLDOWN_MAX", "60"))
_COOLDOWN = _COOLDOWN_BASE   # 兼容旧引用
_fail_streak = [0]           # 连续失败次数，成功一次清零
_last_error = [None]
# 降级日志写固定路径，不挂环境变量开关：12-10 栽过——只在设了变量时才写，真要用时日志空白，
# 还被误读成「没发生」。这里永远写。
EMBED_LOG = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                         "logs", "embed-degraded.log")
_dims = [0]
_query_cache = {}           # (kind, text) -> vec，压掉重复提问的云端往返
_CACHE_MAX = int(os.environ.get("DBMT_EMBED_CACHE", "512"))
_dim_warned = [False]


def enabled():
    """A timeout disables embeddings for a cooldown window, then retries.

    Setting a permanent flag meant one slow request at startup degraded the whole
    process to lexical-only for the rest of its life (P1-12).
    """
    return time.time() >= _disabled_until[0]


def _one_batch(texts, kind, timeout):
    body = {"model": MODEL, "input": [_PREFIX[kind] + t for t in texts]}
    req = urllib.request.Request(
        BASE.rstrip("/") + "/api/embed",
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))["embeddings"]


def _norm(vec):
    n = sum(x * x for x in vec) ** 0.5 or 1.0
    return [x / n for x in vec]


def _one_batch_cloud(texts, kind, timeout):
    """OpenAI 兼容的 /embeddings（百炼 text-embedding-v4 实测可用）。

    云端模型不需要 ollama 那套 search_document:/search_query: 前缀，直接送原文。
    返回顺序按 index 排，避免服务端乱序。
    """
    if not (CLOUD_BASE and CLOUD_KEY):
        raise RuntimeError("cloud embedding 缺 base/key（DBMT_EMBED_BASE / DBMT_EMBED_KEY）")
    body = {
        "model": CLOUD_MODEL,
        "input": [t[:CLOUD_MAX_CHARS] for t in texts],
        "encoding_format": "float",
        "dimensions": EMBED_DIM,
    }
    req = urllib.request.Request(
        CLOUD_BASE.rstrip("/") + "/embeddings",
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json",
                 "Authorization": "Bearer " + CLOUD_KEY},
    )
    # 2026-11-21: 百炼这条连接偶尔会在同一字节位置 IncompleteRead（读到 139857 /
    # 还差 34071），是响应没收全，不是我们的请求有问题。重试几次就好，别让一次
    # 抖动触发整个进程的 60 秒冷却。
    last = None
    for attempt in range(3):
        try:
            with urllib.request.urlopen(req, timeout=timeout) as r:
                data = json.loads(r.read().decode("utf-8"))
            break
        except urllib.error.HTTPError as e:
            # 429 / 5xx：限流或上游抖动，退避重试（有 Retry-After 就照它），别立刻熔断
            if e.code == 429 or 500 <= e.code < 600:
                last = e
                if attempt == 2:
                    raise
                ra = (e.headers.get("Retry-After") if e.headers else None) or ""
                time.sleep(float(ra) if ra.isdigit() else 1.5 * (attempt + 1))
                continue
            # 401 / 403：密钥或配置不对，重试救不回来，立刻抛；日志按「配置问题」记，要更响
            _log_fail("配置问题：密钥或鉴权（不重试）", e)
            raise
        except (http.client.IncompleteRead, ConnectionResetError, TimeoutError) as e:
            last = e
            if attempt == 2:
                raise
            time.sleep(1.5 * (attempt + 1))
    else:
        raise last or RuntimeError("cloud embedding 失败")
    items = sorted(data.get("data") or [], key=lambda d: d.get("index", 0))
    return [d["embedding"] for d in items]


# 2026-12-01: 百炼单次 input 最多 10 条，默认 16 会被服务端整批 400（实测：
# 16 条 → HTTP 400，10 条 → 正常）。批量补向量/导入因此长期全失败，只有单条
# 写入能成——旧向量与"新写入"根本不是同一批来源。默认降到 10，可用环境变量调。
_MAX_BATCH = int(os.environ.get("DBMT_EMBED_BATCH", "10"))


def embed(texts, kind="doc", batch=_MAX_BATCH, timeout=90):
    """Return list of normalised vectors (or list of None when disabled)."""
    if not enabled():
        return [None] * len(texts)
    out = []
    one = _one_batch_cloud if PROVIDER == "dashscope" else _one_batch
    try:
        for i in range(0, len(texts), batch):
            chunk = texts[i:i + batch]
            out.extend(_norm(v) for v in one(chunk, kind, timeout))
        if out:
            _dims[0] = len(out[0])
    except Exception as e:
        _fail_streak[0] += 1
        _last_error[0] = f"{type(e).__name__}: {e}"
        cool = min(_COOLDOWN_MAX, _COOLDOWN_BASE * (2 ** (_fail_streak[0] - 1)))
        _disabled_until[0] = time.time() + cool
        _log_fail("embed", e, cool)
        return [None] * len(texts)
    _fail_streak[0] = 0          # 成功一次就把连续失败清零，下一次失败重新从 10 秒起
    return out


def _log_fail(kind: str, e: Exception, cool: float = 0.0) -> None:
    """降级/失败落固定路径的日志：时间戳、失败类型、冷却、这是第几次连续失败。"""
    head = "%s\t%s\t%s" % (time.strftime("%Y-%m-%d %H:%M:%S"), kind,
                           f"{type(e).__name__}: {str(e)[:160]}")
    # 配置类问题（密钥/鉴权）一眼要看出是「配置错」，不该让人从 HTTPError: 401 自己猜；
    # 这类不重试也不该谈冷却，所以不写冷却字段。
    if kind.startswith("配置问题"):
        line = head + "\n"
    else:
        line = head + "\t冷却 %.0fs\t连续失败 %d\n" % (cool, _fail_streak[0])
    try:
        os.makedirs(os.path.dirname(EMBED_LOG), exist_ok=True)
        with open(EMBED_LOG, "a", encoding="utf-8") as fh:
            fh.write(line)
    except Exception:
        pass                      # 日志写不进去不能连累主流程
    print("[embed] " + line.strip(), file=sys.stderr)


def degraded_reason():
    """这轮为什么没向量：冷却中 -> 带上原因与剩余秒数；正常返回 None。

    为什么要有它：以前降级只有一行 stderr，服务没人读；现在调用方（召回接口）能把
    「这次是纯字面」和「为什么」一起带回去。
    """
    if enabled():
        return None
    left = max(0.0, _disabled_until[0] - time.time())
    return "冷却 %.0fs（连续失败 %d 次；上次：%s）" % (left, _fail_streak[0], _last_error[0] or "?")


def embed_one(text, kind="doc"):
    """单条向量，带进程内缓存（召回每轮都会拿同一句用户话去算，重复即免走云端）。"""
    key = (kind, text)
    hit = _query_cache.get(key)
    if hit is not None:
        return hit
    vec = embed([text], kind)[0]
    if vec is not None:
        if len(_query_cache) >= _CACHE_MAX:
            _query_cache.pop(next(iter(_query_cache)))
        _query_cache[key] = vec
    return vec


def pack(vec):
    return None if vec is None else array.array("f", vec).tobytes()


def unpack(blob):
    if not blob:
        return None
    a = array.array("f")
    a.frombytes(blob)
    return a.tolist()


def cosine(a, b):
    if not a or not b:
        return 0.0
    if len(a) != len(b):
        # 2026-11-20: 曾经因为查询 768 维、库里 1024 维，语义分全是 0 却没人发现。
        # 现在只吵一次，别把日志刷满。
        if not _dim_warned[0]:
            _dim_warned[0] = True
            print(f"[embed] 维度不一致 {len(a)} vs {len(b)}：语义分按 0 计（检查 EMBED_DIM={EMBED_DIM} 与库里 embedding 长度）",
                  file=sys.stderr)
        return 0.0
    return float(sum(x * y for x, y in zip(a, b)))


def dims():
    return _dims[0]
