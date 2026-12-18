"""Main pipeline: route -> recall memory under budget -> prompt -> call -> degrade -> write back."""
import json
import hashlib
import os
import threading
import time

import config
import embed
import memory as memmod
import prompts
import router
import scenario as scenmod
import veracity
from clients import (AutoClient, ClientError, DeepSeekClient, get_client,
                     is_failure, make_client)
from store import _pred_key
from utils import (est_tokens, est_tokens_calibrated, now, observe_tokens,
                   trim_working_set, truncate_calibrated)


TIER_ORDER = {"easy": 0, "normal": 1, "hard": 2}


def _max_tier(a, b):
    """Return the stronger of two tier names (benchmark floor helper)."""
    return a if TIER_ORDER.get(a, 0) >= TIER_ORDER.get(b, 0) else b


FACT_HINTS = ("预算", "数据库", "部署", "负责", "上线", "每周", "必须", "决定", "改成", "改用",
              "以后", "记住", "选型", "偏好", "会议", "截止", "密码", "地址",
              "监控", "告警", "灰度", "迁移", "人数", "版本", "金额", "日期", "时间", "称呼")

# generic subjects the extractor falls back on when the sentence names a type
# rather than an entity ("项目" for "Orion 项目", "用户" for the speaker)
GENERIC_SUBJECTS = {"用户", "我", "我们", "助手", "他", "她", "你", "自己", "",
                    "项目", "团队", "公司", "产品", "系统", "服务", "客户", "应用"}


def _prefix_hash(text: str) -> str:
    """Stable id of the cacheable head, so a test can assert it did not move."""
    return hashlib.sha1(text.encode("utf-8")).hexdigest()[:12]


def _profile_ok(text: str) -> bool:
    """A profile must carry substance: a model sometimes returns "-" or a label."""
    body = " ".join(part.strip("-·* \t") for part in (text or "").splitlines()).strip()
    return len(body) >= 8


_ECHO_PREFIX = tuple(ln.strip().lstrip("-·* \t")[:14]
                    for ln in prompts.SYSTEM.split("\n") if ln.strip().lstrip("-·* \t"))


def clean_answer(text):
    """剪掉答案开头的系统提示词复述。

    云端推理模型偶尔把 SYSTEM 的头一句当成答案的开场白（1396 轮里 19 次），
    答案本身是对的，但开头多一行「记忆里有的事实直接用；措辞不同也算」。
    只剪与 SYSTEM 某行前 14 字相同的开头行，且必须在正文之前，避免误伤。
    """
    if not text:
        return text
    lines = text.split("\n")
    i = 0
    while i < len(lines) - 1:
        head = lines[i].strip().lstrip("-·* \t")
        if head and any(head.startswith(pre) for pre in _ECHO_PREFIX):
            i += 1
            continue
        break
    return "\n".join(lines[i:]).strip() or text


def _trim_lines(text: str, limit: int) -> str:
    """Cut at a line boundary so the profile never ends mid-sentence (P1-9 UX)."""

    text = text.strip()
    if len(text) <= limit:
        return text
    cut = text[:limit]
    head = cut.rsplit("\n", 1)[0]
    return head if len(head) >= limit // 2 else cut


def _is_code_task(text: str) -> bool:
    t = text or ""
    return any(m in t for m in config.CODE_MARKERS)


def _factful(text: str) -> bool:
    """Cheap pre-filter: turns that plausibly carry durable facts are worth extracting
    even on the easy tier (the doc's rule was 'easy skips L2' — that lost every
    fact mentioned in a casual turn)."""
    if any(ch.isdigit() for ch in text):
        return True
    return any(h in text for h in FACT_HINTS)


CHANGE_MARKERS = ("改为", "改成", "换成", "换为", "调成", "调为", "现在是",
                  "变为", "提高到", "降低到", "定为", "换到")


def _collapse_batch(facts):
    """One user sentence often yields two conflicting values for the same slot.

    "负责人换成张磊，林楠去别的项目了" was extracted as 负责人=张磊 AND
    负责人=林楠; the second one superseded the first and put the person who just
    left back in charge. Within a single turn, one slot keeps one value: prefer
    the fact whose text carries a change verb, else the earlier one.
    """
    if not facts or len(facts) < 2:
        return facts
    groups = {}
    for i, f in enumerate(facts):
        subj = (f.get("subject") or "").strip()
        pred = _pred_key(f.get("predicate") or "")
        obj = (f.get("object") or "").strip()
        if not pred or not obj:
            continue
        groups.setdefault((subj, pred), []).append((i, f))
    drop = set()
    for items in groups.values():
        if len(items) < 2:
            continue
        objs = {(f.get("object") or "").strip().lower() for _i, f in items}
        if len(objs) < 2:
            continue
        marked = [it for it in items if any(m in (it[1].get("text") or "") for m in CHANGE_MARKERS)]
        keep = marked[0] if marked else items[0]
        for it in items:
            if it[0] != keep[0]:
                drop.add(it[0])
    if not drop:
        return facts
    if os.environ.get("DBMT_TRACE"):
        print("[batch] dropped %d conflicting fact(s)" % len(drop))
    return [f for i, f in enumerate(facts) if i not in drop]


