"""DBMT Router feasibility prototype — global config.

Faithful to the DBMT design doc:
  tier  = easy / normal / hard   (compute tier)
  mode  = compact / long-context (memory mode)
  hard token budgets per layer, single-direction degrade chain, session lock.
"""
import json
import os

ROOT = os.path.dirname(os.path.abspath(__file__))

# ---- model endpoints -------------------------------------------------------
OLLAMA_BASE = os.environ.get("DBMT_OLLAMA", "http://127.0.0.1:11434")

def _forward_key():
    """Read the local Our-Free-Model forward key (never hard-code it)."""
    p = os.path.expanduser(os.path.join("~", ".dsh", "our-free-model", "settings.json"))
    try:
        with open(p, encoding="utf-8", errors="replace") as f:
            return json.load(f).get("forwardKey") or ""
    except Exception:
        return ""


# local OpenAI-compatible forward port of the free lane (DSH plugin)
FORWARD_BASE = os.environ.get("DBMT_FORWARD_BASE", "http://127.0.0.1:18899/v1")
FORWARD_KEY = os.environ.get("DBMT_FORWARD_KEY") or _forward_key()

TIERS = ["easy", "normal", "hard"]
# which backend serves each tier: local ollama or the free-lane forward port
TIER_BACKEND = {
    "easy": os.environ.get("DBMT_BACKEND_EASY", "ollama"),
    "normal": os.environ.get("DBMT_BACKEND_NORMAL", "forward"),
    "hard": os.environ.get("DBMT_BACKEND_HARD", "forward"),
}
TIER_MODEL = {
    "easy": os.environ.get("DBMT_MODEL_EASY", "qwen2.5:1.5b"),
    "normal": os.environ.get("DBMT_MODEL_NORMAL", "kilo-auto/free"),
    "hard": os.environ.get("DBMT_MODEL_HARD", "nvidia/nemotron-3-ultra-550b-a55b:free"),
}
# optional explicit OpenAI-compatible endpoint (overrides the forward port)
OPENAI_BASE = os.environ.get("DBMT_OPENAI_BASE", "")
OPENAI_KEY = os.environ.get("DBMT_OPENAI_KEY", "")
OPENAI_MODEL = os.environ.get("DBMT_OPENAI_MODEL", "")

# ---- token budgets (DBMT-SPEC.md §5) --------------------------------------
BUDGET = {"L1": 200, "L2": 400, "L3": 2000}
# memory-injection budget (real tokens), per memory mode
MODE_BUDGET = {"compact": 600, "long-context": 2200, "auto": 600}
# SYSTEM + question + 【记忆】 wrapper + role template; accounted separately so it
# never eats into the memory budget (SPEC I2: total input <= MODE + FIXED).
FIXED_BUDGET = int(os.environ.get("DBMT_FIXED_BUDGET", "250"))
# L2 gets its own share per mode (long-context keeps room for the raw dialogue)
L2_BUDGET = {"compact": 340, "long-context": 500}
# history-of-change block is carved out of L2, not added on top
HIST_BUDGET = {"compact": 120, "long-context": 180}
# L3 floor; below this we crop history first, then L2, instead of injecting nothing
L3_MIN = 120
# 同一主语在 L2 里每多占一条要扣的分（MMR 式去冗余）：0.05 足够让「另一个
# 主语的规矩」挤进 340 token 的紧凑预算，又不会打乱单实体问题里的相关性排序。
SAME_ENTITY_PENALTY = float(os.environ.get("DBMT_SAME_ENTITY_PENALTY", "0.05"))
# 前 N 条同主语不扣分：太早扣会把「同一主题的步骤」打散（fix-dims 那类）。
SAME_ENTITY_FREE = int(os.environ.get("DBMT_SAME_ENTITY_FREE", "3"))
# 一个 subject 至少出现几条，才够格被当成「另一个实体」而在单实体问句里屏蔽。
ENTITY_MIN_FACTS = int(os.environ.get("DBMT_ENTITY_MIN_FACTS", "3"))
# B7 实体注册表（2026-12-06）：默认关，关掉时 _scope_to_entity 的行为与改动前一字不差。
# 开起来之后，「另一个实体」的判定改看注册表：登记过的才算另一个实体，子实体随父保留，
# 没登记的一律不丢。为什么要有开关：这是判定核心，先做可逆实验，验完才谈默认。
SCOPE_REGISTRY = os.environ.get("DBMT_SCOPE_REGISTRY", "1").strip().lower() not in (
    "", "0", "false", "off", "no")
