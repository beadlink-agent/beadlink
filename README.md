# 据实（knowledge-base）

**这是什么**：一个只收「世界怎么说」的知识库，和「我们怎么回事」的存真分开存。每条断言必须能追回原文的哪一页哪一段。
**现在到哪一步**：第一版只做「能写、能查、能拒收」。检索、弃答、向量、界面都还没做。
**设计**：`C:\Users\xiaoa\DeepSeek Bot\docs\knowledge-base-design-20261211.md`

## 模块分工（不看代码也懂它怎么转）

| 文件 | 干什么 |
|---|---|
| `kb/schema.sql` | 建表。`claims` 一张表，五条必填字段（文献标识、定位、原文引用、采集日期、核对状态）+ 断言指纹 |
| `kb/validate.py` | **唯一的写入口规则**：五个必填、引文 ≤ 400 字、核对状态必须带痕迹、同一段引文不许撑两个结论 |
| `kb/store.py` | 建库、写入、按 id 读回、计数。写入前先问 `validate.py` |
| `kb/api.py` | 把校验结果翻成 HTTP 语义（201 / 400 / 404），自身不含任何规则 |
| `kb/import_cli.py` | 导入口：读一个 JSON 文件，逐条写；一条不合格不影响其它条 |
| `tests/test_gates.py` | 三条拒收 + 一条放行 + API 层不抛栈，共 8 个用例 |

主流程只有一句：**任何写入 → `validate_claim()` 判 → 合格进库、不合格给人话原因**。
三处入口（库层、HTTP 接口、导入脚本）走的都是同一个 `validate_claim()`，
因为 2026-12-09 出过一个事故：只在库层拦，异步入口绕过去，错数据悄悄进了库。

## 怎么跑

```powershell
$py = "C:\Users\xiaoa\.dsh\dsh-runtimes\dsh-primary-runtime\dependencies\python\python.exe"
& $py -m unittest discover -s tests -v          # 8 个用例
& $py -m kb.import_cli claims.json              # 导一条或一批
```

数据库文件路径由调用方给（`init_db(path)`），仓库里不放库文件。

## 三条拒收（判据写在测试里，不在文档里）

1. 缺 `ref_id`（或另外四个必填之一）→ 拒绝，且库里行数不变；
2. `quote` 超过 400 字 → 拒绝，并报出「超出多少字符」，让人自己决定拆哪句；
3. 同一段引文被写成两条不同结论 → 拒绝（一段引文撑不起两个结论）。

另有一条防自证：`check_state` 说「已核对」必须带痕迹 `状态@日期#原文哈希`，
原文一改，痕迹就对不上——防止没核也写「已核对」。
