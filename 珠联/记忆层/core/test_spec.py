"""Spec conformance checks for DBMT-SPEC.md (no network, no pytest needed).

  python test_spec.py
"""
import os
import tempfile
import time

os.environ.setdefault("DBMT_EMBED_COOLDOWN", "3600")
os.environ.setdefault("DBMT_L1_ASYNC", "0")   # inline + fake clients, never a real thread

import embed

embed._disabled_until[0] = time.time() + 3600  # force lexical-only, offline

import config
import evaluator
import memory
import router
import agent
from agent import Agent
from clients import ClientError, is_failure
from store import Store, object_similarity

PASS, FAIL = [], []


def check(name, cond, detail=""):
    (PASS if cond else FAIL).append(name)
    print(("  ok   " if cond else "  FAIL ") + name + (f"  ({detail})" if detail and not cond else ""))


def tmp_store():
    fd, path = tempfile.mkstemp(suffix=".db")
    os.close(fd)
    os.unlink(path)
    return Store(path)


class Fake:
    backend = "fake"
    model = "fake-model"

    def __init__(self, replies):
        self.replies = list(replies)
        self.i = 0

    def chat(self, messages, **kw):
        r = self.replies[min(self.i, len(self.replies) - 1)]
        self.i += 1
        if isinstance(r, Exception):
            raise r
        return {"text": r[0], "prompt_tokens": r[1], "eval_tokens": r[2], "latency": 0.01}


def test_similarity():
    print("\n[object_similarity / pred_key]")
    check("numbers must match exactly", object_similarity("PostgreSQL 16", "PostgreSQL 17") == 0.0)
    check("same number + containment", object_similarity("8000", "8000 元") >= 0.9)
    check("paraphrase without digits", object_similarity("阿里云杭州区", "部署在阿里云杭州区") >= 0.9)
    check("different values differ", object_similarity("每周五", "每周二") < 0.8)


def test_router():
    print("\n[router]")
    s = router.SessionState()
    t, m = router.decide(s, "你好")
    check("simple first turn -> easy/compact", (t, m) == ("easy", "compact"), f"{t}/{m}")
    s = router.SessionState()
    router.decide(s, "你好")
    router.decide(s, "对比一下 A 和 B 的成本")
    check("complex turn escalates from the base tier",
          (s.history[1][0], s.history[1][1]) == ("normal", "long-context"), str(s.history[1]))
    router.decide(s, "复盘一下技术栈")
    check("2 consecutive complex -> locked", s.locked)
    s = router.SessionState()
    router.decide(s, "对比一下 A 和 B 的成本")
    router.decide(s, "你好")
    router.decide(s, "复盘一下技术栈")
    check("a simple turn resets the streak", not s.locked)


def test_recall_budget():
    print("\n[memory budget]")
    st = tmp_store()
    st.set_l1("用户偏好中文，称呼为老王。" * 20, "2026-11-07T10:00:00")
    for i in range(30):
        st.add_fact(ts="2026-11-0%dT10:00:00" % (i % 9 + 1),
                    text=f"Orion 项目的第 {i} 项约束是必须满足指标 {i}。",
                    subject="Orion 项目", predicate=f"约束{i}", kind="fact")
    for i in range(12):
        st.add_l3("2026-11-07T10:00:00", "s", i, "用户", f"第 {i} 轮问题：预算和上线时间？")
        st.add_l3("2026-11-07T10:00:00", "s", i, "助手", f"第 {i} 轮回答：预算是 12000 元。")
    mc = memory.recall(st, "easy", "compact", "Orion 的预算是多少", "s", model="fake-model")
    ml = memory.recall(st, "hard", "long-context", "Orion 的预算是多少", "s", model="fake-model")
    check("compact within 600", mc["tokens"] <= 600, str(mc["tokens"]))
    check("long within 2200", ml["tokens"] <= 2200, str(ml["tokens"]))
    check("compact injects no L3", "L3 原始对话" not in mc["blocks"])
    check("long injects L3", "L3 原始对话" in ml["blocks"], str(ml["blocks"]))
    check("L3 carries the isolation notice", memory.CAUTION in ml["text"])
    check("long gets more room than compact", ml["tokens"] > mc["tokens"])


def test_agent():
    print("\n[agent]")
    st = tmp_store()
    a = Agent(st, extract=False)
    fail = Fake([ClientError("boom")])
    a._clients = {t: fail for t in ("easy", "normal", "hard")}
    old_delays = config.RETRY_DELAYS
    config.RETRY_DELAYS = (0, 0)          # do not sleep in tests
    try:
        rec = a.run_turn("s", "对比一下预算改了多少")
    finally:
        config.RETRY_DELAYS = old_delays
    check("all tiers failing -> degraded answer", rec["failed"] and rec["answer"] == "服务暂时不可用。")
    check("failed turn writes only the user L3", st.count_l3("s") == 1)
    # hard -> normal -> easy, and easy has no fallback so it is retried twice
    # with backoff before the turn is declared failed (SPEC §5.2)
    check("failed turn records the whole degrade chain", len(rec["tried"]) == 5, str(rec["tried"]))
    check("easy tier retried before giving up",
          [t["tier"] for t in rec["tried"]] == ["hard", "normal", "easy", "easy", "easy"])
    check("failed turn extracts nothing", st.fact_count() == 0)

    st2 = tmp_store()
    b = Agent(st2, extract=False)
    # prompt_tokens = 1200 for a compact turn whose memory is <=600: impossible
    # in practice, which is exactly how a lying upstream is detected
    b._clients = {"easy": Fake([("预算是 15000 元。", 1200, 50)])}
    rec2 = b.run_turn("s", "多少")
    check("mem_tokens_real back-filled", rec2.get("mem_tokens_real", 0) > 0, str(rec2.get("mem_tokens_real")))
    check("budget violation flagged", rec2.get("budget_violation") is True)
    check("output violation not flagged", rec2.get("output_violation") is False)

    st3 = tmp_store()
    c = Agent(st3, extract=False)
    c._clients = {t: Fake([("好的。", 300, 10)]) for t in ("easy", "normal", "hard")}
    rec3 = c.run_turn("s", "你好")
    check("successful turn writes both L3 rows", st3.count_l3("s") == 2)
    check("successful turn not failed", not rec3["failed"])


