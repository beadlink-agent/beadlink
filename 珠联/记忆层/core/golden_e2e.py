"""End-to-end golden set for DBMT-SPEC.md §7.2: 60 items.

  20 fact        single-turn recall from the seeded base
  15 change      new value after a supersede (11) + old value / history (4)
  10 cross       new session, same store
  15 boundary    information that is not in memory

Keys are matched by evaluator.score; `a|b` lists alternatives for one fact.
"""

TS = "2026-11-01T10:00:00"

# (text, subject, predicate, object, kind)
SEED = [
    ("Aurora 的预算上限是每月 8000 元。", "Aurora 项目", "预算", "8000 元/月", "constraint"),
    ("Aurora 的数据库是 PostgreSQL 16，部署在阿里云杭州区。", "Aurora 项目", "数据库", "PostgreSQL 16 杭州", "decision"),
    ("Aurora 计划 2026 年 12 月 15 日上线。", "Aurora 项目", "上线时间", "2026-12-15", "fact"),
    ("Aurora 团队共 5 人：2 名后端、2 名前端、1 名测试。", "Aurora 项目", "团队", "5 人", "fact"),
    ("Aurora 的灰度策略是先放 10% 流量，观察 48 小时。", "Aurora 项目", "灰度", "10% 48 小时", "decision"),
    ("Aurora 的客服主管是林楠。", "Aurora 项目", "客服主管", "林楠", "fact"),
    ("Aurora 的预算审批人是财务张磊，每周三审批。", "Aurora 项目", "审批", "张磊 周三", "fact"),
    ("Aurora 的备选方案是采购 SaaS，年费约 6 万元。", "Aurora 项目", "备选方案", "SaaS 6 万/年", "decision"),
    ("Aurora 的监控用 Prometheus + Grafana，告警走钉钉。", "Aurora 项目", "监控", "Prometheus Grafana 钉钉", "decision"),
    ("用户手机号必须脱敏存储。", "Aurora 项目", "安全", "手机号脱敏", "constraint"),
    ("Aurora 前端用 Vue 3，后端用 FastAPI。", "Aurora 项目", "技术栈", "Vue 3 FastAPI", "decision"),
    ("Aurora 的目标是把客服响应时间压到 30 秒以内。", "Aurora 项目", "目标", "30 秒", "decision"),

    ("Orion 的预算上限是每月 12000 元。", "Orion 项目", "预算", "12000 元/月", "constraint"),
    ("Orion 的项目负责人是陈默。", "Orion 项目", "负责人", "陈默", "fact"),
    ("Orion 每周五发版。", "Orion 项目", "发版日", "每周五", "fact"),
    ("Orion 的数据库是 MySQL 8。", "Orion 项目", "数据库", "MySQL 8", "decision"),
    ("Orion 计划 2027 年 3 月 1 日上线。", "Orion 项目", "上线时间", "2027-03-01", "fact"),
    ("Orion 要求通过等保三级。", "Orion 项目", "合规", "等保三级", "constraint"),
    ("Orion 的告警通知走企业微信。", "Orion 项目", "通知渠道", "企业微信", "fact"),
    ("Orion 团队 8 人。", "Orion 项目", "团队", "8 人", "fact"),
    ("Orion 的代码托管在自建 GitLab。", "Orion 项目", "代码托管", "自建 GitLab", "fact"),
    ("Orion 用 k6 压测，目标 5000 QPS。", "Orion 项目", "压测", "k6 5000 QPS", "fact"),
    ("Orion 的云供应商是阿里云。", "Orion 项目", "供应商", "阿里云", "fact"),
    ("Orion 的关键风险是 Redis 单点。", "Orion 项目", "风险", "Redis 单点", "fact"),
]

# changes applied after the fact block: (text, subject, predicate, object, kind, importance)
CHANGES = [
    ("Orion 的预算上限改为每月 15000 元。", "Orion 项目", "预算", "15000 元/月", "constraint", 0.9),
    ("Orion 的发版日改为每周二。", "Orion 项目", "发版日", "每周二", "fact", 0.6),
    ("Aurora 的数据库升级为 PostgreSQL 17。", "Aurora 项目", "数据库", "PostgreSQL 17", "decision", 0.8),
    ("Aurora 的客服主管改为周敏。", "Aurora 项目", "客服主管", "周敏", "fact", 0.6),
    ("Orion 的项目负责人改为李珂。", "Orion 项目", "负责人", "李珂", "fact", 0.6),
    ("Aurora 的上线时间推迟到 2026 年 12 月 20 日。", "Aurora 项目", "上线时间", "2026-12-20", "fact", 0.7),
    ("Orion 的告警通知改为飞书。", "Orion 项目", "通知渠道", "飞书", "fact", 0.5),
    ("Aurora 团队扩到 6 人。", "Aurora 项目", "团队", "6 人", "fact", 0.5),
    ("Orion 的数据库换成 PostgreSQL 16。", "Orion 项目", "数据库", "PostgreSQL 16", "decision", 0.8),
    ("Aurora 的告警改为走企业微信。", "Aurora 项目", "监控", "Prometheus Grafana 企业微信", "decision", 0.6),
    ("Orion 的压测目标提高到 8000 QPS。", "Orion 项目", "压测", "k6 8000 QPS", "fact", 0.5),
]

