"""验证「分层记忆」到底省不省 token，用两条独立证据链。

A 真实回放（数据库里跑过的真实会话）
    data/metrics.jsonl 里每一轮都记了 API 实收的 prompt_tokens。同一轮如果客户端
    自己把整段历史塞进去，会是多少？用同一批 question/answer 拼出 naive prompt 估算，
    和实收值对比。这条线不猜模型行为，只比「同样的对话内容」。

B 合成长会话（30 轮）
    同一段对话，两种做法逐轮比：
      naive  = system + 全部历史 (q,a) + 当前问题
      dbmt   = system + memory.recall(compact 600) + 当前问题
    给出每轮成本和整段累计成本。

估算器统一用项目自己的 utils.est_tokens_calibrated（k 已按真实 usage 标定过）。
不调用任何模型，可重复跑。

    python token_savings.py            # 打印表格 + 写 data/token_savings.json
    python token_savings.py --json     # 只输出 json
"""
import argparse
import json
import os
import statistics
import time

import config
import memory
import prompts
from store import Store
from utils import est_tokens_calibrated

ROOT = config.ROOT
METRICS = os.path.join(ROOT, "data", "metrics.jsonl")
OUT = os.path.join(ROOT, "data", "token_savings.json")
MODEL = "deepseek-chat"          # 标定系数对应的模型
SYSTEM = prompts.SYSTEM

# 一段真实感的开发会话：事实在对话里被反复提到，naive 只能靠历史，dbmt 靠 L2。
DIALOGUE = [
    ("user", "我们新项目 Orion 定了，预算每月 12000 元，负责人陈默。"),
    ("assistant", "记下了：Orion 每月预算 12000 元，负责人陈默。需要我列一下里程碑吗？"),
    ("user", "后端用 FastAPI，前端 Vue 3，数据库 PostgreSQL 16，先这样。"),
    ("assistant", "好的，技术栈记录为 FastAPI + Vue 3 + PostgreSQL 16。"),
    ("user", "缓存加个 Redis 7，部署在阿里云上海。"),
    ("assistant", "已记：Redis 7 做缓存，部署区域阿里云上海。"),
    ("user", "监控用 Prometheus 加 Grafana，告警发企业微信机器人。"),
    ("assistant", "监控与告警链路记下了。要不要把告警分级也定一下？"),
    ("user", "先不分级。数据库每天 02:00 全量备份，保留 30 天。"),
    ("assistant", "备份策略：每天 02:00 全量，保留 30 天。"),
    ("user", "团队 4 个人，周会每周三 10:00。"),
    ("assistant", "记下：4 人团队，周三 10:00 周会。"),
    ("user", "代码评审必须两人通过才能合并。"),
    ("assistant", "已记录为硬性约束：评审需两人通过。"),
    ("user", "上线时间先定 2027 年 3 月 1 日。"),
    ("assistant", "上线目标 2027-03-01，已记录。"),
    ("user", "帮我写下 Orion 的部署 checklist。"),
    ("assistant", "checklist：构建镜像、跑迁移、灰度 10%、观察 30 分钟、再全量。"),
    ("user", "灰度那步再细一点。"),
    ("assistant", "灰度：先 1 台实例 10 分钟，指标正常再扩到 50%，最后全量。"),
    ("user", "回滚方案呢？"),
    ("assistant", "回滚用上一版镜像 + 迁移脚本向下兼容一版，5 分钟内可回。"),
    ("user", "好。现在 Orion 每月预算多少来着？"),
    ("assistant", "每月 12000 元。"),
    ("user", "数据库版本？"),
    ("assistant", "PostgreSQL 16。"),
    ("user", "监控看板叫什么？"),
    ("assistant", "Prometheus + Grafana，看板按服务拆。"),
    ("user", "上线那天谁值班？"),
    ("assistant", "建议陈默主值班，后端与前端各一人备份。"),
]

# 真实的编码会话里，助手回合往往是一段代码 + 解释，几百字；这类会话才是记忆的主场。
FILLER_ANSWER = (
    "按刚才的约定，这里给出可执行的一版：\n"
    "  app/db.py 里把连接池设成 min=2 max=10，超时 5s；\n"
    "  migrations/0007_orion.sql 先加索引 (tenant_id, created_at)；\n"
    "  灰度阶段只放 10% 流量，指标看 p95 与错误率，超过阈值自动回滚；\n"
    "  回滚脚本保留上一版镜像 tag，迁移向下兼容一版。\n"
    "跑完把 apiserver 的 p95、错误率、连接数贴回来，我再判断要不要扩到 50%。"
)