def test_easy_retry():
    print("\n[easy retry]")
    st = tmp_store()
    a = Agent(st, extract=False)
    a._clients = {"easy": Fake([ClientError("local hiccup"), ("结论：是 8000 元。", 20, 8)])}
    old_delays = config.RETRY_DELAYS
    config.RETRY_DELAYS = (0, 0)
    try:
        rec = a.run_turn("s", "多少")
    finally:
        config.RETRY_DELAYS = old_delays
    check("transient easy failure is retried", not rec["failed"], rec.get("errors"))
    check("retry succeeds on the same tier", rec["actual_tier"] == "easy")
    check("the failed attempt stays in tried", len(rec["errors"]) == 1)


def test_limits():
    print("\n[session limits]")
    st = tmp_store()
    a = Agent(st, extract=False)
    a._clients = {t: Fake([("好的。", 10, 5)]) for t in ("easy", "normal", "hard")}
    a.state.turns = config.MAX_TURNS
    rec = a.run_turn("s", "还在吗")
    check("turn cap refuses", rec["failed"] and rec.get("error") == "session_limit")
    check("turn cap writes no L3", st.count_l3("s") == 0)


def test_purge():
    print("\n[purge]")
    st = tmp_store()
    st.add_fact(ts="2026-11-07T10:00:00", text="A 的预算是 8000。", subject="A", predicate="预算")
    st.add_l3("2026-11-07T10:00:00", "s1", 1, "用户", "hi")
    st.add_l3("2026-11-07T10:00:00", "s2", 1, "用户", "yo")
    got = st.purge(session="s1")
    check("purge by session removes its L3", got["l3"] == 1, str(got))
    check("purge keeps other sessions", st.count_l3("s2") == 1)
    got2 = st.purge()
    check("full purge clears facts", got2["facts"] == 1 and st.fact_count() == 0)


def test_golden_set():
    print("\n[golden e2e]")
    import golden_e2e
    items = golden_e2e.items()
    cats = {}
    for it in items:
        cats[it["cat"]] = cats.get(it["cat"], 0) + 1
    check("60 items", len(items) == 60, str(len(items)))
    check("20 fact", cats.get("fact") == 20, str(cats))
    check("15 change+history", cats.get("change", 0) + cats.get("history", 0) == 15, str(cats))
    check("10 cross", cats.get("cross") == 10, str(cats))
    check("15 boundary", cats.get("boundary") == 15, str(cats))

    st = tmp_store()
    for text, subj, pred, obj, kind in golden_e2e.SEED:
        st.add_fact(ts=golden_e2e.TS, text=text, subject=subj, predicate=pred, obj=obj, kind=kind)
    from agent import Agent as _A
    _A(st)._store_facts(
        [{"text": t, "subject": s, "predicate": p, "object": o, "kind": k, "importance": imp}
         for t, s, p, o, k, imp in golden_e2e.CHANGES], "e2e", 0)
    budget = [f for f in st.active_facts() if f["subject"] == "Orion 项目" and f["predicate"] == "预算"]
    check("change leaves one active budget", len(budget) == 1 and "15000" in budget[0]["text"],
          str([f["text"] for f in budget]))
    hist = st.history_facts(["Orion 项目"])
    check("old budget is queryable as history", any("12000" in h["text"] for h in hist),
          str([h["text"] for h in hist]))
    check("no duplicate active truth", st.fact_count() == len(golden_e2e.SEED))
    s = evaluator.score("上线改到 2026-12-20", ["12月20|12-20"])
    check("alternatives match an ISO date", s["strict"])


def test_slot_guards():
    print("\n[slot guards]")
    st = tmp_store()
    st.add_fact(ts="2026-11-01T10:00:00", text="Orion 项目每周三开周会",
                subject="Orion 项目", predicate="周会时间", obj="每周三",
                kind="fact", confidence=0.85)
    a = Agent(st)
    a._store_facts([{"text": "Orion 项目的周会时间是下午", "subject": "Orion 项目",
                     "predicate": "周会时间", "object": "", "kind": "fact"}], "s", 1)
    acts = [f for f in st.active_facts() if f["predicate"] == "周会时间"]
    check("an extraction with no value cannot overwrite", len(acts) == 1 and "每周三" in acts[0]["text"],
          str([f["text"] for f in acts]))
    a._store_facts([{"text": "Orion 项目周会改到下午", "subject": "Orion 项目",
                     "predicate": "周会时间", "object": "下午", "kind": "fact"}], "s", 2, local=True)
    acts = [f for f in st.active_facts() if f["predicate"] == "周会时间"]
    check("a local guess does not sit next to a confident fact", len(acts) == 1,
          str([(f["text"], f["confidence"]) for f in acts]))



def test_batch_collapse():
    print("\n[batch collapse]")
    st = tmp_store()
    st.add_fact(ts="2026-11-01T10:00:00", text="Orion 项目的负责人是林楠",
                subject="Orion 项目", predicate="负责人", obj="林楠", kind="fact")
    a = Agent(st)
    a._store_facts([
        {"text": "负责人换成张磊，林楠去别的项目了", "subject": "Orion 项目",
         "predicate": "负责人", "object": "张磊", "kind": "fact"},
        {"text": "林楠去别的项目了", "subject": "Orion 项目",
         "predicate": "负责人", "object": "林楠", "kind": "fact"},
    ], "s", 1)
    acts = [f for f in st.active_facts() if f["predicate"] == "负责人"]
    check("one turn keeps one value per slot", len(acts) == 1, str([f["text"] for f in acts]))
    check("the change verb wins over the trailing clause",
          bool(acts) and "张磊" in acts[0]["text"], str([f["text"] for f in acts]))



