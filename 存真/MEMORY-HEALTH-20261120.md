# 记忆库体检（2026-11-20 00:35）

## 一、库本身没坏

| 检查 | 结果 |
| --- | --- |
| 服务 | `http://127.0.0.1:8890` 在线，`/api/stats` 正常 |
| `memory.db` | 0.52 MB，`pragma integrity_check` = **ok** |
| 神经元 | 456 条（constraint 76 / decision 57 / fact 289 / pref 34） |
| 突触 / 聚类 | 337 条 / 137 个 |
| 衰减 | fresh 456 / fading 0 / faded 0，均值 0.93 |
| 写入队列 | 0（空闲） |
| 最近写入 | 2026-11-19 23:36，`qwen-flash` 抽出 6 条事实，成功 |
| 覆盖 | superseded 18 条（旧值仍在，可查） |

结论：**存储与写入都健康**，你感觉到的「不对劲」来自下面三件事。

## 二、三个真实原因

### 1. 自动召回每个会话只注入一次（代码级）

`C:\Users\xiaoa\.dsh\profiles\desktop\node_modules\dsh-memory\recall.js`

- 默认 `mode: 'session'`；`:136` `if (mode === 'session' && st.injected) return decision`。
- 也就是说：**只有会话第一轮**会把记忆块塞进上下文，后面几十轮都不再注入。
- 后果：你中途告诉我的规则（多方评审、不用免费子代理、骨架自己写…），即便已经存进库，也不会自动出现在我眼前，只能靠我主动 `mem_recall`。这就是「我说过好几遍」的直接原因。
- 修法：`mode: 'turn'`（每轮注入，相同问题不重复），代价是每轮多几百 token；或者保持 session，但由我在开工前固定先查一次。

### 2. 语义召回大面积失效

- `facts` 共 474 条，**427 条 `embedding` 是 NULL**（只有 47 条老数据有向量）。
- 原因：向量模型 `nomic-embed-text` 不在 Ollama 里（现在只剩 `lfm3:latest`），`neurons\brain.py:28` 的 `EMBED_MODEL` 默认就是它。
- 后果：0.55 的余弦权重对新记忆恒为 0，只剩词法 + 图召回；换个说法就找不到。
- 修法：`ollama pull nomic-embed-text` → 跑 `brain.py reembed`（有现成命令，会一并重建语义边）。

### 3. 重复与同义条目

- 完全相同的 `text` 有 **10 组**重复。
- 同一条规则散成多条，例：多方评审 = id 30、283、491（措辞不同、都 active）。
- 后果：占召回预算、互相稀释，还可能新旧矛盾同时被注入。
- 修法：按 `(subject,predicate)` 归并同义项，保留最新一条、其余标 superseded（**不物理删除**）。

## 三、明天要动的话，按这个顺序

1. `ollama pull nomic-embed-text` → 补 427 条向量 → 复跑 `mem_eval` 看 strict/loose 是否回升。
2. 合并重复（10 组完全重复 + 同槽同义），先备份 `memory.db`。
3. 决定召回频率：`session` 还是 `turn`（我倾向 `turn`，代价可测）。
4. 顺带把 `DB-SCHEMA-V3.md` 里那三条结构问题（时间戳混格式、槽位唯一性无约束、N+1 取数）一起做掉。

## 四、这次体检用到的一次性脚本

`rustcraft\tools\mem_stat.py`、`mem_stat2.py`、`dbmt_stat.py`、`dbmt_stat2.py`、`dbmt_stat3.py`（只读，可删）。

## 修复记录（2026-11-20 00:30–00:46，已实测）

三件事都动了，都有实测证据。