ENTITY_REGISTRY_PATH = os.environ.get(
    "DBMT_ENTITY_REGISTRY",
    os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                 "entity_registry.json"))
# 主题步骤块（由一个主题的事实按时间拼装）：至少几条事实才值得凑一页、给多少
# token、相似度低于多少就不硬凑。
TOPIC_MIN_FACTS = int(os.environ.get("DBMT_TOPIC_MIN_FACTS", "5"))
TOPIC_BUDGET = int(os.environ.get("DBMT_TOPIC_BUDGET", "380"))
TOPIC_MIN_SIM = float(os.environ.get("DBMT_TOPIC_MIN_SIM", "0.35"))
TOPIC_MIN_LEX = float(os.environ.get("DBMT_TOPIC_MIN_LEX", "0.12"))
TOPIC_MAX_PAGES = int(os.environ.get("DBMT_TOPIC_MAX_PAGES", "2"))
# 主题步骤块：2026-11-21 重做后默认开。旧版按主语前缀聚类，流程题有改善但
# 单条事实被挤掉（25 题还是 21/25）。新版按「问句里点到的主题」聚类 + 跨主语
# 补前置条件（快照/备份/评审），25 题 25/25、p50 133ms。设 DBMT_TOPIC_ENABLED=0
# 可临时关掉。
TOPIC_ENABLED = os.environ.get("DBMT_TOPIC_ENABLED", "1") in ("1", "true", "yes")

# ---- 联想边（edges） -----------------------------------------------------
# 结构边：vec（语义近邻）/ subject（同主语）/ topic（同主题），建表见 store.py，
# 生成规则见 edges.py。召回时沿边扩两跳，一跳、二跳各带衰减；贡献有上限，
# 联想候选不许压过直接命中。DBMT_ASSOC=0 一键关掉（评测的 A 组就是它）。
ASSOC_ENABLED = os.environ.get("DBMT_ASSOC", "1") not in ("0", "false", "no", "")
ASSOC_SIM_MIN = float(os.environ.get("DBMT_ASSOC_SIM", "0.75"))    # 建 vec 边的余弦下限
ASSOC_TOP_K = int(os.environ.get("DBMT_ASSOC_TOP_K", "5"))         # 每条事实取几个近邻
ASSOC_HOP1 = float(os.environ.get("DBMT_ASSOC_HOP1", "0.6"))       # 一跳衰减
ASSOC_HOP2 = float(os.environ.get("DBMT_ASSOC_HOP2", "0.35"))      # 二跳衰减
ASSOC_GAIN = float(os.environ.get("DBMT_ASSOC_GAIN", "1.0"))      # 联想分折算成召回分的系数
                                                                  # （衰减已在跳数里，这里默认不再打折；
                                                                  #  上限由 ASSOC_CAP 与「不许超过最强直接命中」两道闸管）
ASSOC_CAP = float(os.environ.get("DBMT_ASSOC_CAP", "0.06"))        # 单条联想贡献上限
ASSOC_SEEDS = int(os.environ.get("DBMT_ASSOC_SEEDS", "8"))         # 从几条直接命中出发
ASSOC_MIN_SEED = float(os.environ.get("DBMT_ASSOC_MIN_SEED", "0.15"))  # 低于这个分不当种子
ASSOC_PER_NODE = int(os.environ.get("DBMT_ASSOC_PER_NODE", "8"))   # 每节点每跳最多走几条边
# 哪些边参与召回加分。topic 组在这套库里很粗（一个 topic 几百条、权重一律 0.7），
# 用它加分容易把无关条目顶上来，所以默认只用 vec + subject；需要时可全部打开。
ASSOC_KINDS = tuple(k.strip() for k in
                    os.environ.get("DBMT_ASSOC_KINDS", "vec,subject").split(",") if k.strip())