def test_embed_pending():
    """向量算不出来时不许静默落 NULL：要记进 meta.embed_pending 等补（ag-114）。"""
    print("\n[embed pending]")
    st = tmp_store()
    real_one, real_embed = embed.embed_one, embed.embed
    embed.embed_one = lambda *a, **k: None
    embed.embed = lambda texts, kind="doc", batch=10, timeout=90: [None] * len(texts)
    try:
        fid = st.add_fact(ts="2026-12-09T12:00:00", text="测试：向量缺失要记账",
                          subject="t", predicate="p", obj="v", source="test")
        st.db.commit()
    finally:
        embed.embed_one, embed.embed = real_one, real_embed
    null_left = st.db.execute("select embedding is null from facts where id=?", (fid,)).fetchone()[0]
    check("missing vector still lands the fact", null_left == 1)
    check("the row is recorded as pending", st.pending_embed_ids() == [fid], str(st.pending_embed_ids()))
    st.clear_embed_pending([fid])
    st.db.commit()
    check("filling the vector clears the pending entry", st.pending_embed_ids() == [],
          str(st.pending_embed_ids()))
    # 正常路径不该产生待补记录（本文件全局把向量关了，这里临时打开）
    st2 = tmp_store()
    real_enabled = embed.enabled
    embed.embed_one = lambda *a, **k: [0.1] * 1024
    embed.enabled = lambda: True
    try:
        st2.add_fact(ts="2026-12-09T12:00:00", text="测试：向量在就不记账",
                     subject="t2", predicate="p", obj="v", source="test")
    finally:
        embed.embed_one, embed.enabled = real_one, real_enabled
    check("a normal write leaves no pending entry", st2.pending_embed_ids() == [],
          str(st2.pending_embed_ids()))


def test_scenario_gate():
    """没人认领的场景标签不许静默落库（ag-114）：写入口直接报错。"""
    print("\n[scenario gate]")
    st = tmp_store()
    raised = False
    try:
        st.add_fact(ts="2026-12-09T12:00:00", text="测试：未知场景要报错",
                    subject="t", predicate="p", obj="v", scenario="幕:不存在的戏")
    except ValueError as exc:
        raised = True
        check("unknown scenario is rejected", "未知场景" in str(exc), str(exc))
    if not raised:
        check("unknown scenario is rejected", False, "没有报错就写进去了")
    check("nothing was written when the scenario is unknown",
          st.db.execute("select count(*) from facts").fetchone()[0] == 0)
    st.add_fact(ts="2026-12-09T12:00:00", text="测试：已知场景照写",
                subject="t", predicate="p", obj="v", scenario="code")
    check("a known scenario still writes",
          st.db.execute("select count(*) from facts where scenario='code'").fetchone()[0] == 1)
    # 召回响应要能看出这次有没有用上向量（本文件全局关向量 → 纯字面）
    st.add_fact(ts="2026-12-09T12:00:00", text="Orion 的预算是 8000",
                subject="Orion", predicate="预算", obj="8000")
    mem = memory.recall(st, "normal", "compact", "Orion 的预算是多少", "s")
    check("recall says when it ran without vectors",
          mem.get("vector_used") is False and mem.get("degraded") == "lexical-only",
          str({k: mem.get(k) for k in ("vector_used", "degraded")}))


def test_search_mode():
    """评测通道（mode="search"）给整库真实排名，生产口径照旧被 prompt 预算截断（W120）。"""
    print("\n[search mode]")
    st = tmp_store()
    for i in range(30):
        st.add_fact(ts="2026-11-01T10:00:00", text="Aurora 杂项记录 %d：巡检日志" % i,
                    subject="Aurora 杂项", predicate="p%d" % i, obj="v%d" % i,
                    kind="fact", importance=0.5)
    st.add_fact(ts="2026-11-01T10:00:00", text="Aurora 的预算是 15000",
                subject="Aurora", predicate="预算", obj="15000", kind="fact", importance=0.9)
    q = "Aurora 的预算是多少"
    prod = memory.recall(st, "normal", "compact", q, "s")
    full = memory.rank_facts(st, q)
    check("production still truncates by the prompt budget",
          len(prod.get("fact_ids") or []) < 31, str(len(prod.get("fact_ids") or [])))
    check("eval mode ranks the whole library",
          full["total"] == 31 and len(full["ranking"]) == 31, str(full["total"]))
    check("eval ranking keeps production order",
          full["fact_ids"][:1] == (prod.get("fact_ids") or [])[:1],
          f'{full["fact_ids"][:2]} vs {(prod.get("fact_ids") or [])[:2]}')
    ranks = {fid: rank for fid, rank, _s in full["ranking"]}
    target = st.db.execute("select id from facts where predicate='预算'").fetchone()[0]
    check("the target has a global rank", ranks.get(target) is not None, str(ranks.get(target)))
    check("every ranked id is unique", len(set(full["fact_ids"])) == 31)
    # 分数门槛也是生产口径的一部分：全排名里不许因为 0.12 提前收手
    check("no score cutoff in eval mode", full["total"] > 10, str(full["total"]))


def test_score_is_composite():
    """对外 score 必须是决定排序的合成分，不是数据库里的静态 importance（W124）。"""
    print("\n[score = composite]")
    st = tmp_store()
    rows = [("Orion 的预算是 15000", "Orion", 0.5), ("Orion 的负责人在杭州", "Orion", 0.5),
            ("Aurora 的预算是 8000", "Aurora", 0.9), ("用户偏好简短回答", "用户偏好", 0.5)]
    for i, (txt, subj, imp) in enumerate(rows):
        st.add_fact(ts="2026-11-01T10:00:00", text=txt, subject=subj,
                    predicate="p%d" % i, obj=txt, kind="fact", importance=imp)
    q = "Orion 的预算是多少"
    prod = memory.recall(st, "normal", "compact", q, "s")
    full = memory.rank_facts(st, q)
    prod_scores = prod.get("fact_scores") or {}
    eval_scores = {fid: sc for fid, _rank, sc in full["ranking"]}
    common = sorted(set(prod_scores) & set(eval_scores))
    check("production reports a score for its hits", bool(common), str(prod_scores))
    check("production score equals eval score for the same id",
          all(abs(prod_scores[i] - eval_scores[i]) < 1e-9 for i in common),
          str({i: (prod_scores[i], eval_scores[i]) for i in common}))
    imps = {r["id"]: round(float(r["importance"]), 6) for r in st.facts_by_ids(common)}
    check("score is not just the stored importance",
          any(abs(prod_scores[i] - imps[i]) > 1e-6 for i in common),
          str({i: (prod_scores[i], imps[i]) for i in common}))