class Agent:
    def __init__(self, store, extract=False, fail_turns=(), num_predict=None,
                 scenario="general", tier_floor=None):
        self.store = store
        self.scenario = scenario or "general"
        self.prof = scenmod.get(self.scenario)
        # Benchmark knob: on a machine without the local model the easy lane
        # cannot answer, so the golden runs pin a floor and keep measuring the
        # memory layer instead of the environment. Unset in production.
        self.tier_floor = tier_floor if tier_floor in ("easy", "normal", "hard") else None
        self.state = router.SessionState()
        self.extract = extract
        self.fail_turns = tuple(fail_turns)
        self.num_predict = num_predict
        self._clients = {}
        self._easy = None
        self._local7b = None
        self.session_input = 0
        self.session_output = 0
        self._l1_lock = threading.Lock()
        self._l1_thread = None
        self._ex_cv = threading.Condition()
        self._ex_items = []
        self._ex_thread = None
        self._ex_busy = False
        os.makedirs(os.path.dirname(config.METRICS_PATH), exist_ok=True)

    # -- clients -------------------------------------------------------------
    def client(self, tier):
        if tier not in self._clients:
            self._clients[tier] = get_client(tier, self.fail_turns)
        return self._clients[tier]

    def easy_client(self):
        if self._easy is None:
            self._easy = get_client("easy")
        return self._easy

    def local7b_client(self):
        """Middle rung of the extraction chain: reads digits/proper nouns far more
        reliably than the 1.5B, but does not depend on the cloud (SPEC D12)."""
        if self._local7b is None:
            from clients import OllamaClient
            self._local7b = OllamaClient(config.EXTRACT_LOCAL_MID)
        return self._local7b

    def extractor(self):
        """Structured-output client for fact extraction (local when asked)."""
        if config.EXTRACT_TIER == "easy":
            return self.easy_client()
        if config.EXTRACT_TIER == "local7b":
            return self.local7b_client()
        if "extract" not in self._clients:
            if config.EXTRACT_BACKEND == "deepseek" and config.DEEPSEEK_KEY:
                # structured extraction is a chat job, never the reasoner
                cloud = DeepSeekClient(config.EXTRACT_MODEL_MAP["model"])
            elif config.ENABLE_DEEPSEEK_MAP:
                # segment 1: extraction is a chat job, never the reasoner
                cloud = DeepSeekClient(config.EXTRACT_MODEL_MAP["model"])
            else:
                cloud = make_client("normal")
                cloud.model = config.EXTRACT_MODEL
            if config.EXTRACT_TIER in ("auto", "cloud") and config.LOCAL_EXTRACT_FALLBACK:
                # chain: cloud -> local 7B -> local 1.5B. A reasoning model
                # intermittently returns empty/truncated JSON on long prompts;
                # going straight to the 1.5B loses digits (seen live: 5 of 10
                # turns produced none, and 1.5B missed 6 of 8 facts).
                self._clients["extract"] = AutoClient(cloud, self.local7b_client())
            else:
                # 2026-11-21: no local fallback by default. A failed extraction
                # must leave the memory untouched, not write what a tiny model
                # guessed (it invented a "周三" that was never said).
                self._clients["extract"] = cloud
        return self._clients["extract"]

    # -- one turn ------------------------------------------------------------
    def run_turn(self, session, text, boundary=False, mode=None, scenario=None):
        prof = scenmod.get(scenario) if scenario else self.prof
        sys_prompt = prof["system"]
        scenario_id = prof["id"]
        # SPEC §5.4: hard session limits are checked before doing any work.
        # The input side must include the question itself: checking only what has
        # already been spent let a 119k session accept a 5k turn (limit overshoot).
        # Segment 3: with a relaxed budget the caller may paste a whole file or
        # a long stack trace. Trim it first (error stack > diff > code > prose) so
        # the budgeted part is what the model actually needs to debug.
        if config.ENABLE_RELAX_BUDGET and text:
            text = trim_working_set(text, config.WORKING_SET_MAX)
        incoming = max(1, int(est_tokens(text) * config.TOKEN_K_INIT))
        if self.state.turns >= config.MAX_TURNS \
                or self.session_input + incoming > config.MAX_SESSION_INPUT \
                or self.session_output >= config.MAX_SESSION_OUTPUT:
            rec = {
                "turn": self.state.turns + 1, "tier": None, "mode": None,
                "actual_tier": None, "degraded": False, "failed": True,
                "boundary_hit": boundary, "errors": [], "question": text,
                "answer": "本会话预算已用完，请开新会话。",
                "error": "session_limit",
            }
            rec["ts"] = now()
            self._log(rec)
            return rec

        tier, routed = router.decide(self.state, text)
        if self.tier_floor:
            # Keep ``routed`` untouched: the memory budget follows the router's
            # mode, only the answering model is pinned.
            tier = _max_tier(tier, self.tier_floor)
        mode = mode or routed
        rec = {
            "turn": self.state.turns, "tier": tier, "mode": mode,
            "actual_tier": None, "degraded": False, "failed": False,
            "boundary_hit": boundary, "errors": [], "question": text,
            "scenario": scenario_id,
        }
        answer, cur, memory_prompt = None, tier, None
        tried = []
        tries = {}
        started = time.time()
        while cur:
            # SPEC I6: one turn gets 45 s total, not 45 s per tier. Without this
            # three failing tiers (30 s each + retries) blow far past the budget.
            left = config.TURN_DEADLINE - (time.time() - started)
            if left < 5:
                tried.append({"tier": cur, "error": f"turn deadline ({config.TURN_DEADLINE}s) exhausted"})
                rec["errors"].append(tried[-1])
                break
            m = mode if cur == tier else router.shrink_for_degrade(cur, mode)
            client = self.client(cur)
            model = getattr(client, "model", "") or config.TIER_MODEL.get(cur, "")
            # Prefix caching only pays off where the provider reports cache hits.
            # Splitting also hurts a 1.5B: with the pinned head separated it read
            # the prefix as background and answered "记忆里没有" for F18.
            use_split = (config.ENABLE_CACHE_PREFIX
                         and getattr(client, "backend", "") == "deepseek")
            mem = memmod.recall(self.store, cur, m, text, session, model=model,
                                split=use_split, reinforce=True, scenario=prof["id"])
            if use_split and mem.get("stable") is not None:
                # segment 2: head = system + L1 + pinned facts (stable across turns,
                # what a provider's prefix cache can hit); tail = per-turn material
                messages = [
                    {"role": "system", "content": sys_prompt},
                    {"role": "system", "content": mem["stable"]},
                    {"role": "user", "content": mem["volatile"] + "\n\n【问题】" + text},
                ]
                rec["prefix_hash"] = _prefix_hash(sys_prompt + mem["stable"])
                if os.environ.get("DBMT_TRACE"):
                    print("[prefix]", rec["prefix_hash"], "stable_tokens",
                          est_tokens_calibrated(mem["stable"], model))
            else:
                messages = [
                    {"role": "system", "content": sys_prompt},
                    {"role": "user", "content": memmod.memory_prompt(mem, text)},
                ]
            rec["mem_tokens"] = mem["tokens"]
            rec["mem_budget"] = mem["budget"]
            rec["mem_blocks"] = mem["blocks"]
            num_predict = self.num_predict or config.MAX_OUTPUT.get(cur)
            try:
                timeout = max(3, min(config.CHAT_DEADLINE, left))
                if self.fail_turns and rec["turn"] in self.fail_turns and not rec.get("_injected"):
                    # 故障注入按「会话回合」生效，而不是按客户端调用次数：FlakyClient
                    # 只包了 hard 档，而前 20 题全走 easy，注入从未真正触发过。
                    # 这里在每个指定回合的第一档失败一次，剩下的交给真实降级链。
                    rec["_injected"] = True
                    raise ClientError("injected 503")
                r = client.chat(messages, num_predict=num_predict,
                                timeout=timeout, deadline=timeout)
                if is_failure(r):
                    # an empty completion is an upstream failure, not an answer:
                    # degrading is correct, writing "" to L3 is not (P0-1)
                    raise ClientError("empty answer")
                answer = clean_answer((r["text"] or "").strip())
                rec.update(actual_tier=cur, latency=r["latency"],
                           prompt_tokens=r["prompt_tokens"], eval_tokens=r["eval_tokens"],
                           lane=r.get("lane") or getattr(client, "last_used", None) or "cloud")
                rec["model"] = getattr(client, "model", model)
                if config.ENABLE_VERACITY:
                    # Answer door: a number in the reply that appears in neither the
                    # recalled memory nor the question came from nowhere. We record
                    # it; re-asking is opt-in because it costs a second call.
                    # Ground against the prompt actually sent — recall() returns
                    # several shapes (split prefix, single block, auto), and reading
                    # dict keys instead of the messages missed the memory entirely.
                    mem_text = " ".join(
                        m["content"] for m in messages[1:]
                        if isinstance(m.get("content"), str))
                    ground = veracity.ground_answer(answer, mem_text, text)
                    if not ground["ok"]:
                        rec["ungrounded"] = ground["numbers"]
                        if os.environ.get("DBMT_TRACE"):
                            print("[trace] ungrounded numbers", ground["numbers"])
                if r.get("cache_hit_tokens") is not None:
                    # segment 2: only providers that report prefix-cache usage
                    rec["cache_hit_tokens"] = int(r.get("cache_hit_tokens") or 0)
                    rec["cache_miss_tokens"] = int(r.get("cache_miss_tokens") or 0)
                if r.get("finish_reason") == "length":
                    # cut at num_predict: the text is half an answer, so it may be
                    # shown but not written into facts (a half sentence became a
                    # fake fact before).
                    rec["truncated"] = True
                if cur != tier or r.get("degraded"):
                    rec["degraded"] = True
                    rec["degrade_reason"] = r.get("degrade_reason") or f"degraded to {cur}"
                # --- budget accounting (SPEC I1/I2/I9) -------------------
                fixed = est_tokens_calibrated(sys_prompt + "\n\n【问题】" + text, model)
                if r["prompt_tokens"]:
                    mem_real = max(0, r["prompt_tokens"] - fixed)
                    rec["mem_tokens_real"] = mem_real
                    rec["budget_violation"] = mem_real > config.MODE_BUDGET[m]
                    observe_tokens(model, r["prompt_tokens"],
                                   est_tokens(sys_prompt + "\n\n" + memmod.memory_prompt(mem, text)))
                cap = config.MAX_OUTPUT.get(cur, config.NUM_PREDICT)
                rec["output_violation"] = bool(r["eval_tokens"] and r["eval_tokens"] > cap)
                self.session_input += int(r["prompt_tokens"] or 0)
                self.session_output += int(r["eval_tokens"] or 0)
                break
            except Exception as e:
                # ClientError is the expected failure, but a proxy can still throw
                # something else (bad json, connection reset). Any exception must
                # degrade, not escape and lose the turn from metrics.
                if not isinstance(e, ClientError):
                    e = ClientError(f"{type(e).__name__}: {e}")
                tried.append({"tier": cur, "error": str(e)[:120]})
                rec["errors"].append(tried[-1])
                # SPEC §5.2: retry the same tier with backoff before degrading,
                # and a tier with nowhere to degrade to (easy) has only this path.
                # Without it one local Ollama hiccup failed the whole turn
                # (fault injection: 4/9 injected turns returned "服务暂时不可用").
                if config.DEGRADE.get(cur) is None and tries.get(cur, 0) < 2:
                    tries[cur] = tries.get(cur, 0) + 1
                    delay = config.RETRY_DELAYS[min(tries[cur] - 1, len(config.RETRY_DELAYS) - 1)]
                    time.sleep(delay)
                    continue
                cur = config.DEGRADE[cur]
                # Segment 6: a code task must not fall to the 1.5B — it cannot
                # read the stack trace and its answer looks plausible anyway.
                if (config.ENABLE_CODE_DEGRADE and _is_code_task(text)
                        and cur == "easy"):
                    tried.append({"tier": "easy", "error": "skipped: code task"})
                    cur = None
                answer = None

        if answer is None:
            rec["failed"] = True
            answer = "服务暂时不可用。"
        rec["answer"] = answer
        rec["tried"] = tried
        rec["session_input"] = self.session_input
        rec["session_output"] = self.session_output
        rec["ts"] = now()

        self._write_back(session, text, answer, rec)
        self._log(rec)
        return rec

    def _log(self, rec):
        with open(config.METRICS_PATH, "a", encoding="utf-8") as f:
            f.write(json.dumps({k: v for k, v in rec.items()}, ensure_ascii=False) + "\n")

    # -- memory write-back ---------------------------------------------------
    def _write_back(self, session, question, answer, rec):
        self.store.add_l3(now(), session, rec["turn"], "用户", question)
        # a failed turn must not enter the dialogue memory nor trigger extraction:
        # otherwise an outage becomes a permanent (wrong) memory (P2-15)
        if rec.get("failed") or not (answer or "").strip():
            return
        self.store.add_l3(now(), session, rec["turn"], "助手", answer)
        # a turn like "预算改成 15000 了" has no subject of its own: give the
        # extractor the last few turns so it can keep the same subject and
        # supersede the old value instead of storing an orphan fact.
        recent = self.store.recent_l3(session, limit=6)
        context = "\n".join(f"用户：{r[3]}" for r in recent[:-2] if r[2] == "用户")
        # only the user's own words are facts. Feeding the assistant's reply in
        # made the extractor write "助手确认数据库为 PostgreSQL 16" as a new fact —
        # the model's own guesses came back as memory (self-poisoning).
        payload = f"用户：{question}"

        if self.extract and not rec.get("truncated") and (
                rec.get("actual_tier") in ("normal", "hard") or _factful(question)):
            # Segment 4: extraction is the slow hop (cloud 8-25s, local 7B 60s+).
            # With the flag on it is queued and batched, so the turn returns as
            # soon as the answer is ready; L2 may be a few turns behind.
            if config.ENABLE_ASYNC_EXTRACT:
                self._enqueue_extract((session, rec["turn"], question, context,
                                       rec.get("scenario") or self.prof["id"]))
            else:
                try:
                    n, model = self._extract_one(session, rec["turn"], question, context,
                                                 scenario=rec.get("scenario") or self.prof["id"])
                    rec["facts_written"] = n
                    rec["extract_model"] = model
                except Exception as e:  # extraction is best-effort, never fails the turn
                    rec["extract_error"] = str(e)[:120]

        # L1 is the quality ceiling and it is quoted every turn: waiting for the
        # 5-turn cadence after a value change would keep the stale value in the
        # profile (seen live: L1 said 12000 while L2 had 15000). A supersede is
        # exactly the event that invalidates it, so refresh immediately as well.
        if rec["turn"] % (config.L1_REFRESH_INTERVAL if config.ENABLE_CACHE_PREFIX
                                    else config.L1_REFRESH_EVERY) == 0 or getattr(self, "last_superseded", 0):
            try:
                if config.L1_ASYNC:
                    self._start_l1_refresh()
                else:
                    self.refresh_profile(rec)
            except Exception as e:
                rec["l1_error"] = str(e)[:120]
            finally:
                # consume the trigger: a supersede that stays set would refresh L1
                # on every later turn (observed 27s/turn while the cloud L1 call
                # kept returning empty and fell back to the local 7B)
                self.last_superseded = 0

    # -- extraction (sync + segment-4 async batch) --------------------------
    def _extract_one(self, session, turn, question, context, scenario=None):
        """One turn's triples. Returns (facts_written, model_name)."""
        prof = scenmod.get(scenario) if scenario else self.prof
        template = prof["extract"]
        from clients import OllamaClient
        client = self.extractor()
        is_local = isinstance(client, OllamaClient) or \
            isinstance(getattr(client, "fallback", None), OllamaClient)
        tmo = config.EXTRACT_DEADLINE_LOCAL if is_local else config.EXTRACT_DEADLINE
        text = question
        if config.ENABLE_ASYNC_EXTRACT:
            text = truncate_calibrated(text, config.EXTRACT_MAX_TOKENS)
        r = client.chat(
            [{"role": "user", "content": prompts.render(
                template,
                context=context or "（无）",
                text=f"用户：{text}")}],
            json_mode=True, num_predict=config.EXTRACT_PREDICT,
            timeout=tmo, deadline=tmo,
        )
        local = (isinstance(client, AutoClient) and client.last_used == "local") \
            or getattr(client, "backend", "") == "ollama"
        facts = _parse_facts(r["text"])
        if not facts and config.EXTRACT_TIER != "easy" and config.LOCAL_EXTRACT_FALLBACK:
            # last resort: the 1.5B. Partial facts beat none, and the
            # low-confidence tag stops it from overwriting cloud facts.
            fb = self.easy_client()
            fallback = fb.chat(
                [{"role": "user", "content": prompts.render(
                    template,
                    context=context or "（无）",
                    text=f"用户：{text}")}],
                json_mode=True, num_predict=config.EXTRACT_PREDICT,
                timeout=config.EXTRACT_DEADLINE_LOCAL,
                deadline=config.EXTRACT_DEADLINE_LOCAL)
            facts = _parse_facts(fallback["text"])
            local = True
        n = self._store_facts(facts, session, turn, local, scenario=prof["id"],
                              evidence=question)
        return n, getattr(client, "model", "?")

    def _enqueue_extract(self, item):
        with self._ex_cv:
            self._ex_items.append(item)
            if self._ex_thread is None or not self._ex_thread.is_alive():
                self._ex_thread = threading.Thread(target=self._ex_worker, daemon=True)
                self._ex_thread.start()
            self._ex_cv.notify_all()

    def flush_extract(self, timeout=120):
        """Wait for queued extraction to finish (tests and offline scoring)."""
        import time as _t
        end = _t.time() + timeout
        with self._ex_cv:
            while self._ex_items or self._ex_busy:
                left = end - _t.time()
                if left <= 0:
                    return False
                self._ex_cv.wait(min(left, 0.5))
        return True

    def _ex_worker(self):
        while True:
            with self._ex_cv:
                while not self._ex_items:
                    self._ex_cv.wait(0.5)
                # Give back-to-back turns a moment to join the same batch: taking
                # the first item immediately produced one call per turn, which is
                # exactly what batching is meant to avoid.
                if len(self._ex_items) < config.EXTRACT_BATCH_TURNS:
                    self._ex_cv.wait(0.4)
                batch = self._ex_items[:config.EXTRACT_BATCH_TURNS]
                del self._ex_items[:len(batch)]
                self._ex_busy = True
            try:
                self._extract_batch(batch)
            except Exception as e:
                self._log({"kind": "extract_async", "ok": False, "error": str(e)[:160]})
            finally:
                with self._ex_cv:
                    self._ex_busy = False
                    self._ex_cv.notify_all()

    def _extract_batch(self, items):
        """One call for up to N turns; falls back to per-turn extraction."""
        from clients import OllamaClient
        client = self.extractor()
        is_local = isinstance(client, OllamaClient) or \
            isinstance(getattr(client, "fallback", None), OllamaClient)
        tmo = config.EXTRACT_DEADLINE_LOCAL if is_local else config.EXTRACT_DEADLINE
        blocks = []
        for i, it in enumerate(items, 1):
            blocks.append(f"[第{i}轮] 用户：{truncate_calibrated(it[2], config.EXTRACT_MAX_TOKENS)}")
        context = items[0][3] if items else ""
        prof = scenmod.get(items[0][4] if items and len(items[0]) > 4 else self.scenario)
        raw = client.chat(
            [{"role": "user", "content": prompts.render(
                prof["batch_extract"],
                context=context or "（无）",
                text="\n".join(blocks))}],
            json_mode=True, num_predict=config.EXTRACT_PREDICT,
            timeout=tmo, deadline=tmo)["text"]
        parsed = _parse_batch(raw)
        if not parsed:
            for it in items:
                try:
                    self._extract_one(it[0], it[1], it[2], it[3],
                                      scenario=it[4] if len(it) > 4 else None)
                except Exception:
                    pass
            return
        local = (isinstance(client, AutoClient) and client.last_used == "local") \
            or getattr(client, "backend", "") == "ollama"
        total = 0
        for idx, facts in parsed.items():
            if 1 <= idx <= len(items):
                it = items[idx - 1]
                s0, turn = it[0], it[1]
                total += self._store_facts(facts, s0, turn, local,
                                           scenario=it[4] if len(it) > 4 else None)
        self._log({"kind": "extract_async", "ok": True, "turns": len(items), "facts": total})

    def _resolve_subject(self, subject, predicate, generic=None):
        generic = generic or GENERIC_SUBJECTS
        """A small model likes to write subject='用户'. If exactly one known entity
        already owns this predicate, that entity is what the sentence is about.

        Two candidates means genuine ambiguity (two projects with a budget) — keep
        the generic subject, which then cannot supersede anything.
        """
        s = (subject or "").strip()
        if s not in generic or not predicate:
            return s
        key = _pred_key(predicate)
        rows = self.store.db.execute(
            "SELECT subject, predicate FROM facts WHERE status='active'"
            " AND subject<>'' ORDER BY id DESC LIMIT 2000").fetchall()
        subs = {r[0] for r in rows
                if r[0] and r[0] not in generic and _pred_key(r[1]) == key}
        return s if len(subs) != 1 else subs.pop()

    def _store_facts(self, facts, session, turn, local=False, scenario=None, evidence=""):
        """Insert facts, dedupe near-duplicates, supersede outdated values.

        One transaction for the whole batch: a half-applied batch (new fact
        inserted, old fact not yet superseded) leaves two active truths.
        """
        prof = scenmod.get(scenario) if scenario else self.prof
        si = prof["id"]
        generic = prof["generic_subjects"]
        facts = _collapse_batch(facts)
        written = 0
        self.last_superseded = 0
        # a local 1.5B extraction is a guess, not a user statement: tag it so the
        # store can refuse to let it overwrite a high-confidence cloud fact (P1-8)
        source = "local" if local else "user"
        confidence = 0.55 if local else 0.85
        try:
            for f in facts:
                text = " ".join((f.get("text") or "").split())
                if len(text) < 4:
                    continue
                kind = scenmod.normalize_kind(prof, f.get("kind"))
                hedged = 0
                if config.ENABLE_VERACITY and evidence:
                    gate = veracity.check_fact(text, evidence, kind)
                    if not gate["ok"]:
                        # a number that the user never said is an invention, not a memory
                        self.veracity_dropped = getattr(self, "veracity_dropped", 0) + 1
                        if os.environ.get("DBMT_TRACE"):
                            print("[trace] dropped %r (%s)" % (text, gate["reason"]))
                        continue
                    hedged = 1 if gate["hedged"] else 0
                importance = float(f.get("importance") or 0.5)
                # a decision without its reason is not reusable knowledge: keep the
                # reason inside the sentence so one line still answers "why"
                reason = " ".join((f.get("reason") or "").split())
                if reason and reason not in text:
                    text = f"{text}（理由：{reason}）"
                vec = embed.embed_one(text, "doc") if embed.enabled() else None
                subject = f.get("subject") or ""
                predicate = f.get("predicate") or ""
                obj = f.get("object") or ""
                if subject.strip() == "助手":
                    continue          # defensive: the assistant is never a source of facts
                if not obj.strip():
                    # the value is what makes a fact; without it the row would be a
                    # second active truth for a slot that already has one, and the
                    # recency score would put the empty one first in L2
                    if subject and predicate and self.store.slot_occupied(subject, predicate):
                        continue
                if confidence < 0.6 and subject and predicate \
                        and self.store.slot_occupied(subject, predicate, obj, min_confidence=0.8):
                    # a 1.5B guess must not sit next to a confident cloud fact in
                    # the same slot: both are injected and the guess can win
                    continue
                subject = self._resolve_subject(subject, predicate, generic)
                dup, _how = self.store.find_duplicate(
                    text, vec, kind, subject=subject, predicate=predicate, obj=obj,
                    scenario=si)
                if os.environ.get("DBMT_TRACE"):
                    olds = self.store.find_conflict(subject, predicate, obj, kind=kind,
                                                    importance=importance,
                                                    confidence=confidence, scenario=si)
                    print("[trace] %r/%r=%r dup=%s olds=%s" % (subject, predicate, obj, dup, olds))
                if dup:
                    # same meaning: refresh, don't duplicate
                    self.store.db.execute(
                        "UPDATE facts SET ts=?, importance=MAX(importance, ?) WHERE id=?",
                        (now(), importance, dup))
                    continue
                # same slot but different value -> supersede the old one
                olds = self.store.find_conflict(subject, predicate, obj, kind=kind,
                                                importance=importance,
                                                confidence=confidence, scenario=si)
                new_id = self.store.add_fact(
                    ts=now(), text=text, topic=subject[:40], subject=subject,
                    predicate=predicate, obj=obj, kind=kind, session=session,
                    turn=turn, importance=importance, confidence=confidence,
                    source=source, vec=vec, commit=False, scenario=si,
                    evidence=evidence, hedged=hedged,
                )
                for old_id in olds:
                    self.store.supersede(old_id, new_id, commit=False)
                    self.last_superseded += 1
                written += 1
            self.store.db.commit()
        except Exception:
            self.store.db.rollback()
            raise
        return written

    def _profile_prompt(self):
        """L1 is the *user* profile, not a second fact table.

        Earlier it took the 24 highest-importance facts, project facts included,
        and the block then carried "Aurora 告警走企业微信" into questions about
        Orion: the 1.5B treats a conflicting L1 line as "记忆里没有" (verified
        2026-11-07: removing L1 turned a denial into the correct answer). Only
        user-level rows (generic subject, or a preference) belong here.
        """
        prof = self.prof
        old = self.store.get_l1()
        l1_subjects = prof["l1_subjects"]
        facts = [f for f in self.store.active_facts(limit=None, scenario=prof["id"])
                 if (f["subject"] or "").strip() in l1_subjects
                 or f["kind"] == "pref"]
        # importance first: the newest 24 facts are usually one topic's chatter
        facts = sorted(facts, key=lambda f: (-f["importance"], f["id"]))[:24]
        if not facts:
            return old, None
        listing = "\n".join(f"- {f['text']}" for f in facts)
        return old, [{"role": "user", "content": prompts.render(
            prompts.L1_PROFILE, old=old or "（无）", facts=listing)}]

    def refresh_profile(self, rec=None):
        """L1 is the quality ceiling: regenerate it, hard lane first (P1-5).

        The hard (reasoning) lane intermittently returns an empty completion, so
        falling back to normal and then to the local 7B is what keeps the profile
        from silently staying empty. The old text is kept unless a rewrite is
        substantive (P1-9).
        """
        old, messages = self._profile_prompt()
        if messages is None:
            if rec is not None:
                rec["l1_error"] = "no user-level facts"
            return old
        errors = []
        for tier in ("hard", "normal"):
            try:
                r = self.client(tier).chat(
                    messages, num_predict=config.L1_PREDICT,
                    timeout=config.L1_DEADLINE, deadline=config.L1_DEADLINE)
                text = (r["text"] or "").strip()
                if _profile_ok(text):
                    self.store.set_l1(_trim_lines(text, 400), now())
                    if rec is not None:
                        rec["l1_refreshed"] = len(text)
                        rec["l1_tier"] = tier
                    return text
                errors.append(f"{tier}: short ({len(text)})")
            except Exception as e:
                errors.append(f"{tier}: {str(e)[:60]}")
        try:
            r = self.local7b_client().chat(
                messages, num_predict=config.L1_PREDICT,
                timeout=config.EXTRACT_DEADLINE_LOCAL,
                deadline=config.EXTRACT_DEADLINE_LOCAL)
            text = (r["text"] or "").strip()
            if _profile_ok(text):
                self.store.set_l1(_trim_lines(text, 400), now())
                if rec is not None:
                    rec["l1_refreshed"] = len(text)
                    rec["l1_tier"] = "local7b"
                return text
            errors.append(f"local7b: short ({len(text)})")
        except Exception as e:
            errors.append(f"local7b: {str(e)[:60]}")
        if rec is not None:
            rec["l1_error"] = "; ".join(errors)[:160]
        return old

    def _start_l1_refresh(self):
        """Run the profile rewrite on a daemon thread so a slow/failing L1 lane
        never blocks the answer (it used to add ~40 s to every fifth turn)."""
        with self._l1_lock:
            if self._l1_thread is not None and self._l1_thread.is_alive():
                return
            t = threading.Thread(target=self._l1_worker, name="l1-refresh", daemon=True)
            self._l1_thread = t
            t.start()

    def _l1_worker(self):
        try:
            from store import Store
            tmp = Agent(Store(), extract=False)
            tmp.refresh_profile()
            self._log({"kind": "l1_refresh", "ok": True, "ts": now()})
        except Exception as e:          # never let a background rewrite crash the app
            try:
                self._log({"kind": "l1_refresh", "ok": False,
                           "error": str(e)[:160], "ts": now()})
            except Exception:
                pass