1) 向量回来了（换轨到云端）
- 根因不是「模型没装」，是 `dbmt` 这条后端要求 ollama 出向量，模型缺失->每次 60 秒冷却->写入时全部 None。
- 本机 ollama 只有 `lfm3:latest`，`ollama pull nomic-embed-text` 实测卡死在 85 KB/s（ETA 42 分钟），已放弃。
- 改为阿里百炼 OpenAI 兼容 `/embeddings`：`text-embedding-v4`，1024 维，单次 0.55 秒。
- 改动：`dbmt\embed.py` 加云通道（`DBMT_EMBED_PROVIDER=dashscope` 走云端，否则仍走 ollama）；`neurons\start.ps1` 启动前注入这四个环境变量（key 从 `C:\Users\xiaoa\.dsh\qwen-key.txt` 读）。
- 新写 `neurons\reembed.py`（只补 `embedding IS NULL` 的行，可 `--dry-run`）。
- 结果：`facts` 403 行、`l3` 246 行全部补上，0 失败；剩余 24 条 NULL 都是 superseded 老行（按设计不补）。

2) 重复项清了
- `POST /api/consolidate`：`superseded_duplicates: 9`，active 456 -> 447，superseded 18 -> 27，完全重复分组 0。

3) 新写入自带向量（端到端通）
- `/api/learn` 一条事实 -> `qwen-flash` 抽 5 条 -> 新行 embedding 各 4096 B（1024 x f32）。
- 语义召回实测：问「写代码评审找谁看」，召回到「多方评审必须用会写代码的模型、禁免费池子代理」与「任何项目大版本必须多方评审」；纯词法时这两条抓不到。

## 还没生效的一件

`mode: session` -> `turn` 已写进 profile 的 `cordis.patch.yml`（条目 `include:dsh-memory-recall`），**但要重启 DSH 才生效**——插件配置只在启动时读。想立刻试可以中途重启一次；不重启就还是每会话首轮注入一次。

## 2026-11-20 14:20 召回速度与质量（第二轮，已上线）

**结果**：`/api/recall` 1152 ms → 新问句 70–170 ms、同一问句 20–50 ms；质量从 5/6 升到 8/8（同一组中文探针）。

**三处真因**
1. `neurons\dbmt_backend.py` 的 `_fact_row(fid)` 每取一条命中都调 `store.active_facts()`，等于整库重读一遍；一次召回读 24 遍。改：`store.facts_by_ids()` 一次 `WHERE id IN (...)`，recall 里先批量取齐再组装。
2. 每条 active 的向量逐条 `embed.unpack`（一次召回 1.4 万次 `array.tolist`）。改：`store._vec_cache` 按 id 缓存解包结果，`_fill_vecs()` 批量补缺；向量列也不再一起 SELECT（行变小很多）。
3. 向量模型：`nomic-embed-text`(768) 的中文相似度是 0.54–0.63 的平带，绝对值和区分度都不够。改：本机 `bge-m3`(1024)，中文明显更准，单次 60 ms。

**另加**：`dbmt\memory.py` 的 `l2_block` 对同一次召回的余弦做 min-max 归一化（nomic 平带时权重 0.5 的 cos 项会把词法命中压死：「我用的是什么笔记本」里 ThinkPad 那条曾经排到第 71 名）。

**开关**：`neurons\start.ps1` 里 `DBMT_EMBED_PROVIDER=ollama`、`DBMT_EMBED_MODEL=bge-m3`；换模型或换云端后必须跑 `reembed.py --fix-dims` 重算全库向量（维数会变，不重算就是一整库 0 相似度）。

**已知剩项**：`store.active_facts()` 每次召回仍要读 400 行（现在总耗时里的大头）；要再快就给它加「写入即失效」的缓存，但得保证 learn/supersede 后一定清。

## 2026-11-20 14:33 active_facts 缓存（第三轮）

`store.active_facts()` 结果按 `(scenario, limit)` 缓存，写入（`add_fact` / `supersede`）整份作废；
`reinforce` 只就地补 `reps`/`last_seen`，不整份作废——否则每轮复习都让缓存失效，等于没有缓存。