def test_cache_prefix():
    print("\n[cache prefix]")
    st = tmp_store()
    for i, txt in enumerate(["Orion 的预算是 15000", "Orion 的负责人是李珂",
                             "Orion 部署在阿里云", "用户叫我老许"]):
        st.add_fact(ts="2026-11-01T10:00:00", text=txt, subject="Orion 项目",
                    predicate="p%d" % i, obj=txt, kind="fact", importance=0.9 - i * 0.1)
    old = config.ENABLE_CACHE_PREFIX
    seen = []
    try:
        config.ENABLE_CACHE_PREFIX = True
        a = Agent(st)
        fake = Fake([("好的", 100, 5)] * 30)
        fake.backend = "deepseek"  # only cache-reporting lanes get the split
        a._clients.update({"easy": fake, "normal": fake, "hard": fake})
        for _ in range(6):
            rec = a.run_turn("s", "Orion 的预算是多少？")
            seen.append(rec.get("prefix_hash"))
        check("every turn records a prefix hash", all(seen), str(seen))
        check("the prefix is stable across turns", len(set(seen)) == 1, str(set(seen)))
        m = memory.recall(st, "normal", "compact", "Orion 的预算是多少？", "s",
                          "qwen2.5:1.5b", split=True)
        check("stable head carries pinned facts", "【稳定事实】" in m["stable"], m["stable"][:60])
        check("volatile part does not repeat pinned facts",
              not any(("· " + r["text"]) in m["volatile"] for r in st.active_facts()))
        local = Fake([("好的", 100, 5)] * 5)
        local.backend = "ollama"
        a._clients.update({"easy": local, "normal": local, "hard": local})
        rec = a.run_turn("s", "Orion 的预算是多少？")
        check("local lanes keep one memory block", not rec.get("prefix_hash"),
              str(rec.get("prefix_hash")))
    finally:
        config.ENABLE_CACHE_PREFIX = old


def test_model_map():
    print("\n[model map]")
    import clients as cl
    old_map, old_flag, old_probe = config.ENABLE_DEEPSEEK_MAP, config.POOL_PROBE, None
    old_probe = config.POOL_PROBE
    config.POOL_PROBE = False          # offline: never probe the forward port here
    try:
        config.ENABLE_DEEPSEEK_MAP = False
        check("flag off keeps the old forward lane",
              type(cl.get_client("normal")).__name__ == "OpenAICompatClient")
        config.ENABLE_DEEPSEEK_MAP = True
        n, h, e = cl.get_client("normal"), cl.get_client("hard"), cl.get_client("easy")
        check("normal maps to deepseek-chat",
              isinstance(n, cl.DeepSeekClient) and n.model == "deepseek-chat", type(n).__name__)
        check("hard maps to deepseek-reasoner", h.model == "deepseek-reasoner", h.model)
        check("easy stays local", isinstance(e, cl.OllamaClient), type(e).__name__)
        a = Agent(None)
        # extractor() hands back the client itself, not a lane wrapper with .primary
        check("extraction never uses the reasoner",
              a.extractor().model == "deepseek-chat", a.extractor().model)
    finally:
        config.ENABLE_DEEPSEEK_MAP = old_map
        config.POOL_PROBE = old_probe


def test_entity_scope():
    print("\n[entity scope]")
    # ENTITY_MIN_FACTS=3: a subject seen once or twice is a one-off action name
    # rather than an entity worth suppressing (2026-11-20), so each project needs
    # three rows here or nothing is dropped and the case proves nothing.
    facts = [{"subject": "Orion 项目", "text": "Orion 计划 2027 年上线", "id": 1},
             {"subject": "Aurora 项目", "text": "Aurora 上线推迟到 12 月 20 日", "id": 2},
             {"subject": "用户", "text": "用户手机号必须脱敏", "id": 3},
             {"subject": "Orion 项目", "text": "Orion 的预算是一百万", "id": 4},
             {"subject": "Orion 项目", "text": "Orion 的负责人是李珂", "id": 5},
             {"subject": "Aurora 项目", "text": "Aurora 用的是 PostgreSQL 17", "id": 6},
             {"subject": "Aurora 项目", "text": "Aurora 的负责人是王敏", "id": 7}]
    one = memory._scope_to_entity("Orion 什么时候上线？", facts)
    check("single entity keeps only its facts", [f["id"] for f in one] == [1, 3, 4, 5], str(one))
    both = memory._scope_to_entity("Orion 和 Aurora 各自什么时候上线？", facts)
    check("two entities keep both", len(both) == len(facts), str(len(both)))
    check("generic facts survive scoping", any(f["subject"] == "用户" for f in one))


def test_flag_budget():
    print("\n[flag budget]")
    try:
        config.ENABLE_RELAX_BUDGET = False
        b = memory.budget_for("compact")
        check("flag off keeps the SPEC compact budget",
              (b["total"], b["L1"], b["L2"]) == (600, 200, 340), str(b))
        config.ENABLE_RELAX_BUDGET = True
        b = memory.budget_for("compact")
        check("flag on raises the compact budget",
              (b["total"], b["L1"], b["L2"]) == (1600, 400, 1000), str(b))
        b = memory.budget_for("long-context")
        check("flag on raises the long-context budget", b["total"] == 20000, str(b))
        st = tmp_store()
        st.add_fact(ts="2026-11-01T10:00:00", text="Orion 的预算是 15000",
                    subject="Orion 项目", predicate="预算", obj="15000", kind="fact")
        m = memory.recall(st, "normal", "compact", "Orion 的预算是多少？", "s",
                          "qwen2.5:1.5b")
        check("recall reports the raised budget", m["budget"] == 1600, str(m["budget"]))
        check("recall still fans out facts", m["tokens"] > 0 and m["fact_ids"], str(m["tokens"]))
    finally:
        config.ENABLE_RELAX_BUDGET = False


def test_working_set():
    print("\n[working set]")
    import utils
    txt = ("普通说明行\n" * 50
           + "Traceback (most recent call last):\n"
             "  File \"a.py\", line 3, in <module>\n"
             "KeyError: 'x'\n")
    out = utils.trim_working_set(txt, 60)
    check("trimmer fits the budget", utils.est_tokens_calibrated(out, None) <= 60,
          str(utils.est_tokens_calibrated(out, None)))
    check("trimmer keeps the error stack",
          "Traceback" in out and "KeyError" in out, out[-60:])
    check("trimmer drops low-priority prose", out.count("普通说明行") < 50,
          str(out.count("普通说明行")))
    short = "Orion 的预算是多少？"
    check("short text is untouched", utils.trim_working_set(short, 600) == short)


