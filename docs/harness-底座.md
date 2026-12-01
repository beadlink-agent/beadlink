# 珠联 · Harness 底座设计（2026-12-01 初稿）

一句话：**底座不管智能，只管四件事——消息、占用、进度、日志。** agent 进来只做一件事：读一条消息，交回几条消息。

## 一、它和别的关系

```
界面 / 用户说话
   ↓
编排层（主 Bot：拆活、派活、验收）
   ↓
底座（本文）：消息 · 占用 · 进度 · 日志
   ↓                    ↘
工具层（读写文件、跑命令）   记忆层（已跑起来，8890）
   ↓
模型（可换，只提供推理）
```

底座不调用工具、不调模型、不做判断。它只保证：**消息不丢、资源不撞、进度能接、历史不能改。**

## 二、四张表（sqlite，一个文件）

```sql
-- 1 消息：谁发给谁，到哪一步了
create table msg(
  id integer primary key autoincrement,
  ts text not null,          -- 创建时间
  sender text not null,      -- 谁发的（agent 名 / user / system）
  target text not null,      -- 发给谁
  task_id text,              -- 属于哪个任务
  kind text not null,        -- ask / report / notice / cancel
  body text not null,        -- 内容（JSON 字符串）
  status text not null,      -- pending / inflight / done / failed
  attempts integer default 0,
  claimed_at text, done_at text
);

-- 2 占用：谁占着什么，到点自动失效
create table lease(
  resource text primary key, -- 仓库路径 / 服务名 / 端口
  owner text not null,
  since text not null,
  expires_at text not null,  -- 过期即失效，进程崩了也不会永远占着
  note text
);

-- 3 进度：任务走到第几步
create table step(
  id integer primary key autoincrement,
  task_id text not null,
  name text not null,        -- 有名字的步骤，汇报按这个名字说
  seq integer not null,
  status text not null,      -- pending / running / done / failed
  started_at text, ended_at text,
  evidence text,             -- 证据：文件:行号、提交号、命令输出摘要
  error text,
  unique(task_id, seq)
);

-- 4 日志：只许追加，不许改
create table event(
  id integer primary key autoincrement,
  ts text not null,
  task_id text, agent text,
  kind text not null,        -- model_call / tool_call / decision / error
  payload text not null      -- 模型看到了什么、工具返回了什么
);
-- 用触发器把改和删堵死
create trigger event_no_update before update on event
begin select raise(abort, 'event is append-only'); end;
create trigger event_no_delete before delete on event
begin select raise(abort, 'event is append-only'); end;
```

## 三、主循环

```
loop:
  msg = 取一条 status=pending 的消息（按 ts 先进先出）
  把它标成 inflight，attempts+1
  如果消息要动资源：
      能拿到 lease（或已有未过期） → 继续
      拿不到                       → 放回 pending，退避重试
  调用 agent.handle(msg, ctx)          ← 只在这一步发生"智能"
  拿回 n 条消息 → 全部插入 msg（pending）
  写 step（这一步叫什么、状态、证据）
  把本条标 done
  期间所有模型与工具调用写进 event
```

**崩溃恢复**：进程重启后，把这些收拾干净再进循环——
- `inflight` 超过 N 分钟的消息 → 退回 `pending`（没做完，重做）
- 过期的 lease 直接不管（查询时按 `expires_at > now` 过滤）
- `running` 的 step → 标记 `failed` 并写一条 event，汇报时说清"上次断在这一步"

## 四、agent 的接口（唯一约定）

```
handle(msg, ctx) -> [msg, ...]
```

- `msg`：一条消息（sender、body、task_id）。
- `ctx` 只给四样东西：`ctx.model(prompt) -> text`、`ctx.tool(name, args) -> result`、`ctx.memory(query) -> facts`、`ctx.lease(resource, minutes)`。
- **agent 不许自己开线程、不许自己发网络请求、不许读写 sqlite。** 这些都由底座代做，并在 event 里留痕。

## 五、为什么不用消息队列 / 事件总线 / Actor 框架

我们最多同时十来个 agent，sqlite 一次查几千行是毫秒级。上 Kafka/Redis 的代价是：多一个要装的组件、多一处会挂的地方、多一套要学的东西——**跟"一条命令装好"直接冲突**。真扛不住再换，那时候也知道瓶颈在哪。

## 六、验收（两条，都要真跑）

1. **互通**：起底座，两个 echo agent 互发五条消息，四张表里都能查到；`event` 表里 UPDATE 一条要报错。
2. **续跑**：跑一个三步任务，在第二步中间 kill 掉底座再起来——`inflight` 被退回重做、`running` 的 step 被标失败、从第二步接着走，**第一步不重做、消息不重复投递**。

## 七、借鉴与出处

- **agent 与运行时分离**：AutoGen 官方文档把 core（事件驱动原语）与 agentchat（写 agent 的地方）分开。见 [AutoGen · Agent and Agent Runtime](https://microsoft.github.io/autogen/stable/user-guide/core-user-guide/framework/agent-and-agent-runtime.html)
- **Router + 并行 Worker + 只追加日志**：DeepSeek 的 super-agent 研究原型，一个常驻路由收消息派活、多个上下文隔离的 worker 执行，会话日志只发不收。仓库 [deepseek-ai/dsh-superagent-prototype](https://github.com/deepseek-ai/dsh-superagent-prototype)（MIT，官方注明是研究原型）。按我们的规矩只读说明、不 clone 不跑。

## 八、明确不做

- 不做可视化编排器（画布）。
- 不做多租户与权限体系（单机单人）。
- 不做消息持久化到外部数据库（sqlite 够）。
- 不在底座里放任何"判断"——拆活、验收、裁决全是主 Bot 的事。
