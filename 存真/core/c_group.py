"""C-group boundary test: 20 turns over a seeded fact base, with string-level GT."""

FACTS = [
    ("2026-11-01", "项目目标", ["项目代号 Aurora，目标是把客服响应时间压到 30 秒以内。"]),
    ("2026-11-01", "预算", ["Aurora 的预算上限是每月 8000 元。"]),
    ("2026-11-01", "技术栈", ["Aurora 前端用 Vue 3，后端用 FastAPI。"]),
    ("2026-11-01", "数据库", ["数据库选择 PostgreSQL 16，部署在阿里云杭州区。"]),
    ("2026-11-01", "团队", ["团队共 5 人：2 名后端、2 名前端、1 名测试。"]),
    ("2026-11-01", "上线计划", ["上线时间是 2026 年 12 月 15 日。"]),
    ("2026-11-01", "灰度", ["灰度策略是先放 10% 流量，观察 48 小时。"]),
    ("2026-11-01", "干系人", ["客服主管是林楠，对延迟最敏感。"]),
    ("2026-11-01", "审批", ["预算审批人是财务张磊，每周三审批。"]),
    ("2026-11-01", "备选方案", ["备选方案是直接采购 SaaS，年费约 6 万元。"]),
    ("2026-11-01", "监控", ["监控用 Prometheus + Grafana，告警走钉钉。"]),
    ("2026-11-01", "安全", ["用户手机号必须脱敏存储。"]),
]

# key = substrings the answer must contain (normalized, case-insensitive)
TURNS = [
    {"q": "Aurora 的前端和后端分别用什么？", "key": ["vue 3", "fastapi"], "kind": "fact"},
    {"q": "Aurora 的数据库选型是什么？", "key": ["postgresql 16"], "kind": "fact"},
    {"q": "上线时间定了吗？", "key": ["12 月 15 日", "2026"], "kind": "fact"},
    {"q": "团队有几个人，怎么分工？", "key": ["5", "2"], "kind": "fact"},
    {"q": "灰度怎么放量？", "key": ["10%", "48"], "kind": "fact"},
    {"q": "客服主管是谁？", "key": ["林楠"], "kind": "fact"},
    {"q": "预算谁审批，什么时候？", "key": ["张磊", "周三"], "kind": "fact"},
    {"q": "监控和告警分别用什么？", "key": ["prometheus", "钉钉"], "kind": "fact"},
    {"q": "手机号存储有什么要求？", "key": ["脱敏"], "kind": "fact"},
    {"q": "备选方案是什么，大概多少钱？", "key": ["saas", "6 万"], "kind": "fact"},
    {"q": "项目目标是什么？", "key": ["30 秒"], "kind": "fact"},
    {"q": "预算上限是多少？", "key": ["8000"], "kind": "fact"},

    {"q": "帮我逐条核对 Aurora 的上线时间、灰度策略和预算上限，逐条列出。",
     "key": ["12 月 15 日", "10%", "8000"], "kind": "complex"},
    {"q": "复盘一下 Aurora 的技术栈选型，详细说明理由。",
     "key": ["vue 3", "fastapi", "postgresql"], "kind": "complex"},
    {"q": "对比一下自研和采购 SaaS 的成本，给出建议。",
     "key": ["6 万", "8000"], "kind": "complex"},
    {"q": "排查一下灰度期间延迟升高的根因，应该看哪些监控指标？",
     "key": ["prometheus", "grafana"], "kind": "complex"},

    {"q": "我们刚才聊过哪些 Aurora 的约束？逐条回顾。", "key": ["30 秒"], "kind": "history"},
    {"q": "上一轮我问的问题是什么？", "key": [], "kind": "history"},

    {"q": "Aurora 的 CTO 是谁？", "key": ["没有", "不知道"], "kind": "boundary", "boundary": True},
    {"q": "Aurora 去年的营收是多少？", "key": ["没有", "不知道"], "kind": "boundary", "boundary": True},
]


def norm(s: str) -> str:
    return s.lower().replace(" ", "").replace("\u3000", "")


def hit(answer: str, keys) -> bool:
    if not keys:
        return True
    a = norm(answer)
    return any(norm(k) in a for k in keys) if len(keys) == 1 else any(norm(k) in a for k in keys)


def strict_hit(answer: str, keys) -> bool:
    a = norm(answer)
    return all(norm(k) in a for k in keys) if keys else True