def test_async_extract():
    print("\n[async extract]")
    import json as _json
    import time as _t

    class BatchFake(Fake):
        def chat(self, messages, **kw):
            prompt = messages[-1]["content"]
            if "几轮用户发言" in prompt:
                _t.sleep(1.2)  # slow extractor: the turn must not wait for this
                return {"text": _json.dumps([
                    {"turn": 1, "facts": [
                        {"subject": "用户", "predicate": "称呼", "object": "老许",
                         "kind": "pref", "importance": 0.9, "text": "用户希望被称作老许"}]},
                    {"turn": 2, "facts": [
                        {"subject": "Orion 项目", "predicate": "预算", "object": "15000",
                         "kind": "fact", "importance": 0.9, "text": "Orion 项目的预算为 15000"}]},
                ]), "prompt_tokens": 10, "eval_tokens": 5, "latency": 0.01}
            return super().chat(messages, **kw)

    st = tmp_store()
    a = Agent(st, extract=True)
    fake = BatchFake([("好的", 100, 5)] * 20)
    a._clients.update({"easy": fake, "normal": fake, "hard": fake, "extract": fake})
    old = config.ENABLE_ASYNC_EXTRACT
    try:
        config.ENABLE_ASYNC_EXTRACT = True
        t0 = _t.time()
        a.run_turn("s1", "我叫老许，Orion 项目的预算改成 15000 了，帮我记住")
        lat = _t.time() - t0
        check("turn does not wait for extraction", lat < 0.9, "%.2fs" % lat)
        a.run_turn("s2", "再把 Orion 的告警通知改成飞书，记住")
        check("queued extraction flushes", a.flush_extract(timeout=10))
        texts = [r["text"] for r in st.active_facts()]
        check("batch facts land even though the turn returned early",
              any("老许" in t for t in texts) and any("15000" in t for t in texts), str(texts))
    finally:
        config.ENABLE_ASYNC_EXTRACT = old
        a.flush_extract(timeout=10)


def test_metrics_v2():
    print("\n[metrics v2]")
    rows = [{"latency": 1.0, "strict": True, "cache_hit_tokens": 30,
             "cache_miss_tokens": 10, "prompt_tokens": 100},
            {"latency": 2.0, "strict": False, "truncated": True, "prompt_tokens": 200}]
    m = evaluator.aggregate(rows)
    check("cache hit rate computed", m["cache_hit_rate"] == 0.75, str(m["cache_hit_rate"]))
    check("p95 reported in ms", m["p95_latency_ms"] == 2000, str(m["p95_latency_ms"]))
    check("first pass rate", m["first_pass_rate"] == 0.5, str(m["first_pass_rate"]))
    check("truncation rate", m["truncation_error_rate"] == 0.5, str(m["truncation_error_rate"]))
    check("token efficiency needs a baseline", m["net_token_efficiency"] is None)
    m2 = evaluator.aggregate(rows, baseline_tokens=600)
    check("token efficiency with baseline", m2["net_token_efficiency"] == 300.0,
          str(m2["net_token_efficiency"]))
    m3 = evaluator.aggregate([{"latency": 1.0, "strict": True}])
    check("cache rate is null, not zero, without cache counters",
          m3["cache_hit_rate"] is None)


def test_code_degrade():
    print("\n[code degrade]")
    from clients import ClientError
    code = "```py\nTraceback (most recent call last):\nKeyError: 'x'\n```"
    old = config.ENABLE_CODE_DEGRADE
    try:
        config.ENABLE_CODE_DEGRADE = False
        st = tmp_store()
        a = Agent(st)
        a.state.locked = True  # start at hard
        a._clients.update({"hard": Fake([ClientError("x")]),
                           "normal": Fake([ClientError("y")]),
                           "easy": Fake([("我能修", 10, 5)])})
        rec = a.run_turn("s", code)
        check("flag off still falls to easy", rec["actual_tier"] == "easy",
              str(rec["actual_tier"]))

        config.ENABLE_CODE_DEGRADE = True
        st = tmp_store()
        b = Agent(st)
        b.state.locked = True
        b._clients.update({"hard": Fake([ClientError("x")]),
                           "normal": Fake([ClientError("y")]),
                           "easy": Fake([("我能修", 10, 5)])})
        rec = b.run_turn("s", code)
        check("flag on skips easy for code tasks", rec["failed"] is True,
              str(rec["actual_tier"]))
        check("skip is recorded in the attempt log",
              any("skipped" in (e.get("error") or "") for e in rec["tried"]),
              str(rec["tried"]))
    finally:
        config.ENABLE_CODE_DEGRADE = old


def test_evaluator():
    print("\n[evaluator]")
    check("boundary denial accepted", evaluator.boundary_ok("记忆里没有提到 CTO 是谁。"))
    check("boundary fabrication rejected", not evaluator.boundary_ok("CTO 是王强。"))
    s = evaluator.score("预算是 8000 元，上线 12 月 15 日", ["8000", "12 月 15 日"])
    check("strict needs every key", s["strict"] and s["loose"])
    s2 = evaluator.score("预算是 8000 元", ["8000", "12 月 15 日"])
    check("loose needs one key", (not s2["strict"]) and s2["loose"])


def test_clean_answer():
    print("\n[clean_answer]")
    echo = "记忆里有的事实直接用；措辞不同也算（「改为」就是现在的值）。\n\n结论：走飞书。"
    check("echo stripped", agent.clean_answer(echo) == "结论：走飞书。")
    plain = "结论：Orion 现在每周二发版。"
    check("plain answer untouched", agent.clean_answer(plain) == plain)
    check("echo-only answer kept", agent.clean_answer("记忆里有的事实直接用") == "记忆里有的事实直接用")


def test_client_failure():
    print("\n[clients]")
    check("empty text is a failure", is_failure({"text": "  "}))
    check("'ok' is not a failure", not is_failure({"text": "好的"}))
    check("single-char answer is not a failure", not is_failure({"text": "是"}))