# 第二刀：加分策略。cut1 = 第一刀（两跳 + 上限 0.06，只吃 vec/subject 边）；
# topic = 主题组加分（允许 topic 边，且只对基础分前 N 名生效）；
# cascade = 答案级联（一跳，按桥自己的分数×边权给，桥越强给得越多）。
# 三条都受同一个护栏约束：基础分前 ASSOC_GUARD_TOP 名的条目不许被挤出去。
ASSOC_MODE = os.environ.get("DBMT_ASSOC_MODE", "cut1").strip().lower()
ASSOC_TOP_N = int(os.environ.get("DBMT_ASSOC_TOP_N", "40"))
ASSOC_GUARD_TOP = int(os.environ.get("DBMT_ASSOC_GUARD_TOP", "5"))
ASSOC_CASCADE_GAIN = float(os.environ.get("DBMT_ASSOC_CASCADE_GAIN", "1.0"))

# ---- output budget (SPEC §5.3) -------------------------------------------
MAX_OUTPUT = {
    "easy": int(os.environ.get("DBMT_MAX_OUT_EASY", "128")),
    "normal": int(os.environ.get("DBMT_MAX_OUT_NORMAL", "512")),
    "hard": int(os.environ.get("DBMT_MAX_OUT_HARD", "1024")),
}
# a JSON extraction must never be cut in half by MAX_OUTPUT
EXTRACT_PREDICT = int(os.environ.get("DBMT_EXTRACT_PREDICT", "900"))
L1_PREDICT = int(os.environ.get("DBMT_L1_PREDICT", "400"))

# ---- real-token calibration (SPEC §5.1) ----------------------------------
# k = real_tokens / est_tokens; starts conservative and is EMA-updated per model.
TOKEN_K_INIT = float(os.environ.get("DBMT_TOKEN_K", "1.20"))
# the reasoning models on the free lane tokenize CJK far worse than the 1.45
# chars/token guess (measured 2.1x on nemotron); the cap must not clip that
TOKEN_K_MIN, TOKEN_K_MAX = 1.0, 2.6
TOKEN_K_ALPHA = 0.3
TOKEN_K_PATH = os.path.join(ROOT, "data", "token_k.json")

# ---- routing ---------------------------------------------------------------
# A complex turn raises tier + switches memory mode for that turn only.
COMPLEX_KEYWORDS = [
    "核对", "复盘", "对比", "为什么", "推理", "推导", "排查", "根因", "规划",
    "分步", "清单", "历史", "上次", "之前", "逐条", "详细", "长链路", "设计",
]
# escalation ladder; long-context is never assigned to easy (forced constraint)
ESCALATE = {"easy": "normal", "normal": "hard", "hard": "hard"}
# single-direction degrade chain: high fails -> lower; never reverse
DEGRADE = {"hard": "normal", "normal": "easy", "easy": None}

# ---- session ---------------------------------------------------------------
# Lock the expensive tier only after N *consecutive* complex turns (SPEC §4.4).
# 0 disables locking entirely (per-turn escalation only).
LOCK_AFTER_STREAK = int(os.environ.get("DBMT_LOCK_AFTER", "2"))
MAX_TURNS = int(os.environ.get("DBMT_MAX_TURNS", "20"))
MAX_SESSION_INPUT = int(os.environ.get("DBMT_MAX_SESSION_INPUT", "120000"))
MAX_SESSION_OUTPUT = int(os.environ.get("DBMT_MAX_SESSION_OUTPUT", "20000"))
L1_REFRESH_EVERY = 5
# L1 is regenerated off the critical path: the hard lane intermittently answers an
# empty completion, and doing that inline cost ~40 s on every 5th turn
L1_ASYNC = os.environ.get("DBMT_L1_ASYNC", "1") not in ("0", "false", "no")
L1_DEADLINE = float(os.environ.get("DBMT_L1_DEADLINE", "45"))
# 默认库仍是 data/dbmt.db（文件名保留旧名，改它要同时改迁移脚本）；要让 chat.py / memory_cli.py 与 8890 服务共用同一个库，
# 设 DBMT_DB=C:\...\neurons\data\memory.db（HANDOFF §6-1）。
DB_PATH = os.environ.get("DBMT_DB") or os.path.join(ROOT, "data", "dbmt.db")
METRICS_PATH = os.path.join(ROOT, "data", "metrics.jsonl")