def long_dialogue(user_turns=40):
    """把短问答扩成「重回合」会话：助手回答 300+ 字，贴近真实编码场景。"""
    out = []
    for i, (role, text) in enumerate(DIALOGUE):
        out.append((role, text))
        if role == "user":
            out.append(("assistant", FILLER_ANSWER))
    # 继续追加问答，让会话长到 40 个用户回合
    n = len([r for r, _ in out if r == "user"])
    extra = [
        ("user", "把这段连接池配置改成从环境变量读。"),
        ("user", "再加一个 readiness 探针。"),
        ("user", "灰度扩量前需要看哪些指标？"),
        ("user", "把回滚步骤写成脚本。"),
        ("user", "上线前的检查清单更新一版。"),
    ]
    while n < user_turns:
        q = extra[n % len(extra)]
        out.append(q)
        out.append(("assistant", FILLER_ANSWER + f"\n（第 {n + 1} 轮，先按这个版本落地。）"))
        n += 1
    return out


def history_text(pairs):
    return "\n".join(f"{role}: {text}" for role, text in pairs)


IN_SESSION = [
    ("记一下 Orion 的事：每月预算是 12000 元，负责人是陈默，上线时间是 2027-03-01，数据库用 PostgreSQL 16。",
     "好，都记下了。"),
    ("预算是多少？", "每月 12000 元。"),
    ("负责人是谁？", "陈默。"),
    ("什么时候上线？", "2027-03-01。"),
    ("数据库用什么？", "PostgreSQL 16。"),
    ("前端框架呢？", "Vue 3。"),
    ("缓存用的什么？", "Redis 7。"),
    ("部署在哪个环境？", "阿里云上海。"),
    ("备份策略是什么？", "每天 02:00 全量，保留 30 天。"),
]


def lane_d():
    """短会话、事实全部在会话里说过：auto 应当回放历史而不是塞记忆块。"""
    st = seed(os.path.join(ROOT, "data", "_token_savings_d.db"))
    st.db.execute("DELETE FROM l3")
    # the facts this dialogue states itself would have been extracted *in* it
    st.db.execute("UPDATE facts SET session='tin'")
    st.db.commit()
    sys_t = est_tokens_calibrated(SYSTEM, MODEL)
    history, rows = [], []
    cn = cc = ca = 0
    for i, (q, a) in enumerate(IN_SESSION, 1):
        naive = sys_t + est_tokens_calibrated(history_text(history), MODEL) \
            + est_tokens_calibrated(q, MODEL)
        mc = memory.recall(st, "normal", "compact", q, "tin", model=MODEL)
        ma = memory.recall(st, "normal", "auto", q, "tin", model=MODEL)
        qc = sys_t + mc["tokens"] + est_tokens_calibrated(q, MODEL)
        qa = sys_t + ma["tokens"] + est_tokens_calibrated(q, MODEL)
        cn += naive
        cc += qc
        ca += qa
        rows.append({"turn": i, "naive": naive, "compact": qc, "auto": qa,
                     "choice": ma.get("auto"), "auto_mem_tokens": ma["tokens"]})
        st.add_l3("2026-11-07T10:00:00", "tin", i, "用户", q)
        st.add_l3("2026-11-07T10:00:00", "tin", i, "助手", a)
        history += [("user", q), ("assistant", a)]
    return rows, cn, cc, ca


def lane_b(store, dialogue):
    """逐轮比较 naive 全历史 vs dbmt 记忆块。"""
    os.environ.setdefault("DBMT_MEM_VARIANT", "hybrid")
    turns, cum_n, cum_m = [], 0, 0
    sys_tokens = est_tokens_calibrated(SYSTEM, MODEL)
    u = 0
    for i, (role, text) in enumerate(dialogue, 1):
        if role != "user":
            continue
        u += 1
        hist = dialogue[:i - 1]
        naive = sys_tokens + est_tokens_calibrated(history_text(hist), MODEL) \
            + est_tokens_calibrated(text, MODEL)
        mem = memory.recall(store, "normal", "compact", text, "tsave", model=MODEL)
        dbmt = sys_tokens + mem["tokens"] + est_tokens_calibrated(text, MODEL)
        cum_n += naive
        cum_m += dbmt
        turns.append({"turn": u, "question": text,
                      "naive": naive, "dbmt": dbmt, "cum_naive": cum_n,
                      "cum_dbmt": cum_m,
                      "mem_tokens": mem["tokens"], "blocks": mem["blocks"]})
    return turns, cum_n, cum_m