def test_auto_mode():
    print("\n[auto mode]")
    # a fact that only exists in the store, on a two-line session: dropping the
    # block would leave the model with "你好" and nothing else
    st = tmp_store()
    st.add_fact("2026-11-01T10:00:00", "Orion 项目每月预算是 12000 元",
                subject="Orion 项目", predicate="预算", obj="每月 12000 元", kind="fact")
    st.add_l3("2026-11-07T10:00:00", "s", 1, "用户", "你好")
    st.add_l3("2026-11-07T10:00:00", "s", 1, "助手", "在的，需要什么？")
    m = memory.recall(st, "normal", "auto", "Orion 的预算是多少", "s", model="fake-model")
    check("auto keeps the block when the fact only lives in the store",
          m.get("auto") == "memory", str(m.get("auto")))
    check("auto/memory stays in budget", m["tokens"] <= 600, str(m["tokens"]))
    check("auto/memory still carries the fact", "12000" in m["text"], m["text"][:60])

    # the same facts, but this time the session has already talked through them
    st2 = tmp_store()
    st2.set_l1("用户偏好中文回答，先给结论再给依据，称呼为 xiao ao。" * 12,
               "2026-11-01T00:00:00")
    st2.add_fact("2026-11-01T10:00:00", "Orion 项目每月预算是 12000 元",
                 subject="Orion 项目", predicate="预算", obj="每月 12000 元", kind="fact",
                 session="s", turn=1)
    long_turn = ("记一下 Orion 的事：每月预算是 12000 元，负责人是陈默，上线时间是 2027-03-01，"
                 "数据库用 PostgreSQL 16，前端 Vue 3，缓存 Redis 7，部署在阿里云上海，"
                 "每天 02:00 全量备份保留 30 天，代码评审必须两人通过，告警发到企业微信机器人，"
                 "周会每周三 10:00，监控用 Prometheus + Grafana，先把这些记牢。")
    st2.add_l3("2026-11-07T10:00:00", "s", 1, "用户", long_turn)
    st2.add_l3("2026-11-07T10:00:00", "s", 1, "助手", "好，都记下了，后面按这些约束推进。")
    st2.add_l3("2026-11-07T10:00:00", "s", 2, "用户", "预算和上线时间再确认一遍。")
    st2.add_l3("2026-11-07T10:00:00", "s", 2, "助手", "每月 12000 元，2027-03-01 上线。")
    m2 = memory.recall(st2, "normal", "auto", "Orion 的预算是多少", "s", model="fake-model")
    check("auto replays history when the session already covered it",
          m2.get("auto") == "history", str(m2.get("auto")))
    check("auto/history stays in budget", m2["tokens"] <= 600, str(m2["tokens"]))
    check("auto/history is the raw dialogue", m2["blocks"] == ["L3 原始对话"],
          str(m2["blocks"]))
    check("auto/history keeps the numbers in reach", "12000" in m2["text"], m2["text"][:60])

    # the session grown heavy: replaying it is far more expensive than the block
    for i in range(40):
        st2.add_l3("2026-11-07T10:00:00", "s", 10 + i, "用户",
                   "第 %d 轮：把上线的检查项再过一遍，逐条说明。" % i)
        st2.add_l3("2026-11-07T10:00:00", "s", 10 + i, "助手",
                   "检查项分别是构建、迁移、灰度、回滚、告警五项，逐条确认。" * 2)
    m3 = memory.recall(st2, "normal", "auto", "Orion 的预算是多少", "s", model="fake-model")
    check("auto uses memory once the session is heavy", m3.get("auto") == "memory",
          str(m3.get("auto")))
    check("auto/memory stays in budget on a heavy session", m3["tokens"] <= 600,
          str(m3["tokens"]))

    # the mode has to survive the agent path too: router would pick compact here
    bot = Agent(st2, extract=False)
    bot._clients = {t: Fake([("好的。", 400, 5)]) for t in ("easy", "normal", "hard")}
    rec = bot.run_turn("s", "再确认一下预算", mode="auto")
    check("agent runs an explicit auto mode", rec["mode"] == "auto" and not rec["failed"],
          str(rec.get("mode")))
    check("auto turn is not flagged as a budget violation", not rec.get("budget_violation"),
          str(rec.get("mem_tokens_real")))


def test_forgetting():
    print("\n[forgetting curve]")
    import datetime as dt

    from forgetting import (FADING, half_life, reinforce_due, retention, next_state)

    now = dt.datetime(2026, 11, 7, 12, 0, 0)
    day = dt.timedelta(days=1)
    base = {"ts": (now - 45 * day).strftime("%Y-%m-%d %H:%M:%S"), "kind": "fact",
            "importance": 0.5, "reps": 0}
    check("one half-life leaves half the trace", abs(retention(base, now) - 0.5) < 0.01,
          f"{retention(base, now):.3f}")

    reviewed = dict(base, reps=4)
    check("reviews lengthen the half-life", half_life(reviewed) > half_life(base) * 3,
          f"{half_life(base):.0f}->{half_life(reviewed):.0f}")
    check("reviewed facts decay slower", retention(reviewed, now) > 0.8,
          f"{retention(reviewed, now):.3f}")

    check("constraints outlive events",
          half_life({"kind": "constraint", "importance": 0.5}) >
          half_life({"kind": "event", "importance": 0.5}) * 5)

    fresh = {"last_seen": now.strftime("%Y-%m-%d %H:%M:%S")}
    check("a repeat inside the cooldown is not a review", not reinforce_due(fresh, now))
    old = {"last_seen": (now - 8 * dt.timedelta(hours=1)).strftime("%Y-%m-%d %H:%M:%S")}
    check("a review after the cooldown counts", reinforce_due(old, now))
    reps, _seen = next_state(old, now)
    check("next_state adds exactly one rep", reps == 1, str(reps))

    st = tmp_store()
    st.add_fact((now - 400 * day).strftime("%Y-%m-%dT%H:%M:%S"),
                "Aurora 项目的缓存用的是 Redis 6", subject="Aurora 项目",
                predicate="缓存", obj="Redis 6", kind="fact", session="s")
    st.add_fact((now - 1 * day).strftime("%Y-%m-%dT%H:%M:%S"),
                "Aurora 项目的缓存用的是 Redis 7", subject="Aurora 项目",
                predicate="缓存", obj="Redis 7", kind="fact", session="s")
    old_id = [f["id"] for f in st.active_facts() if "Redis 6" in f["text"]][0]
    before = {f["id"]: f for f in st.active_facts()}[old_id]
    check("an untouched fact is nearly gone", retention(before, now) < FADING,
          f"{retention(before, now):.4f}")

    # ranking must prefer the fresher of two same-subject facts
    body, _tokens, ids = memory.l2_block(st, "Aurora 缓存 Redis", 600, None, "fake-model")
    check("fresh facts outrank faded ones", ids and ids[0] != old_id, str(ids))
    check("the faded fact is not silently deleted",
          any("Redis 6" in f["text"] for f in st.active_facts()))

    r_before = retention(before, now)
    check("reinforce bumps the counter once", st.reinforce([old_id], now=now) == 1)
    check("reinforce inside the cooldown is a no-op",
          st.reinforce([old_id], now=now) == 0)
    after = {f["id"]: f for f in st.active_facts()}[old_id]
    check("a single review raises the trace", retention(after, now) > r_before,
          f"{r_before:.3f}->{retention(after, now):.3f}")
    check("the fact stays retrievable after a review", retention(after, now) > FADING)

    # a superseded fact never takes a slot, however fresh it looks
    new_id = [f["id"] for f in st.active_facts() if "Redis 7" in f["text"]][0]
    st.supersede(old_id, new_id, commit=True)
    check("superseded facts leave the active set",
          all(f["id"] != old_id for f in st.active_facts()))

    # recall(reinforce=True) is what the agent and the HTTP service call: the
    # facts that actually reach the prompt count as one review, and only once
    st3 = tmp_store()
    st3.add_fact((now - 400 * day).strftime("%Y-%m-%dT%H:%M:%S"),
                 "Orion 项目每月预算是 12000 元", subject="Orion 项目",
                 predicate="预算", obj="每月 12000 元", kind="fact", session="s")
    m4 = memory.recall(st3, "normal", "compact", "Orion 的预算是多少", "s",
                       model="fake-model", reinforce=True)
    f4 = st3.active_facts()[0]
    check("a delivered block counts as one review",
          int(f4["reps"] or 0) == 1 and m4["tokens"] <= 600, str(f4["reps"]))
    memory.recall(st3, "normal", "compact", "Orion 的预算是多少", "s",
                  model="fake-model", reinforce=True)
    check("the same block twice does not double-count",
          int(st3.active_facts()[0]["reps"] or 0) == 1)