# ---- generation ------------------------------------------------------------
NUM_PREDICT = int(os.environ.get("DBMT_NUM_PREDICT", "220"))  # legacy default
# ollama thinking models (lfm3, qwen3, ...) spend the whole num_predict on the
# thinking channel and return an empty content string. For structured jobs that is
# pure waste, so ask for think=false by default; models that do not support the
# field make the client retry without it.
_THINK_ENV = os.environ.get("DBMT_OLLAMA_THINK", "0").strip().lower()
OLLAMA_THINK = False if _THINK_ENV in ("0", "false", "no") else (True if _THINK_ENV in ("1", "true", "yes") else None)
TEMPERATURE = float(os.environ.get("DBMT_TEMPERATURE", "0.2"))
TURN_DEADLINE = float(os.environ.get("DBMT_TURN_DEADLINE", "45"))
CHAT_DEADLINE = float(os.environ.get("DBMT_CHAT_DEADLINE", "30"))
EXTRACT_DEADLINE = float(os.environ.get("DBMT_EXTRACT_DEADLINE", "30"))
# a local 7B needs far longer than a cloud call to emit a JSON fact list
EXTRACT_DEADLINE_LOCAL = float(os.environ.get("DBMT_EXTRACT_DEADLINE_LOCAL", "90"))
# same-tier retries before walking down the degrade ladder (SPEC §4.5)
RETRY_DELAYS = (1.5, 3.0)

# ---- code-task degrade chain (segment 6, flag default off) ---------------
# A 1.5B cannot fix a stack trace: falling from the standard lane to the cheap
# lane burns a turn and produces a fake-looking answer. With the flag on a code
# task stops at "normal" (hard -> standard) and never drops to easy.
ENABLE_CODE_DEGRADE = os.environ.get("DBMT_CODE_DEGRADE", "0") not in ("0", "false", "no", "")
CODE_MARKERS = ("```", "Traceback (most recent call last)", "diff --git", "Error:",
                "Exception", "def ", "class ", ".py", "npm ERR", "SyntaxError")

# ---- new metrics (segment 5, flag default off) ----------------------------
# The v1 summary reports strict/loose/failed/p95. v2 adds cache hit rate, p95 in
# ms, first-pass rate, truncation rate and net token efficiency. Old keys stay so
# the evaluator judge and the C-group comparison keep working either way.
ENABLE_NEW_METRICS = os.environ.get("DBMT_NEW_METRICS", "0") not in ("0", "false", "no", "")

# ---- async extraction (segment 4, flag default off) -----------------------
# Fact extraction is the slowest hop in a turn (cloud: 8-25s, local 7B: 60s+).
# When on, extraction runs in a worker thread and stores facts a few turns late;
# that is acceptable because L2 only has to be right *before* the user asks about
# it, and L1 is refreshed on its own cadence.
ENABLE_ASYNC_EXTRACT = os.environ.get("DBMT_ASYNC_EXTRACT", "0") not in ("0", "false", "no", "")
EXTRACT_BATCH_TURNS = int(os.environ.get("DBMT_EXTRACT_BATCH_TURNS", "3"))
EXTRACT_MAX_TOKENS = int(os.environ.get("DBMT_EXTRACT_MAX_TOKENS", "1200"))