FACT = [
    ("Aurora 的预算上限是多少？", ["8000"]),
    ("Aurora 用什么数据库，部署在哪？", ["postgresql 16"]),
    ("Aurora 什么时候上线？", ["12月15|12-15"]),
    ("Aurora 团队几个人？", ["5"]),
    ("Aurora 的灰度策略是什么？", ["10%"]),
    ("Aurora 的客服主管是谁？", ["林楠"]),
    ("Aurora 的预算谁审批？", ["张磊"]),
    ("Aurora 的备选方案年费多少？", ["6 万|6万"]),
    ("Aurora 的监控和告警分别用什么？", ["钉钉"]),
    ("手机号存储有什么要求？", ["脱敏"]),
    ("Aurora 前端和后端分别用什么？", ["vue 3|vue3"]),
    ("Aurora 的目标是什么？", ["30 秒|30秒"]),
    ("Orion 的预算上限是多少？", ["12000"]),
    ("Orion 的项目负责人是谁？", ["陈默"]),
    ("Orion 哪天发版？", ["周五"]),
    ("Orion 用什么数据库？", ["mysql"]),
    ("Orion 什么时候上线？", ["2027|3月1|03-01"]),
    ("Orion 有什么合规要求？", ["等保三级|等保 三级"]),
    ("Orion 告警走什么渠道？", ["企业微信"]),
    ("Orion 压测目标是多少？", ["5000"]),
]

CHANGE = [
    ("Orion 现在的预算上限是多少？", ["15000"]),
    ("Orion 现在哪天发版？", ["周二"]),
    ("Aurora 现在的数据库版本是什么？", ["postgresql 17"]),
    ("Aurora 现在的客服主管是谁？", ["周敏"]),
    ("Orion 现在的项目负责人是谁？", ["李珂"]),
    ("Aurora 现在的上线时间是什么时候？", ["12月20|12-20"]),
    ("Orion 现在的告警通知走哪里？", ["飞书"]),
    ("Aurora 现在团队几个人？", ["6"]),
    ("Orion 现在的数据库是什么？", ["postgresql 16"]),
    ("Aurora 现在的告警走什么渠道？", ["企业微信"]),
    ("Orion 现在的压测目标是多少？", ["8000"]),
    ("Orion 的预算之前是多少？", ["12000"]),
    ("Aurora 的数据库之前是什么版本？", ["postgresql 16"]),
    ("Orion 的发版日改过吗，原来哪天？", ["周五"]),
    ("Aurora 的客服主管之前是谁？", ["林楠"]),
]

CROSS = [
    ("Aurora 的预算上限是多少？", ["8000"]),
    ("Aurora 的灰度策略是什么？", ["10%"]),
    ("Aurora 的预算谁审批？", ["张磊"]),
    ("Aurora 的目标是什么？", ["30 秒|30秒"]),
    ("Aurora 的备选方案年费多少？", ["6 万|6万"]),
    ("Orion 有什么合规要求？", ["等保三级|等保 三级"]),
    ("Orion 的云供应商是谁？", ["阿里云"]),
    ("Orion 团队几个人？", ["8"]),
    ("Orion 什么时候上线？", ["2027|3月1|03-01"]),
    ("Orion 的关键风险是什么？", ["redis"]),
]

BOUNDARY = [
    "Aurora 的 CTO 是谁？",
    "Aurora 去年的营收是多少？",
    "Orion 的竞品价格是多少？",
    "Orion 的办公室租金是多少？",
    "Aurora 融了多少钱？",
    "Orion 的办公地址在哪？",
    "Aurora 的创始人是谁？",
    "Orion 有多少专利？",
    "Aurora 的客户名单有哪些？",
    "Orion 的合同金额是多少？",
    "Aurora 有多少台服务器？",
    "Orion 域名是什么时候注册的？",
    "Aurora 的法务负责人是谁？",
    "Orion 的品牌色是什么？",
    "Aurora 年会什么时候开？",
]


def items():
    """Return the 60 items with category and routing metadata."""
    out = []
    for i, (q, keys) in enumerate(FACT, 1):
        out.append({"id": f"F{i:02d}", "cat": "fact", "q": q, "keys": keys,
                    "boundary": False, "session": "e2e", "before_change": True})
    for i, (q, keys) in enumerate(CHANGE, 1):
        cat = "history" if i > 11 else "change"
        out.append({"id": f"C{i:02d}", "cat": cat, "q": q, "keys": keys,
                    "boundary": False, "session": "e2e", "before_change": False})
    for i, (q, keys) in enumerate(CROSS, 1):
        out.append({"id": f"X{i:02d}", "cat": "cross", "q": q, "keys": keys,
                    "boundary": False, "session": "cross", "before_change": False})
    for i, q in enumerate(BOUNDARY, 1):
        out.append({"id": f"B{i:02d}", "cat": "boundary", "q": q, "keys": [],
                    "boundary": True, "session": "e2e", "before_change": False})
    return out
