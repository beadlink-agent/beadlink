"""All prompt templates.

Rendering rule: templates keep plain JSON braces and use {placeholders}; they are
filled with `render()` (str.replace), never str.format — the JSON examples inside
would otherwise collide with format's field syntax (that bug silently broke every
extraction call: KeyError '"facts"' swallowed by the best-effort handler).
"""

SYSTEM = """你是一个中文助手，根据【记忆】回答。
- 记忆里有的事实直接用；措辞不同也算（「改为」就是现在的值）。
- 记忆里没有的，只回答“记忆里没有”，不要编造，也不要拿别的数字或人名顶替。
- 问的是某个项目/人，记忆里只有另一个项目/人时，只回答“记忆里没有 X 的信息”，不要顺带报出另一个的数字、人数或人名。
- 问题问的属性（如 CTO、年会、营收）在记忆里找不到对应条目时，不要用别的属性的事实来回答。
- 回答 120 字以内，先给结论再给依据；问「分别」就逐项回答。
- 记忆里若有称呼偏好（例如「叫我 xiao ao」），就用那个称呼。"""

JUDGE = """你是严格的判卷员。根据【参考要点】判断【回答】是否正确。
判定标准：
- 回答包含参考要点中的核心事实，且没有与之冲突的错误 → 判对。
- 核心事实错误、张冠李戴、编造 → 判错。
- 遗漏次要细节不算错。
只输出 JSON：{"score": 1, "reason": "一句话理由"} 或 {"score": 0, "reason": "一句话理由"}。
【参考要点】{expected}
【问题】{question}
【回答】{answer}"""

EXTRACT = """从下面这轮对话中抽取值得长期记住的结构化事实与用户偏好。
要求：每条一行，自包含、可独立理解；最多 5 条；没有就给空数组。
只输出 JSON：{"facts": ["..."], "prefs": ["..."]}
【对话】
{text}"""

EXTRACT_TRIPLES = """从【对话】中抽取值得长期记住的事实，拆成主谓宾。只输出 JSON，不要解释。

示例 1
【对话】用户：Aurora 的预算定了，每月 8000 元。
输出：{"facts":[{"subject":"Aurora 项目","predicate":"预算","object":"每月 8000 元","text":"Aurora 项目每月预算是 8000 元","kind":"decision","importance":0.9}]}

示例 2
【对话】用户：以后回答先给结论再给依据。另外我们每周三开周会。
输出：{"facts":[{"subject":"用户","predicate":"回答偏好","object":"先给结论再给依据","text":"用户要求回答先给结论再给依据","kind":"pref","importance":0.9},{"subject":"团队","predicate":"周会时间","object":"每周三","text":"团队周会固定在每周三","kind":"fact","importance":0.6}]}

示例 3
【对话】用户：团队就 4 个人，负责人是林楠。
输出：{"facts":[{"subject":"团队","predicate":"人数","object":"4 人","text":"团队共有 4 人","kind":"fact","importance":0.6},{"subject":"Orion 项目","predicate":"负责人","object":"林楠","text":"Orion 项目的负责人是林楠","kind":"fact","importance":0.6}]}

规则：
1. 只抽稳定的、以后还会用到的事实：预算、选型、人员、时间点、约束、决定、偏好。
2. subject 是主体（项目/系统/人/用户），predicate 是简短关系（预算/数据库/负责人/偏好），object 是具体值。
3. 数字类信息（人数、金额、比例、期限）必须单独抽成一条，不要和别的事实合并。
4. text 写成一句自包含的中文，例如「Aurora 项目的数据库选型是 PostgreSQL 16」。
5. kind 只能是 fact、pref、decision、constraint 之一；importance 取 0.9（明确决定/约束）、0.6（项目事实）、0.3（随口一提）。
6. 一条对话最多 6 条；没有值得记住的就输出 {"facts":[]}。
7. 如果【对话】这句没写主体（比如「预算改成 15000 了」），用【上文】里正在谈的主体补全 subject。
【上文】（仅用于补全 subject，不要把上文内容当新事实抽取；为空时忽略）
{context}
【对话】
{text}"""

# 2026-11-21：六条写入自查（蒸馏自 Hy-Memory-30B-A3B 的 failure surface，
# arXiv:2610.22196 §5.4）。这六种是记忆真正会坏掉的方式，逐条对一遍再输出。
EXTRACT_SELFCHECK = """
输出前逐条自查下面七种「记坏」，发现就改：
1. 漏记：对话里出现的决定、约束、路径、版本号、时间点、人名，一个都不要漏。
2. 丢细节：路径、文件名、端口、版本、日期、金额要原样抄进去，不要概括成「已处理」「按流程走」。
3. 反义：否定和强制词必须原样保留——「必须」不能写成「可以」，「不要」不能丢。
4. 新旧混淆：值变了就写清它替换掉什么，例如「预算从 8000 改成 15000」，只写新值等于丢了旧状态。
5. 丢次要事实：一句话里有两个事实就抽两条，不要只抽主语把条件和原因丢掉。
6. 记太多：寒暄、助手自我描述、正在做的临时步骤不要抽。要多条时先问「以后会拿它回答什么问题」，答不上来的删掉。
7. 不许编：对话里没出现的时间、星期、人名、数字，一个都不许补进去；但第 4 条要求保留的旧值本来就写在对话原文里，那是照抄不是编。"""

L1_SUMMARY = """把【旧摘要】和【新对话】合并成一段用户长期画像摘要，不超过 120 字，只保留稳定信息（身份、目标、偏好、长期项目），不要流水账。
只输出摘要文本。
【旧摘要】{old}
【新对话】{text}"""

L1_PROFILE = """你在维护一份「用户长期画像」，它每轮都会被塞进上下文，所以必须极简。
根据【事实清单】和【旧画像】重写画像，要求：
1. 不超过 180 字，用 3~6 条短句，每条以「- 」开头。
2. 只写长期稳定信息：身份/目标/硬约束/关键项目与决定/稳定偏好。
3. 有冲突时以时间更新的一条为准；拿不准的不写。
4. 不要写「用户问过…」这类流水账，不要写助手说过的话。
只输出画像文本。
【旧画像】
{old}
【事实清单】
{facts}"""


def render(tpl: str, **kw) -> str:
    out = tpl
    for k, v in kw.items():
        out = out.replace("{" + k + "}", str(v))
    return out

# ---- batch extraction (segment 4) -----------------------------------------
# Same fact schema as EXTRACT_TRIPLES, but several turns at once. The turn id is
# echoed back so the caller can attribute facts to the right conversation turn.
BATCH_EXTRACT = """从下面几轮用户发言里抽取值得长期记住的事实。

输出 JSON 数组，每个元素对应一轮：
[{"turn": 1, "facts": [{"subject": "完整主语", "predicate": "关系", "object": "值", "kind": "fact|pref|constraint|event", "importance": 0.9, "text": "一句完整的话"}]}]
没有事实的轮次输出 {"turn": N, "facts": []}。没有事实就输出 []。
subject 用全名（项目名、人名），不要用「用户」「我」；数字单独写在 object。
「上文」只用来补全 subject，不要从上文复制事实。

上文：
{context}

{text}"""

# 把六条自查贴到【对话】之前：只替换占位符，调用方的 render 参数不用改。
EXTRACT_TRIPLES = EXTRACT_TRIPLES.replace("\n【对话】\n{text}", "\n" + EXTRACT_SELFCHECK + "\n【对话】\n{text}", 1)
BATCH_EXTRACT = BATCH_EXTRACT.replace("{context}\n\n{text}", "{context}\n" + EXTRACT_SELFCHECK + "\n{text}", 1)