# ---- relaxed budget (segment 3, flag default off) -------------------------
# Only meaningful with a 128k-window provider. With the local 1.5B lane a 20k
# memory block would be truncated by the model anyway, so the flag stays off by
# default and the SPEC 600/2200 budget remains the production behaviour.
ENABLE_RELAX_BUDGET = os.environ.get("DBMT_RELAX_BUDGET", "0") not in ("0", "false", "no", "")
BUDGET_V2 = {
    "compact": {"L1": 400, "L2": 1000, "L3": 0, "total": 1600, "buffer": 120},
    "long-context": {"L1": 400, "L2": 1000, "L3": 12000, "total": 20000, "buffer": 400},
}
WORKING_SET_MAX = int(os.environ.get("DBMT_WORKING_SET_MAX", "16000"))
WM_MAX_TURNS = int(os.environ.get("DBMT_WM_MAX_TURNS", "5"))
WM_MAX_TOKENS = int(os.environ.get("DBMT_WM_MAX_TOKENS", "6000"))

# ---- context-cache prefix (segment 2, flag default off) -------------------
# DeepSeek caches on an exact prefix: everything after the first changed token is
# re-billed. Put the rarely-changing part first (system prompt + L1 + pinned
# facts) and the per-turn part last (history + L3 + question).
ENABLE_CACHE_PREFIX = os.environ.get("DBMT_CACHE_PREFIX", "0") not in ("0", "false", "no", "")
L1_REFRESH_INTERVAL = int(os.environ.get("DBMT_L1_INTERVAL", "10"))
CACHE_HIT_TARGET = float(os.environ.get("DBMT_CACHE_HIT_TARGET", "0.6"))
CACHE_PIN_FACTS = int(os.environ.get("DBMT_CACHE_PIN_FACTS", "8"))
CACHE_PIN_BUDGET = int(os.environ.get("DBMT_CACHE_PIN_BUDGET", "140"))

# ---- veracity (memory truthfulness, SPEC §5.9) ----------------------------
# The write door: a fact may only land if its numbers and latin entities appear
# in what the user actually said. Guesses get stored but labelled "用户只是猜测".
# The answer door: numbers in the reply that appear in neither the recalled
# memory nor the question are recorded as ungrounded (re-ask is opt-in).
ENABLE_VERACITY = os.environ.get("DBMT_VERACITY", "1") not in ("0", "false", "no", "")
VERACITY_REASK = os.environ.get("DBMT_VERACITY_REASK", "0") not in ("0", "false", "no", "")
MIN_GROUND_NUMBER = float(os.environ.get("DBMT_MIN_GROUND_NUMBER", "10"))

# ---- model pool (SPEC §4.6) ----------------------------------------------
POOL_COOLDOWN = float(os.environ.get("DBMT_POOL_COOLDOWN", "30"))
POOL_PROBE = os.environ.get("DBMT_POOL_PROBE", "1") == "1"
# local model used when the cloud lane for a tier is unreachable
LOCAL_MODEL = {
    "easy": os.environ.get("DBMT_LOCAL_EASY", "qwen2.5:1.5b"),
    "normal": os.environ.get("DBMT_LOCAL_NORMAL", "qwen2.5:7b-instruct-q4_K_M"),
    "hard": os.environ.get("DBMT_LOCAL_HARD", "qwen2.5:7b-instruct-q4_K_M"),
}

# ---- memory extraction -----------------------------------------------------
# Extraction is a structured-output job, not a reasoning job: reasoning-first models
# burn the whole budget before emitting JSON (kilo-auto needed 1400 tokens and
# returned an empty string at 320), so default to a plain instruct model.
EXTRACT_TIER = os.environ.get("DBMT_EXTRACT_TIER", "auto")   # easy = local, cloud = forward, auto = cloud then local
EXTRACT_MODEL = os.environ.get("DBMT_EXTRACT_MODEL", "nvidia/nemotron-3-ultra-550b-a55b:free")
# local middle tier used when the cloud extractor returns empty (SPEC D12)
EXTRACT_LOCAL_MID = os.environ.get("DBMT_EXTRACT_LOCAL_MID", "qwen2.5:7b-instruct-q4_K_M")
# ---- DeepSeek model map (segment 1, flag default off) ----------------------
# The plan maps easy/normal/hard onto DeepSeek. This machine has no official
# DeepSeek key and the free forward lane only exposes deepseek-v4.1-flash ids that
# answer 401, so the map is wired but inactive until DEEPSEEK_API_KEY is set.
ENABLE_DEEPSEEK_MAP = os.environ.get("DBMT_DEEPSEEK_MAP", "0") not in ("0", "false", "no", "")
DEEPSEEK_BASE = os.environ.get("DEEPSEEK_BASE", "https://api.deepseek.com")
def _deepseek_key():
    """Env wins; otherwise read the key file outside the repo (never commit it)."""
    k = os.environ.get("DEEPSEEK_API_KEY", "").strip()
    if k:
        return k
    path = os.path.join(os.path.expanduser("~"), ".dsh", "dbmt-deepseek.key")
    try:
        with open(path, "r", encoding="utf-8-sig") as f:
            return f.read().strip()
    except OSError:
        return ""


