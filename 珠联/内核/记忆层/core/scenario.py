"""Scenario profiles: one memory taxonomy per kind of work.

The `general` profile is the original DBMT behaviour (projects, people, budgets,
dates). The `code` profile stores engineering knowledge: decisions *with their
reason*, pitfalls as symptom -> cause -> fix, conventions ("must / never"),
version and platform constraints.

Everything the pipeline used to hard-code — system prompt, extraction template,
allowed fact kinds, forgetting half-lives, retrieval weights, "this question is
about a change" markers — is looked up here, so a new scenario is a dict rather
than a fork of agent.py / memory.py.

Selecting a profile never deletes anything. Facts are tagged with the scenario
that produced them, and recall sees that scenario plus the unscoped rows
(user-level preferences), so Aurora's budget can never answer a question about a
repository.
"""

import prompts

DEFAULT = "general"

# --------------------------------------------------------------------------
# shared vocabulary
# --------------------------------------------------------------------------
GENERIC_SUBJECTS = {"用户", "我", "我们", "助手", "他", "她", "你", "自己", "",
                    "项目", "团队", "公司", "产品", "系统", "服务", "客户", "应用",
                    # 「xiao ao」是这个库里出现最多的 subject（55 条），说的都是
                    # 用户本人的事，和「用户」同一层，不是某个项目实体。不列进来的
                    # 话，只要问句点名了别的实体（「抖音账号…」），_scope_to_entity
                    # 就会把 subject=xiao ao 的事实整批剔掉（858 条只剩 384 条，
                    # 「抖音账号转交」那条就是这么丢的）。
                    "xiao ao"}

HIST_MARKERS = ("之前", "以前", "原来", "改过", "变更", "历史", "曾经", "旧值",
                "上一次", "最初")

RELATION_MARKERS = ("和", "与", "以及", "、", "分别", "各自", "对比", "相比", "依赖",
                    "哪个项目", "哪些项目", "两者", "双方", "同时")

# --------------------------------------------------------------------------
# general: the original profile (numbers here are the v1 behaviour)
# --------------------------------------------------------------------------
GENERAL = {
    "id": "general",
    "label": "通用助手 / 项目陪伴",
    # Point at prompts.py instead of copying the text: two copies drift, and the
    # copy is the one that silently keeps answering with the old rules.
    "system": prompts.SYSTEM,
    "extract": prompts.EXTRACT_TRIPLES,
    "batch_extract": prompts.BATCH_EXTRACT,
    "kinds": ("fact", "pref", "decision", "constraint", "event"),
    "kind_aliases": {},
    "half_life": {"constraint": 120.0, "pref": 180.0, "decision": 90.0,
                  "fact": 45.0, "event": 14.0},
    "weights": {"cos": 0.50, "lex": 0.24, "ret": 0.14, "imp": 0.08},
    "kind_prior": {"pref": 0.05, "decision": 0.05, "constraint": 0.05},
    # 「动手前要做什么」这类问的是规矩，答案通常是 constraint/pref，而它往往
    # 措辞很短、和问句的字面重合少，会被同实体的一堆事实挤到预算之外
    # （tools/mem_regress.py 第 17 题就是这么漏的）。
    "boost": [{"markers": ["要做什么", "需要做什么", "必须先", "动手前", "之前要",
                           "能不能", "可以吗", "允许", "规矩", "规定", "要求"],
               "kinds": ["constraint", "pref"],
               "delta": 0.08}],
    "hist_markers": HIST_MARKERS,
    "relation_markers": RELATION_MARKERS,
    "generic_subjects": GENERIC_SUBJECTS,
    "l1_subjects": GENERIC_SUBJECTS,
}

# --------------------------------------------------------------------------
# code: engineering knowledge
# --------------------------------------------------------------------------
SYSTEM_CODE = """你是一个资深工程师，根据【记忆】回答。
- 记忆里有的事实直接用；版本号、路径、命令以记忆为准，不要改写成别的版本。
- 记忆里没有的，只回答“记忆里没有”，不要猜 API、文件路径或参数。
- 问的是某个模块/服务，记忆里只有另一个的，只回答“记忆里没有 X 的信息”，不要顺带报出另一个的版本号或数字。
- 问「为什么」先给决定，再给理由；问「怎么改」给出具体的文件、函数或命令。
- 回答 150 字以内，先结论后依据；代码只贴必要的几行。"""

