# 璧合 · 前端

放**看得见的东西**：界面、绘制、交互。现在**未拆**——所有源码仍在 `../src/` 里，因为是把一个 Rust crate 的模块硬按目录重排，模块路径一改就要动全部 use 路径，风险大于收益；等下一次真正重构界面时再拆。

归类（将来拆的时候照这张表走）：

| 文件 | 层 |
|---|---|
| update_bottom.rs / update_editor.rs / update_overlays.rs / update_side.rs / update_status.rs / update_topbar.rs / update_tree.rs | 前端（绘制与交互） |
| ui_widgets.rs / theme.rs / panel.rs / icon64.rgba | 前端（控件、主题、资源） |
| diff.rs / outline.rs | 前端（展示） |

判据：`cargo build --release` 过、62 项测试全绿（拆分前后都同一套）。