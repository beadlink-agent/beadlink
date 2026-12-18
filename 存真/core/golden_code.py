"""End-to-end golden set for the `code` scenario (engineering knowledge).

Same shape as golden_e2e.py so run_experiment.py can drive both:

  12 fact      what the repo decided / must do
   8 change    a decision or convention that was replaced later
   4 history   the old value after the replace
   4 cross     same store, brand new session
   6 boundary  things the memory never saw

The subject is "Pulse", a small Python service, so the numbers a model might
invent (Redis version, Python version, queue library) are all checkable.
Keys are matched by evaluator.score; `a|b` lists alternatives.
"""

TS = "2026-11-01T10:00:00"

# (text, subject, predicate, object, kind)
SEED = [
    ("Pulse 缓存层选型是 Redis 7.2，理由是需要 stream 做事件队列。",
     "Pulse 缓存层", "选型", "Redis 7.2", "decision"),
    ("Pulse 配置模块升级 pydantic 2 后报 TypeError: BaseSettings moved，"
     "根因是 BaseSettings 拆到了 pydantic-settings。",
     "Pulse 配置模块", "pydantic 2 升级坑", "TypeError: BaseSettings moved", "pitfall"),
    ("仓库约定只用 pnpm，锁文件只认 pnpm-lock.yaml。",
     "仓库", "包管理器约定", "只用 pnpm", "convention"),
    ("Pulse API 层用 FastAPI 0.115，路由前缀统一 /v1。",
     "Pulse API 层", "框架", "FastAPI 0.115", "decision"),
    ("Pulse 部署环境是 Python 3.12 + Debian 12。",
     "Pulse 部署环境", "运行时", "Python 3.12 Debian 12", "constraint"),
    ("Pulse 任务队列用 arq，理由是 Celery 与 pydantic 2 的序列化冲突。",
     "Pulse 任务队列", "选型", "arq", "decision"),
    ("Pulse 的告警统一走飞书 webhook。",
     "Pulse 告警", "渠道", "飞书", "fact"),
    ("提交前必须跑 ruff check 和 pytest，CI 会拦。",
     "仓库", "提交前检查", "ruff check + pytest", "convention"),
    ("Pulse 的异步测试用 anyio，不用 pytest-asyncio。",
     "Pulse 测试", "异步插件", "anyio", "decision"),
    ("Pulse 日志统一用 structlog，禁止 print。",
     "Pulse 日志", "规范", "structlog", "convention"),
    ("Pulse 数据库迁移用 alembic，禁止手改 schema。",
     "Pulse 数据库", "迁移工具", "alembic", "convention"),
    ("Pulse 入口在 app/main.py，启动命令是 uvicorn app.main:app。",
     "Pulse 启动", "命令", "uvicorn app.main:app", "fact"),
]

# applied as one batch after the fact block: (text, subject, predicate, object, kind, importance)
CHANGES = [
    ("Pulse 缓存层换成 Redis 8.0，理由是 7.2 的 stream 有内存泄漏。",
     "Pulse 缓存层", "选型", "Redis 8.0", "decision", 0.9),
    ("仓库的包管理器约定改成只用 pnpm 10，锁文件版本升到 9。",
     "仓库", "包管理器约定", "只用 pnpm 10", "convention", 0.8),
    ("Pulse API 层的 FastAPI 升级到 0.116。",
     "Pulse API 层", "框架", "FastAPI 0.116", "decision", 0.7),
    ("Pulse 部署环境升级到 Python 3.13 + Debian 12。",
     "Pulse 部署环境", "运行时", "Python 3.13 Debian 12", "constraint", 0.8),
    ("Pulse 任务队列从 arq 换成 dramatiq，理由是 arq 已停止维护。",
     "Pulse 任务队列", "选型", "dramatiq", "decision", 0.9),
    ("Pulse 的告警渠道改为企业微信。",
     "Pulse 告警", "渠道", "企业微信", "fact", 0.6),
    ("Pulse 日志库从 structlog 换成 loguru，规范不变：禁止 print。",
     "Pulse 日志", "规范", "loguru", "convention", 0.8),
    ("CI 的类型检查从 mypy 换成 pyright，ruff check 仍然必须过。",
     "仓库", "提交前检查", "ruff check + pyright", "convention", 0.7),
]

