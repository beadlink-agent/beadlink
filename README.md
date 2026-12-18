# 珠联璧合 · BeadLink

**中文**：珠联璧合是一个仓库里的两个产品——**珠联**（Agent 框架：界面 ＋ 内核，内核含记忆层、工具层、编排层、harness 底座）与**璧合**（人和 AI 共用的 IDE）。

**English**: BeadLink is two products in one repository — **BeadLink** (an agent framework: UI + kernel with memory, tools, orchestration and a harness base) and **Bihe** (an IDE shared by humans and AI).

- 架构图 · Architecture: https://xiaoao214.online/architecture.html
- 个人网站 · Website: https://xiaoao214.online/

## 目录 · Layout

| 路径 | 说明 |
| --- | --- |
| `珠联/界面/` | 珠联的桌面界面（占位，未开始） |
| `珠联/内核/记忆层/` | 记忆层三库：`存真/`（事实，服务 8890）、`炼真/`（想法）、`据实/`（知识库） |
| `珠联/内核/harness/抽屉/` | 抽屉：对话产物库，只追加不改写、带出处（设计占位，未做；不属于记忆/工具/编排层的归 harness） |
| `珠联/内核/harness/上下文管理/` | 上下文管理：会话内带什么、压掉什么，不属于记忆层（设计占位，未做） |
| `珠联/内核/工具层/` | 工具层（目前只有方案） |
| `珠联/内核/编排层/` | 编排层（未开始）；`工作记忆卡/` 放六栏卡片（活编号/目标/做到哪步/卡在哪/产物/收尾，设计占位） |
| `珠联/内核/harness/` | harness 底座：消息、占用、进度、日志（设计） |
| `璧合/` | 璧合 IDE（Rust + egui）：前端 / 后端目录已建，源码未拆 |
| `docs/` | 设计文档与架构图 |

License: see [LICENSE](LICENSE).