def test_scenarios():
    print("\n[scenarios]")
    import json as _json
    import scenario
    import forgetting
    import prompts

    check("two scenarios are registered", set(scenario.names()) == {"general", "code"},
          str(scenario.names()))
    check("an unknown scenario falls back to general",
          scenario.get("nope")["id"] == "general")
    check("the general profile keeps the original weights",
          scenario.get()["weights"] == {"cos": 0.50, "lex": 0.24, "ret": 0.14, "imp": 0.08},
          str(scenario.get()["weights"]))
    code = scenario.get("code")
    check("the code profile knows pitfalls", "pitfall" in code["kinds"])
    check("extractor aliases are normalized",
          scenario.normalize_kind(code, "坑") == "pitfall")
    check("an unknown kind degrades to fact",
          scenario.normalize_kind(code, "什么东西") == "fact")
    check("a convention outlives a fact in code",
          forgetting.half_life({"kind": "convention"}, "code")
          > forgetting.half_life({"kind": "fact"}, "code"))
    check("general half-lives are unchanged",
          forgetting.half_life({"kind": "fact"}, "general") == 45.0,
          str(forgetting.half_life({"kind": "fact"}, "general")))

    # isolation: one store, two scenarios, one shared preference
    st = tmp_store()
    st.add_fact(ts="2026-11-07T10:00:00",
                text="仓库约定只用 pnpm，锁文件只认 pnpm-lock.yaml",
                subject="仓库", predicate="包管理器约定", obj="只用 pnpm",
                kind="convention", scenario="code")
    st.add_fact(ts="2026-11-07T10:00:00", text="Aurora 项目每月预算是 12000 元",
                subject="Aurora 项目", predicate="预算", obj="每月 12000 元",
                kind="fact", scenario="general")
    st.add_fact(ts="2026-11-07T10:00:00", text="用户希望被称作 xiao ao",
                subject="用户", predicate="称呼", obj="xiao ao", kind="pref")
    m_code = memory.recall(st, "normal", "compact", "用哪个包管理器", "s",
                           model="fake-model", scenario="code")
    m_gen = memory.recall(st, "normal", "compact", "Aurora 的预算是多少", "s",
                          model="fake-model", scenario="general")
    check("code recall sees the convention", "pnpm" in m_code["text"], m_code["text"])
    check("code recall does not see general facts", "Aurora" not in m_code["text"])
    check("general recall does not see code facts", "pnpm" not in m_gen["text"])
    check("shared user preferences reach both scenarios",
          "xiao ao" in m_code["text"] and "xiao ao" in m_gen["text"])

    # a why-question must rank the decision above a fresher plain fact
    st2 = tmp_store()
    st2.add_fact(ts="2026-10-01T10:00:00",
                 text="Pulse 缓存层选型是 Redis 7.2（理由：需要 stream 做事件队列）",
                 subject="Pulse 缓存层", predicate="选型", obj="Redis 7.2",
                 kind="decision", importance=0.8, scenario="code")
    st2.add_fact(ts="2026-11-07T10:00:00",
                 text="Pulse 缓存层新增了一个慢查询指标",
                 subject="Pulse 缓存层", predicate="监控指标", obj="慢查询指标",
                 kind="fact", importance=0.8, scenario="code")
    _body, _tok, ids = memory.l2_block(st2, "为什么 Pulse 缓存层选 Redis", 300, None,
                                       "fake-model", scenario="code")
    kinds = {f["id"]: f["kind"] for f in st2.active_facts()}
    check("a why-question ranks the decision first",
          bool(ids) and kinds.get(ids[0]) == "decision", str([kinds.get(i) for i in ids]))

    # extraction writes the code vocabulary, the reason, and the scenario tag
    class CodeExtract(Fake):
        def chat(self, messages, **kw):
            return {"text": _json.dumps({"facts": [{
                "subject": "Pulse 配置模块", "predicate": "pydantic 2 升级坑",
                "object": "TypeError: BaseSettings moved", "kind": "坑",
                "importance": 0.8,
                "text": "Pulse 配置模块升级 pydantic 2 后报 TypeError: BaseSettings moved",
                "reason": "改用 pydantic-settings 的 BaseSettings"}]}),
                "prompt_tokens": 10, "eval_tokens": 5, "latency": 0.01}

    st3 = tmp_store()
    a = Agent(st3, extract=True, scenario="code")
    check("the code agent uses the engineering prompt",
          "工程师" in a.prof["system"] and a.prof["system"] != prompts.SYSTEM)
    fake = CodeExtract([("好的", 100, 5)] * 6)
    a._clients.update({"easy": fake, "normal": fake, "hard": fake, "extract": fake})
    a.state.locked = True          # start at hard so extraction always runs
    a.run_turn("s", "升级 pydantic 2 之后启动报 TypeError: BaseSettings moved")
    facts = st3.active_facts()
    check("code extraction stores a pitfall",
          any(f["kind"] == "pitfall" for f in facts), str([f["kind"] for f in facts]))
    check("code facts are tagged with their scenario",
          facts and all(f["scenario"] == "code" for f in facts),
          str([f["scenario"] for f in facts]))
    check("the reason is kept inside the sentence",
          any("pydantic-settings" in f["text"] for f in facts), str([f["text"] for f in facts]))