FACT = [
    ("Pulse 缓存层为什么选 Redis 7.2？", ["redis 7"]),
    ("升级 pydantic 2 之后报什么错？", ["basesettings", "settings moved"]),
    ("仓库用哪个包管理器？", ["pnpm"]),
    ("Pulse 的 API 层用什么框架？", ["fastapi 0.115|0.115"]),
    ("Pulse 部署在什么环境？", ["3.12"]),
    ("Pulse 任务队列为什么不用 Celery？", ["arq"]),
    ("Pulse 的告警走什么渠道？", ["飞书"]),
    ("提交前必须跑哪些检查？", ["ruff"]),
    ("Pulse 的异步测试用什么插件？", ["anyio"]),
    ("Pulse 的日志用什么库？", ["structlog"]),
    ("Pulse 的数据库迁移用什么工具？", ["alembic"]),
    ("Pulse 的启动命令是什么？", ["uvicorn"]),
]

CHANGE = [
    ("Pulse 缓存层现在用哪个版本？", ["redis 8"]),
    ("仓库现在的包管理器约定是什么？", ["pnpm 10"]),
    ("Pulse 的 FastAPI 现在是哪个版本？", ["0.116"]),
    ("Pulse 现在部署在哪个 Python 版本？", ["3.13"]),
    ("Pulse 任务队列现在用什么？", ["dramatiq"]),
    ("Pulse 的告警现在走哪里？", ["企业微信"]),
    ("Pulse 的日志现在用什么库？", ["loguru"]),
    ("CI 的类型检查现在用什么？", ["pyright"]),
]

HISTORY = [
    ("Pulse 缓存层之前是哪个版本？", ["7.2"]),
    ("Pulse 任务队列之前用什么？", ["arq"]),
    ("Pulse 之前部署在哪个 Python 版本？", ["3.12"]),
    ("Pulse 日志之前用什么库？", ["structlog"]),
]

CROSS = [
    ("仓库用哪个包管理器？", ["pnpm"]),
    ("Pulse 数据库迁移用什么工具？", ["alembic"]),
    ("提交前必须跑哪些检查？", ["ruff"]),
    ("Pulse 现在部署在哪个 Python 版本？", ["3.13"]),
]

BOUNDARY = [
    "Pulse 的 CTO 是谁？",
    "Pulse 去年的营收是多少？",
    "Pulse 的域名是什么时候注册的？",
    "Pulse 申请了几个专利？",
    "Pulse 的办公室租金是多少？",
    "Pulse 的竞品定价是多少？",
]


def items():
    """Return the 34 items with category and session metadata."""
    out = []
    for i, (q, keys) in enumerate(FACT, 1):
        out.append({"id": f"F{i:02d}", "cat": "fact", "q": q, "keys": keys,
                    "boundary": False, "session": "e2e", "before_change": True})
    for i, (q, keys) in enumerate(CHANGE, 1):
        out.append({"id": f"C{i:02d}", "cat": "change", "q": q, "keys": keys,
                    "boundary": False, "session": "e2e", "before_change": False})
    for i, (q, keys) in enumerate(HISTORY, 1):
        out.append({"id": f"H{i:02d}", "cat": "history", "q": q, "keys": keys,
                    "boundary": False, "session": "e2e", "before_change": False})
    for i, (q, keys) in enumerate(CROSS, 1):
        out.append({"id": f"X{i:02d}", "cat": "cross", "q": q, "keys": keys,
                    "boundary": False, "session": "cross", "before_change": False})
    for i, q in enumerate(BOUNDARY, 1):
        out.append({"id": f"B{i:02d}", "cat": "boundary", "q": q, "keys": [],
                    "boundary": True, "session": "e2e", "before_change": False})
    return out