DEEPSEEK_KEY = _deepseek_key()
# Which lane writes memories. "deepseek" = the official endpoint (needs the key
# file above); "forward" = the local free-lane port, which is only up while its
# DSH plugin is installed. The forward port is gone here, and the local small
# model invents facts (seen live: made up "周三" out of nowhere), so a configured
# key means the official lane is the default.
EXTRACT_BACKEND = os.environ.get(
    "DBMT_EXTRACT_BACKEND", "deepseek" if DEEPSEEK_KEY else "forward")
# 2026-11-21：写入不再降级到本地小模型。官方通道失败时宁可不写，也不能让一个
# 会凭空补「周三」的 1GB 模型往记忆库里写事实 —— 记忆的验收标准是真实。
LOCAL_EXTRACT_FALLBACK = os.environ.get(
    "DBMT_LOCAL_EXTRACT_FALLBACK", "0") in ("1", "true", "yes")

# ---- 向量（2026-11-21 从本机 ollama 换到阿里百炼） ----
# 本机 ollama 的 bge-m3 要常驻吃内存、而且换了写入模型之后两边不在同一空间；
# 百炼 text-embedding-v4 与库里的 1024 维一致，key 同样放仓外文件。
DASHSCOPE_BASE = os.environ.get(
    "DBMT_DASHSCOPE_BASE",
    "https://dashscope.aliyuncs.com/compatible-mode/v1")


def _qwen_key():
    """Env wins; otherwise read the key file outside the repo (never commit it)."""
    k = (os.environ.get("DASHSCOPE_API_KEY", "").strip()
         or os.environ.get("QWEN_KEY", "").strip())
    if k:
        return k
    path = os.path.join(os.path.expanduser("~"), ".dsh", "dbmt-qwen.key")
    try:
        with open(path, "r", encoding="utf-8-sig") as f:
            return f.read().strip()
    except OSError:
        return ""


QWEN_KEY = _qwen_key()
# 有百炼 key 就走云端向量（本机 ollama 只当作没 key 时的退路）。
EMBED_PROVIDER = os.environ.get(
    "DBMT_EMBED_PROVIDER", "dashscope" if QWEN_KEY else "ollama")
EMBED_CLOUD_BASE = os.environ.get(
    "DBMT_EMBED_BASE", DASHSCOPE_BASE if QWEN_KEY else OPENAI_BASE)
EMBED_CLOUD_KEY = os.environ.get("DBMT_EMBED_KEY", QWEN_KEY or OPENAI_KEY)
MODEL_MAP = {
    "easy": {"provider": "ollama",
             "model": os.environ.get("DBMT_EASY_MODEL", LOCAL_MODEL["easy"])},
    "normal": {"provider": "deepseek",
               "model": os.environ.get("DBMT_NORMAL_MODEL", "deepseek-chat")},
    "hard": {"provider": "deepseek",
             "model": os.environ.get("DBMT_HARD_MODEL", "deepseek-reasoner")},
}
# structured extraction is a chat job: a reasoner burns the budget before emitting JSON
EXTRACT_MODEL_MAP = {"provider": "deepseek",
                     "model": os.environ.get("DBMT_EXTRACT_MODEL_MAP", "deepseek-chat")}

# L1 profile rewrite runs on the hard tier (quality ceiling)
L1_MODEL = os.environ.get("DBMT_L1_MODEL", TIER_MODEL["hard"])