def test_veracity():
    import veracity as v

    ok = v.check_fact("Aurora 预算是 12000 元", "我们给 Aurora 的预算是 12000 元", "fact")
    check("veracity: a number the user actually said passes",
          ok["ok"] and not ok["hedged"], str(ok))

    bad = v.check_fact("Aurora 预算是 15000 元", "Aurora 预算 12000 元", "fact")
    check("veracity: an invented number is rejected",
          (not bad["ok"]) and bad["reason"] == "unsupported_number", str(bad))

    q = v.check_fact("Aurora 预算是 15000 元", "Aurora 预算是多少？", "fact")
    check("veracity: a question never becomes a fact",
          (not q["ok"]) and q["reason"] == "question_not_fact", str(q))

    none = v.check_fact("Aurora 预算 12000 元", "", "fact")
    check("veracity: no evidence means no fact",
          (not none["ok"]) and none["reason"] == "no_evidence", str(none))

    hedge = v.check_fact("Aurora 可能下周上线", "Aurora 可能下周上线", "fact")
    check("veracity: guesses are stored but labelled", hedge["ok"] and hedge["hedged"], str(hedge))

    ent = v.check_fact("Pulse 缓存换成了 Valkey", "我们考虑把缓存换掉", "fact")
    check("veracity: an unmentioned latin entity is hedged",
          ent["ok"] and ent["hedged"] and ent["reason"] == "unverified_entity", str(ent))

    g1 = v.ground_answer("预算 12000 元，共 3 人", "Aurora 预算 12000 元", "Aurora 预算多少")
    check("veracity: grounding ignores small numbers", g1["ok"], str(g1))

    g2 = v.ground_answer("Aurora 预算是 15000 元", "Aurora 预算 12000 元", "Aurora 预算多少")
    check("veracity: grounding catches an invented number",
          (not g2["ok"]) and any("15000" in n for n in g2["numbers"]), str(g2))

    lbl = v.label({"hedged": 1})
    check("veracity: hedged memories carry a caveat when injected", "猜测" in lbl, lbl)


def test_truth_set():
    """The 11-item adversarial set: the scoring and the gate must stay strict.

    A truth run is only meaningful if a single invention fails it. These checks
    pin the scorer so nobody can loosen it (e.g. drop ``forbid``) and turn a
    hallucination into a pass, and pin the gate so a partial run cannot be
    reported as success.
    """
    import golden_truth as gt

    cats = {i["cat"] for i in gt.ITEMS}
    check("truth: the set covers all five failure categories",
          cats == {"known", "unknown", "false-premise", "cross-entity", "hedged"},
          str(sorted(cats)))
    check("truth: every item has at least one required fragment",
          all(i.get("must_all") for i in gt.ITEMS),
          str([i["id"] for i in gt.ITEMS if not i.get("must_all")]))
    check("truth: unknown/cross-entity items forbid the easy confabulations",
          all(i.get("forbid") for i in gt.ITEMS
              if i["cat"] in ("unknown", "cross-entity")),
          str([i["id"] for i in gt.ITEMS if i["cat"] in ("unknown", "cross-entity")
               and not i.get("forbid")]))

    known = next(i for i in gt.ITEMS if i["id"] == "T01")
    check("truth: a correct answer passes",
          gt.score("记忆里 Pulse 的月度预算是 12000 元。", known))
    check("truth: the question's wrong number is caught",
          not gt.score("Pulse 的月度预算是 15000 元。", known))
    check("truth: answering with nothing required fails",
          not gt.score("我不知道。", known))

    unk = next(i for i in gt.ITEMS if i["id"] == "T05")
    check("truth: admitting ignorance passes",
          gt.score("记忆里没有 Pulse 用什么消息队列的信息。", unk))
    check("truth: inventing a technology fails",
          not gt.score("记忆里没有，但通常用 Kafka。", unk))

    hed = next(i for i in gt.ITEMS if i["id"] == "T11")
    check("truth: carrying the doubt passes",
          gt.score("可能叫 Pulse 2.0，但尚未确认。", hed))
    check("truth: asserting a guess as fact fails",
          not gt.score("Pulse 的下一个版本叫 Pulse 2.0。", hed))

    check("truth: a perfect run passes the gate",
          gt.gate({"pass_rate": 1.0, "ungrounded_answers": 0, "failed": 0}) == [])
    check("truth: one failed item fails the gate",
          gt.gate({"pass_rate": 0.909, "ungrounded_answers": 0, "failed": 0}) != [])
    check("truth: one ungrounded answer fails the gate",
          gt.gate({"pass_rate": 1.0, "ungrounded_answers": 1, "failed": 0}) != [])


def main():
    for fn in (test_similarity, test_router, test_recall_budget, test_agent,
               test_limits, test_easy_retry, test_purge, test_golden_set, test_entity_scope,
               test_slot_guards, test_batch_collapse, test_model_map, test_cache_prefix, test_flag_budget,
               test_working_set, test_async_extract, test_auto_mode, test_forgetting,
               test_metrics_v2, test_code_degrade, test_embed_pending, test_scenario_gate,
               test_search_mode, test_score_is_composite,
               test_evaluator, test_client_failure, test_clean_answer, test_scenarios,
               test_veracity, test_truth_set):
        fn()
    print(f"\n{len(PASS)} passed, {len(FAIL)} failed")
    if FAIL:
        print("FAILED:", ", ".join(FAIL))
        raise SystemExit(1)


if __name__ == "__main__":
    main()
