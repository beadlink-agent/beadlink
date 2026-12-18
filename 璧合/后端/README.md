# 璧合 · 后端

放**逻辑**：文件、编辑、命令、AI、模型。现在**未拆**——源码仍在 `../src/`（同一个 Rust crate，理由见 `../前端/README.md`）。

归类（将来拆的时候照这张表走）：

| 文件 | 层 |
|---|---|
| app_main.rs / app_state.rs / app_nav.rs | 后端（应用骨架） |
| app_files.rs / app_fs_ops.rs / app_git.rs / file_ops.rs / project_ops.rs | 后端（文件与项目） |
| app_cmd.rs / text_edit.rs / editor_metrics.rs / doc.rs | 后端（命令、编辑、文档） |
| ai.rs / ai_panel.rs / app_ai.rs / secret.rs | 后端（AI 与凭据） |
| main.rs / tests.rs | 入口与测试 |