EXTRACT_CODE = """从【对话】里抽取值得长期记住的工程知识，拆成主谓宾。只输出 JSON，不要解释。

示例 1
【对话】用户：缓存层最后选了 Redis 7.2，因为要用 stream 做事件队列，Memcached 没有。
输出：{"facts":[{"subject":"Pulse 缓存层","predicate":"选型","object":"Redis 7.2","text":"Pulse 缓存层选型是 Redis 7.2","kind":"decision","importance":0.9,"reason":"需要 stream 做事件队列，Memcached 不支持"}]}

示例 2
【对话】用户：升到 pydantic 2 之后启动就报 TypeError: BaseSettings moved，得改用 pydantic-settings。
输出：{"facts":[{"subject":"Pulse 配置模块","predicate":"pydantic 2 升级坑","object":"TypeError: BaseSettings moved","text":"Pulse 配置模块升级 pydantic 2 后报 TypeError: BaseSettings moved，根因是 BaseSettings 拆到了 pydantic-settings","kind":"pitfall","importance":0.8,"reason":"解法是改用 pydantic-settings 的 BaseSettings"}]}

示例 3
【对话】用户：这个仓库统一用 pnpm，别用 npm，锁文件只认 pnpm-lock.yaml。
输出：{"facts":[{"subject":"仓库","predicate":"包管理器约定","object":"只用 pnpm","text":"仓库约定只用 pnpm，锁文件只认 pnpm-lock.yaml","kind":"convention","importance":0.9}]}

规则：
1. 只抽以后还会用到的：选型决定及理由、踩过的坑（现象→根因→解法）、必须/禁止的约定、
   版本与平台约束、关键路径与默认值。
2. subject 用具体模块/文件/服务名，predicate 用简短关系（选型/约定/升级坑/版本约束/路径），
   object 写具体值。
3. text 写成一句自包含的中文，decision 与 pitfall 必须把「为什么/根因」写进去。
4. kind 只能是 decision、pitfall、convention、constraint、fact、pref。
5. reason 写一句话理由或解法；没有就省略。
6. 版本号、命令、路径、报错原文不要改写，原样保留。
7. 一条对话最多 6 条；没有值得记住的就输出 {"facts":[]}。
8. 没写主体时用【上文】正在谈的模块补全 subject；【上文】只用来补全，不要复制成新事实。
【上文】（为空时忽略）
{context}
【对话】
{text}"""

BATCH_EXTRACT_CODE = """从下面几轮用户发言里抽取值得长期记住的工程知识。

输出 JSON 数组，每个元素对应一轮：
[{"turn": 1, "facts": [{"subject": "模块/文件/服务", "predicate": "选型|约定|升级坑|版本约束|路径", "object": "具体值", "kind": "decision|pitfall|convention|constraint|fact|pref", "importance": 0.9, "text": "一句自包含的话", "reason": "为什么 / 根因 / 解法"}]}]
没有事实的轮次输出 {"turn": N, "facts": []}。没有事实就输出 []。
decision 和 pitfall 必须带 reason；版本号、命令、路径、报错原文原样保留。
「上文」只用来补全 subject，不要从上文复制事实。

上文：
{context}

{text}"""

CODE = {
    "id": "code",
    "label": "编程 / 代码库",
    "system": SYSTEM_CODE,
    "extract": EXTRACT_CODE,
    "batch_extract": BATCH_EXTRACT_CODE,
    "kinds": ("decision", "pitfall", "convention", "constraint", "fact", "pref"),
    # extractors drift: map what a model writes onto the canonical kind
    "kind_aliases": {
        "tech-decision": "decision", "architecture": "decision", "选择": "decision",
        "坑": "pitfall", "bug": "pitfall", "issue": "pitfall", "lesson": "pitfall",
        "规范": "convention", "约定": "convention", "rule": "convention",
        "限制": "constraint", "requirement": "constraint",
        "偏好": "pref", "preference": "pref",
    },
    # a convention outlives a one-off fact; a pitfall is still useful a year later
    "half_life": {"constraint": 540.0, "convention": 540.0, "decision": 270.0,
                  "pitfall": 240.0, "pref": 365.0, "fact": 90.0},
    "weights": {"cos": 0.48, "lex": 0.26, "ret": 0.14, "imp": 0.08},
    "kind_prior": {"decision": 0.06, "pitfall": 0.05, "convention": 0.06,
                   "constraint": 0.05, "pref": 0.04},
    # a question about a reason should surface decisions, not the newest fact
    "boost": [
        {"markers": ("为什么", "原因", "理由", "选型", "凭什么", "为何"),
         "kinds": ("decision",), "delta": 0.08},
        {"markers": ("坑", "踩坑", "报错", "失败", "挂了", "Exception", "Traceback", "崩"),
         "kinds": ("pitfall",), "delta": 0.08},
        {"markers": ("约定", "规范", "必须", "不要", "禁止", "统一"),
         "kinds": ("convention",), "delta": 0.06},
        {"markers": ("版本", "兼容", "依赖"), "kinds": ("constraint",), "delta": 0.05},
    ],
    "hist_markers": HIST_MARKERS + ("换成", "改用", "换成什么", "原先"),
    "relation_markers": RELATION_MARKERS,
    "generic_subjects": GENERIC_SUBJECTS | {"仓库", "代码库", "工程", "这个项目"},
    "l1_subjects": GENERIC_SUBJECTS | {"仓库", "代码库", "工程", "这个项目"},
}

PROFILES = {"general": GENERAL, "code": CODE}


def names():
    return list(PROFILES)


def get(name=None):
    """Return a profile dict; unknown names fall back to general (never crash)."""
    prof = PROFILES.get((name or DEFAULT).strip().lower())
    if prof is None:
        prof = GENERAL
    # copy the mutable containers so a caller cannot poison the registry
    out = dict(prof)
    for key in ("kinds", "half_life", "weights", "kind_prior", "boost",
                "hist_markers", "relation_markers", "generic_subjects", "l1_subjects"):
        val = prof.get(key)
        out[key] = dict(val) if isinstance(val, dict) else tuple(val)
    out["kind_aliases"] = dict(prof.get("kind_aliases") or {})
    return out


def normalize_kind(prof, kind):
    """Map an extractor's kind onto the profile's vocabulary."""
    k = (kind or "").strip().lower()
    k = prof.get("kind_aliases", {}).get(k, k)
    if k not in prof["kinds"]:
        return "fact"
    return k