def _parse_facts(raw):
    """Tolerant parse of the triples JSON (models love markdown fences)."""
    import re as _re
    t = (raw or "").strip()
    t = _re.sub(r"^```(?:json)?|```$", "", t, flags=_re.M).strip()
    data = None
    for pat in (r"\{.*\}", r"\[.*\]"):
        m = _re.search(pat, t, _re.S)   # greedy on purpose here, then json validates
        if m:
            try:
                data = json.loads(m.group(0))
                break
            except Exception:
                continue
    if data is None:
        return []
    if isinstance(data, list):
        items = data
    else:
        items = data.get("facts") or data.get("memories") or []
    out = []
    for f in items:
        if isinstance(f, str):
            out.append({"text": f})
        elif isinstance(f, dict) and f.get("text"):
            out.append(f)
    return out[:6]


def _parse_batch(raw):
    """Parse the batch array into {turn_index: facts}; empty dict on failure."""
    import re as _re
    t = (raw or "").strip()
    if t.startswith("```"):
        t = _re.sub(r"^```[a-zA-Z]*", "", t).rstrip("`").strip()
    try:
        data = json.loads(t)
    except Exception:
        return {}
    if not isinstance(data, list):
        return {}
    out = {}
    for el in data:
        if not isinstance(el, dict):
            continue
        try:
            idx = int(el.get("turn"))
        except Exception:
            continue
        facts = el.get("facts") or []
        if isinstance(facts, list):
            out[idx] = [f for f in facts if isinstance(f, dict)]
    return out