实测：冷加载 19 ms、命中 0.00 ms；`/api/recall` 首问 130 ms 左右（含 60 ms 向量）、同句复问 **2–47 ms**；
写入后新事实立刻可召回（47 ms 一次查询），说明失效链路是通的。

## 2026-11-20 14:40 回归闸门 + 同实体去冗余（第四轮，20/20）

**先证伪一条自编的优化**：`l3` 305 行正文合计 30,579 字节，zlib 之后 54,395 字节（只省 6%），
而整库 7.32 MB 里 2.44 MB 是 facts 向量、1.19 MB 是 l3 向量 —— 「L3 拆表 + lzma」不值当，放弃。

**回归闸门** `tools/mem_regress.py`：20 道中文题，每题 `must` 全中或 `any_of` 命中一个，
只比对 `/api/recall` 的正文；`--json` 追加到 `neurons/data/regress-history.jsonl`；
低于 18/20 退出码 1。改记忆代码后跑一遍即可，不用再靠人肉问。

**发现并修的三处**
1. `memory.py:_scope_to_entity` 原来把「subject 不是问句所指实体」的事实整批丢掉，
   连 `subject="用户操作"` 这种全局规矩也被误伤 → 改成只丢「属于另一个明确实体」的。
2. `scenario.py` GENERAL 增加规则型问句的 kind 提升（`要做什么/动手前/必须先/允许/规定…`
   → `constraint`/`pref` +0.08）。
3. **同实体去冗余**（`memory.py:l2_block` + `config.SAME_ENTITY_PENALTY=0.05`）：
   原来按分数平铺，一个主语的事实能把 340 token 的紧凑预算吃满（问「动手改 RustCraft
   之前要做什么」，前 9 条全是 RustCraft 方向，「动手前先快照」排第 11 被截）。
   改成贪心挑选时对同 `_core(subject)` 每多一条扣 0.05 —— 标准 MMR 思路，不动打分语义。

**结果**：`mem_regress.py` **20/20、p50 115 ms**（改前 19/20、p50 96 ms；多出的 ~20 ms
来自贪心重排，换来那条规矩进榜）。`/api/recall` 典型 7–79 ms、同句复问 20 ms；
`/api/stats` neurons 589 / synapses 422 / clusters 202 / superseded 35 / queue 0。

## 2026-11-20 14:55 Wiki 式页面层：试过一版，判定不值得（23/25）

**问题**：主人问「Wiki 库是不是效果更好」。先用 25 道题量（原 20 + 5 道流程题）。

**结论：事实题全过（21/21），流程题 3/5 答不成句子。**
流程题答案本来就散在多条事实里（「大肥鱼发布新版本要走哪几步」= build → put jar.new → mv →
/api/restart → 轮询 /api/stats），排序只能挑「哪几条最像问句」，给不出顺序与完整。

**试过并否掉的做法（代码保留、默认关）**：`memory.topic_block()` 按 `_core(subject)` 把事实按
时间凑成「主题步骤」，流程问句额外给 220 token（不占 L2 预算），最多两簇；`config.TOPIC_ENABLED`
默认 0。实测：开与不开都 23/25，p50 117 → 131 ms，**没换到分**。原因：步骤分散在
「大肥鱼部署流程」「大肥鱼」「大肥鱼插件」几个 subject，按前缀聚类会挑错页（挑中"大肥鱼插件好
久没更新"那簇）。

**真正修好的一条（已上线）**：`_scope_to_entity` 原把「subject ≠ 问句实体」的全丢，把
`#664「更换向量模型后必须运行 reembed.py --fix-dims」`（subject=换模型后操作，只出现一次）
当成另一个项目屏蔽了——它余弦 0.76、字面 0.40，本该第一。改成只有出现 ≥3 次的 subject 才算
「另一个实体」（`config.ENTITY_MIN_FACTS=3`）→ 23/25。

**剩下 2 道流程题要过，得让「页面」成为一等物件**（按主题生成、带来源 id、独立预算），
而不是继续调排序权重。