def lane_a():
    """真实会话回放：实收 prompt_tokens vs 全历史估算。"""
    if not os.path.exists(METRICS):
        return {"sessions": 0, "note": "no metrics.jsonl"}
    rows = []
    with open(METRICS, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if not line:
                continue
            try:
                rows.append(json.loads(line))
            except json.JSONDecodeError:
                continue
    sessions, cur = [], []
    for r in rows:
        t = r.get("turn")
        if t == 1 and cur:
            sessions.append(cur)
            cur = []
        cur.append(r)
    if cur:
        sessions.append(cur)

    sys_tokens = est_tokens_calibrated(SYSTEM, MODEL)
    picked = []
    for s in sessions:
        turns = sorted({r.get("turn") for r in s if isinstance(r.get("turn"), int)})
        if len(s) < 8 or not turns:
            continue
        seq = [r for r in s if r.get("answer")]
        if len(seq) < 8:
            continue
        real = sum(r.get("prompt_tokens") or 0 for r in seq)
        naive = 0
        for i, r in enumerate(seq):
            hist = [(x.get("question", ""), x.get("answer", "")) for x in seq[:i]]
            naive += sys_tokens + est_tokens_calibrated(history_text(hist), MODEL) \
                + est_tokens_calibrated(r.get("question", ""), MODEL)
        picked.append({"turns": len(seq), "real_prompt_tokens": real,
                       "naive_est_tokens": naive,
                       "real_per_turn": round(real / len(seq), 1),
                       "naive_per_turn": round(naive / len(seq), 1)})
    return {"sessions": len(picked), "detail": picked}


def seed(path=None):
    """小的固定事实集，保证可重复（不依赖 mem_eval.db）。"""
    path = path or os.path.join(ROOT, "data", "_token_savings.db")
    if os.path.exists(path):
        os.remove(path)
    for suf in ("-wal", "-shm"):
        if os.path.exists(path + suf):
            os.remove(path + suf)
    st = Store(path)
    facts = [
        ("Orion 项目", "预算", "每月 12000 元", "Orion 项目每月预算是 12000 元", "fact", 0.9),
        ("Orion 项目", "数据库", "PostgreSQL 16", "Orion 项目的数据库是 PostgreSQL 16", "decision", 0.8),
        ("Orion 项目", "后端框架", "FastAPI", "Orion 项目后端使用 FastAPI", "decision", 0.8),
        ("Orion 项目", "前端框架", "Vue 3", "Orion 项目前端使用 Vue 3", "decision", 0.8),
        ("Orion 项目", "上线时间", "2027-03-01", "Orion 项目计划 2027-03-01 上线", "fact", 0.8),
        ("Orion 项目", "负责人", "陈默", "Orion 项目负责人是陈默", "fact", 0.7),
        ("Orion 项目", "缓存", "Redis 7", "Orion 项目使用 Redis 7 做缓存", "decision", 0.7),
        ("Orion 项目", "部署环境", "阿里云上海", "Orion 项目部署在阿里云上海", "fact", 0.7),
        ("Orion 项目", "监控", "Prometheus + Grafana", "Orion 项目用 Prometheus + Grafana 监控", "decision", 0.7),
        ("Orion 项目", "备份", "每天 02:00 全量，保留 30 天", "Orion 每天 02:00 全量备份，保留 30 天", "constraint", 0.8),
        ("团队", "周会", "每周三 10:00", "团队周会每周三 10:00", "fact", 0.6),
        ("团队", "评审", "两人通过", "代码评审必须两人通过", "constraint", 0.8),
        ("运维", "告警", "企业微信机器人", "告警发到企业微信机器人", "fact", 0.6),
        ("用户", "称呼偏好", "xiao ao", "用户叫 xiao ao", "pref", 0.9),
    ]
    for i, (subj, pred, obj, text, kind, imp) in enumerate(facts):
        st.add_fact(f"2026-09-{(i % 27) + 1:02d}T10:00:00", text, topic="Orion",
                    subject=subj, predicate=pred, obj=obj, kind=kind,
                    session="past", turn=i, importance=imp)
    st.set_l1("- 称呼：xiao ao\n- 目标：把 Orion 按时上线\n- 偏好：先给结论再给依据",
              "2026-11-01T00:00:00")
    return st


def lane_c():
    """抽取成本（后台那一半）：批量抽取每 3 轮一次，输入是模板 + 这几轮用户原话。

    只算模板与文本的规模，不调模型；输出按 EXTRACT_PREDICT 上限的一半估。
    """
    batch = 3
    sample = [q for r, q in DIALOGUE if r == "user"][:batch]
    text = "\n".join(f"[第{i}轮] 用户：{q}" for i, q in enumerate(sample, 1))
    src = __import__("prompts")
    prompt = src.render(src.BATCH_EXTRACT, context="（无）", text=text)
    tin = est_tokens_calibrated(prompt, MODEL)
    tout = config.EXTRACT_PREDICT // 2
    return {"turns_per_call": batch, "prompt_tokens": tin, "output_tokens": tout,
            "per_turn": round((tin + tout) / batch, 1)}


def summarize(turns, cum_n, cum_m):
    be = next((t["turn"] for t in turns if t["cum_dbmt"] <= t["cum_naive"]), None)
    last = turns[-1]
    return {"turns": len(turns), "total_naive": cum_n, "total_dbmt": cum_m,
            "saving_pct": round((cum_n - cum_m) / cum_n * 100, 1),
            "break_even_turn": be,
            "last_turn_ratio": round(last["dbmt"] / last["naive"], 3)}


def _polyline(turns, key, w, h, pad, ymax):
    n = len(turns)
    pts = []
    for i, t in enumerate(turns):
        x = pad[0] + (w - pad[0] - pad[2]) * (i / max(1, n - 1))
        y = h - pad[3] - (h - pad[1] - pad[3]) * (t[key] / ymax)
        pts.append(f"{x:.1f},{y:.1f}")
    return " ".join(pts)


def write_chart(path, short, long_, s_short, s_long):
    """两联累计成本图（SVG 内联，纯字符串，不引依赖）。"""
    W, H = 470, 290
    ink, dim, line = "#1B1A17", "#6B6A64", "#DDD9CE"
    c_naive, c_dbmt, paper = "#3E6B8A", "#2F5B54", "#FFFFFF"
    TOP = 46

    def panel(title, turns, s, dx):
        ymax = max(t["cum_naive"] for t in turns) * 1.06
        pad = (52, 16, 16, 34)
        gn = _polyline(turns, "cum_naive", W, H, pad, ymax)
        gd = _polyline(turns, "cum_dbmt", W, H, pad, ymax)
        grid = "".join(
            f'<line x1="{pad[0]}" y1="{H - pad[3] - (H - pad[1] - pad[3]) * f:.0f}" '
            f'x2="{W - pad[2]}" y2="{H - pad[3] - (H - pad[1] - pad[3]) * f:.0f}" '
            f'stroke="{line}" stroke-width="1" opacity=".6"/>' for f in (0, .25, .5, .75, 1))
        ticks = "".join(
            f'<text x="{pad[0] - 8}" y="{H - pad[3] - (H - pad[1] - pad[3]) * f + 3:.0f}" '
            f'text-anchor="end" font-size="10" fill="{dim}">{ymax * f / 1000:.0f}k</text>'
            for f in (0, .5, 1))
        n = len(turns)
        xs = "".join(
            f'<text x="{pad[0] + (W - pad[0] - pad[2]) * (i / max(1, n - 1)):.0f}" '
            f'y="{H - pad[3] + 16}" text-anchor="middle" font-size="10" fill="{dim}">'
            f'{turns[i]["turn"]}</text>' for i in {0, n // 2, n - 1})
        return f'''<g transform="translate({dx},{TOP})">
  <rect x="0" y="0" width="{W}" height="{H}" fill="{paper}"/>
  <text x="{pad[0]}" y="24" font-size="13" font-weight="600" fill="{ink}">{title}</text>
  <text x="{W - pad[2]}" y="24" text-anchor="end" font-size="12" fill="{c_dbmt}">省 {s["saving_pct"]}%</text>
  {grid}{ticks}{xs}
  <polyline points="{gn}" fill="none" stroke="{c_naive}" stroke-width="2"/>
  <polyline points="{gd}" fill="none" stroke="{c_dbmt}" stroke-width="2"/>
</g>'''

    legend = (f'<g><circle cx="16" cy="22" r="4" fill="{c_naive}"/>'
              f'<text x="26" y="26" font-size="11" fill="{dim}">全历史（naive）</text>'
              f'<circle cx="146" cy="22" r="4" fill="{c_dbmt}"/>'
              f'<text x="156" y="26" font-size="11" fill="{dim}">记忆块（dbmt，compact 600）</text>'
              f'<text x="{W * 2 - 12}" y="26" text-anchor="end" font-size="10" fill="{dim}">'
              f'纵轴：累计 prompt token　横轴：用户回合</text></g>')
    svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W * 2}" height="{TOP + H + 8}" '
           f'viewBox="0 0 {W * 2} {TOP + H + 8}" '
           f'font-family="Noto Sans SC, system-ui, sans-serif">'
           f'<rect width="100%" height="100%" fill="#F4F3EE"/>'
           f'{legend}{panel("B1 短问答（15 回合）", short, s_short, 0)}'
           f'{panel("B2 重回合编码（40 回合）", long_, s_long, W)}</svg>')
    with open(path, "w", encoding="utf-8") as f:
        f.write("<!doctype html><meta charset=utf-8><body style='margin:0;background:#F4F3EE'>"
                + svg)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--chart", default="", help="写一张 SVG/HTML 图到这个路径")
    args = ap.parse_args()

    st = seed()
    short = lane_b(st, DIALOGUE)
    long_ = lane_b(st, long_dialogue(40))
    a = lane_a()
    c = lane_c()
    s_short, s_long = summarize(*short), summarize(*long_)
    d_rows, d_naive, d_compact, d_auto = lane_d()

    out = {"model": MODEL,
           "extract_cost": c,
           "short_chat": {**s_short, "curve": short[0]},
           "long_code": {**s_long, "curve": long_[0]},
           "lane_a": a,
           "in_session": {"naive": d_naive, "compact": d_compact, "auto": d_auto,
                          "rows": d_rows},
           "ts": time.strftime("%Y-%m-%d %H:%M:%S")}
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(out, f, ensure_ascii=False, indent=2)

    if args.json:
        print(json.dumps(out, ensure_ascii=False))
        return

    def table(name, turns, s):
        print(f"\n=== {name}：{s['turns']} 个用户回合 ===")
        print(f"{'轮':>3} {'naive':>7} {'dbmt':>6} {'本轮省':>7} {'累计省':>7}")
        marks = {1, 3, 5, 10, 20, 30, 40}
        for t in turns:
            if t["turn"] in marks:
                one = (t["naive"] - t["dbmt"]) / t["naive"] * 100
                cum = (t["cum_naive"] - t["cum_dbmt"]) / t["cum_naive"] * 100
                print(f"{t['turn']:>3} {t['naive']:>7} {t['dbmt']:>6} "
                      f"{one:>6.0f}% {cum:>6.1f}%")
        print(f"累计 naive {s['total_naive']} / dbmt {s['total_dbmt']} "
              f"→ 省 {s['saving_pct']}%，盈亏平衡第 {s['break_even_turn']} 轮")

    table("B1 短问答会话（历史很轻）", short[0], s_short)
    table("B2 重回合编码会话（助手每轮 300+ 字）", long_[0], s_long)

    print("\n=== A 真实会话回放（metrics.jsonl，实收 vs 全历史估算）===")
    if not a.get("detail"):
        print("没有足够长的会话")
    else:
        for d in a["detail"][:8]:
            pct = (d["naive_est_tokens"] - d["real_prompt_tokens"]) / d["naive_est_tokens"] * 100
            print(f"{d['turns']:>3} 轮  实收 {d['real_prompt_tokens']:>6}  "
                  f"全历史估 {d['naive_est_tokens']:>6}  省 {pct:>5.1f}%  "
                  f"(每轮 {d['real_per_turn']} vs {d['naive_per_turn']})")
    print("\n=== C 抽取成本（后台批量，每 3 轮一次）===")
    print(f"输入 ~{c['prompt_tokens']} tok/次，输出上限 {config.EXTRACT_PREDICT}（按一半估）"
          f" → 折合每轮 ~{c['per_turn']} tok")
    for name, s in (("短问答", s_short), ("重回合", s_long)):
        net = s["total_naive"] - s["total_dbmt"] - c["per_turn"] * s["turns"]
        pct = net / s["total_naive"] * 100
        print(f"  {name}：扣掉抽取后净省 {pct:.1f}%（{net} tok）")

    print("\n=== D 短会话、事实都在会话里说过（auto 应当回放历史）===")
    for r in d_rows:
        print(f"  轮 {r['turn']:>2}  naive {r['naive']:>5}  compact {r['compact']:>5}  " 
              f"auto {r['auto']:>5} [{r['choice']}]")
    print(f"  累计 naive {d_naive} / compact {d_compact} / auto {d_auto}")
    print(f"  auto 比 compact 省 {(d_compact - d_auto) / d_compact * 100:.1f}%，" 
          f"比 naive 省 {(d_naive - d_auto) / d_naive * 100:.1f}%")
    if args.chart:
        write_chart(args.chart, short[0], long_[0], s_short, s_long)
        print(f"写了图 {args.chart}")

    print(f"\n写了 {OUT}")


if __name__ == "__main__":
    main()
