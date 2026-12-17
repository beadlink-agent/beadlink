//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 底部面板：问题清单、git 改动面板、运行面板、查找、全项目搜索。不借用外层任何局部量。
    pub(crate) fn draw_bottom_panels(&mut self, ctx: &egui::Context) {
        if self.bottom == Some(BottomView::Problems) {
            let mut jump: Option<usize> = None;
            egui::TopBottomPanel::bottom(BottomView::Problems.panel_id())
                .resizable(BottomView::Problems.resizable())
                .default_height(BottomView::Problems.default_height())
                .show(ctx, |ui| {
                    if let Some(act) = bottom_tab_row(ui, BottomView::Problems) {
                        self.bottom = act;
                    }
                    let head = if !self.check.ran {
                        "未执行检查"
                    } else if self.check.ok {
                        "检查通过"
                    } else {
                        "检查未通过"
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(head).strong());
                        ui.label(egui::RichText::new(&self.check.cmd).weak().small());
                        if !self.check.items.is_empty() {
                            ui.label(
                                egui::RichText::new(format!("{} 处，点一行跳过去", self.check.items.len()))
                                    .weak()
                                    .small(),
                            );
                        }
                    });
                    if !self.check.items.is_empty() {
                        egui::ScrollArea::vertical().max_height(96.0).show(ui, |ui| {
                            for (line, msg) in &self.check.items {
                                let label = if msg.is_empty() {
                                    format!("第 {line} 行")
                                } else {
                                    format!("第 {line} 行 · {msg}")
                                };
                                if ui
                                    .selectable_label(false, egui::RichText::new(label).small())
                                    .clicked()
                                {
                                    jump = Some(*line);
                                }
                            }
                        });
                    }
                    egui::CollapsingHeader::new("原始输出")
                        .id_source("check_raw")
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&self.check.output).monospace().small(),
                                );
                            });
                        });
                });
            if let Some(line) = jump {
                self.jump_to_line(ctx, line);
            }
        }

        // git 面板：左边改动清单，右边这份文件的 diff
        if self.git_panel {
            let mut open_path: Option<String> = None;
            let mut close_panel = false;
                            egui::TopBottomPanel::bottom("gitpane")
                    .frame(
                        egui::Frame::side_top_panel(&ctx.style())
                            .inner_margin(egui::Margin::same(13.0)),
                    )
                .resizable(true)
                // 默认高度取窗口的 38.2%，跟横向那把尺子同一比例
                .default_height(ctx.screen_rect().height() * 0.382)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("git · {}", self.git.branch)).strong());
                        ui.label(
                            egui::RichText::new(format!("{} 处改动", self.git.files.len()))
                                .weak()
                                .small(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("关闭").clicked() {
                                close_panel = true;
                            }
                        });
                    });
                    ui.separator();
                    // 按 1.618 切：diff 是主区 61.8%，改动清单是辅助区 38.2%。
                    // 之前两栏五五分，两边都不够用——清单里的路径被截，diff 又太窄。
                    const SIDE: f32 = 0.382;
                    let total_w = ui.available_width();
                    let total_h = ui.available_height();
                    let side_w = (total_w * SIDE).max(160.0);
                    ui.horizontal_top(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(side_w, total_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                // 撑住 38.2% 那一栏：按钮文字短，不设下限这栏会缩到内容宽度
                                ui.set_min_width(side_w - 12.0);
                                egui::ScrollArea::vertical()
                                    .id_source("gitfiles")
                                    .show(ui, |ui| {
                                        if self.git.files.is_empty() {
                                            ui.label(
                                                egui::RichText::new("工作区是干净的").weak().small(),
                                            );
                                        }
                                        for (path, mark) in &self.git.files {
                                            let color = match mark {
                                                'M' => look::MARK_MOD,
                                                'A' => look::MARK_ADD,
                                                'D' => look::MARK_DEL,
                                                _ => ui.visuals().weak_text_color(),
                                            };
                                            let selected = self.git_diff_path == *path;
                                            let label = match self.git.numstat.get(path) {
                                                Some((a, d)) => format!("{} {}  +{} -{}", mark, path, a, d),
                                                None => format!("{} {}", mark, path),
                                            };
                                            let item = ui.add(
                                                egui::Button::new(egui::RichText::new(label).size(13.0).color(color))
                                                    .frame(selected)
                                                    .rounding(look::RADIUS),
                                            );
                                            if item.hovered() && !selected {
                                                ui.painter()
                                                    .rect_filled(item.rect, look::RADIUS, ui.visuals().widgets.hovered.bg_fill);
                                            }
                                            if item.clicked() {
                                                open_path = Some(path.clone());
                                            }
                                        }
                                    });
                            },
                        );
                        ui.separator();
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width(), total_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                egui::ScrollArea::both().id_source("gitdiff").show(ui, |ui| {
                                    if self.git_diff_text.is_empty() {
                                        ui.label(
                                            egui::RichText::new("点左边一个文件看 diff")
                                                .weak()
                                                .small(),
                                        );
                                    }
                                    let mut old_no: usize = 0;
                                    let mut new_no: usize = 0;
                                    // 双行号：左旧右新。只看「加了哪几行」一列就够，但要对照原位置时两列都在才不用心算。
                                    for line in self.git_diff_text.lines() {
                                        let (color, is_add, is_del) = if line.starts_with('+') && !line.starts_with("+++") {
                                            (look::MARK_ADD, true, false)
                                        } else if line.starts_with('-') && !line.starts_with("---") {
                                            (look::MARK_DEL, false, true)
                                        } else if line.starts_with("@@") {
                                            (ui.visuals().hyperlink_color, false, false)
                                        } else {
                                            (ui.visuals().text_color(), false, false)
                                        };
                                        if line.starts_with("@@") {
                                            let body = line.trim_start_matches("@@").split("@@").next().unwrap_or("");
                                            let mut olds = "0";
                                            let mut news = "0";
                                            for part in body.split_whitespace() {
                                                if let Some(v) = part.strip_prefix('-') {
                                                    olds = v.split(',').next().unwrap_or("0");
                                                } else if let Some(v) = part.strip_prefix('+') {
                                                    news = v.split(',').next().unwrap_or("0");
                                                }
                                            }
                                            old_no = olds.parse().unwrap_or(0);
                                            new_no = news.parse().unwrap_or(0);
                                            ui.label(egui::RichText::new(line.to_owned()).monospace().size(12.0).color(color));
                                            continue;
                                        }
                                        let gut = if is_add {
                                            new_no += 1;
                                            format!("      {:>4} ", new_no)
                                        } else if is_del {
                                            old_no += 1;
                                            format!("{:>4}       ", old_no)
                                        } else {
                                            old_no += 1;
                                            new_no += 1;
                                            format!("{:>4} {:>4} ", old_no, new_no)
                                        };
                                        ui.label(
                                            egui::RichText::new(format!("{}{}", gut, line))
                                                .monospace()
                                                .size(12.0)
                                                .color(color),
                                        );
                                    }
                                });
                            },
                        );
                    });
                });
            if let Some(p) = open_path {
                self.load_diff(&p);
            }
            if close_panel {
                self.git_panel = false;
            }
        }

        if self.bottom == Some(BottomView::Run) {
            let mut run_now: Option<String> = None;
            let mut git_now = false;
            egui::TopBottomPanel::bottom(BottomView::Run.panel_id())
                .resizable(BottomView::Run.resizable())
                .default_height(BottomView::Run.default_height())
                .show(ctx, |ui| {
                    if let Some(act) = bottom_tab_row(ui, BottomView::Run) {
                        self.bottom = act;
                    }
                    ui.horizontal(|ui| {
                        ui.label("项目");
                        let (check, test, fmt) = (
                            self.cmds.check.clone(),
                            self.cmds.test.clone(),
                            self.cmds.format.clone(),
                        );
                        if ui
                            .add_enabled(!check.is_empty(), egui::Button::new("检查"))
                            .clicked()
                        {
                            run_now = Some(check);
                        }
                        if ui
                            .add_enabled(!test.is_empty(), egui::Button::new("测试"))
                            .clicked()
                        {
                            run_now = Some(test);
                        }
                        if ui
                            .add_enabled(!fmt.is_empty(), egui::Button::new("格式化"))
                            .clicked()
                        {
                            run_now = Some(fmt);
                        }
                        if ui.button("git 状态").clicked() {
                            git_now = true;
                        }
                        if self.cmds.from_file {
                            ui.label(egui::RichText::new("命令来自 .bihe\\project.json").weak().small());
                        } else {
                            ui.label(
                                egui::RichText::new("按项目类型猜的命令，可在 .bihe\\project.json 里改")
                                    .weak()
                                    .small(),
                            );
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("命令");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.run_cmd)
                                .hint_text("例如 cargo check")
                                .desired_width(520.0),
                        );
                        if ui.button("执行").clicked() {
                            let cmd = self.run_cmd.trim().to_string();
                            if !cmd.is_empty() {
                                match classify_cmd(&cmd) {
                                    (Risk::Forbidden, why) => {
                                        self.run_out = format!(
                                            "拒绝执行：{why}。这类命令璧合不执行，要做得自己开终端。"
                                        );
                                    }
                                    (Risk::Confirm, why) => {
                                        self.pending_run = Some(cmd);
                                        self.pending_why = why;
                                    }
                                    (Risk::Safe, _) => self.exec(&cmd),
                                }
                            }
                        }
                        if ui.button("清空").clicked() {
                            self.run_out.clear();
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "开发类命令（python / cargo / git 等）直接执行；其它先确认；删改文件的命令拒绝。",
                        )
                        .small()
                        .weak(),
                    );
                    if let Some(cmd) = self.pending_run.clone() {
                        ui.horizontal(|ui| {
                            ui.label(format!("要执行「{cmd}」吗？{}。", self.pending_why));
                            if ui.button("确认执行").clicked() {
                                self.exec(&cmd);
                                self.pending_run = None;
                            }
                            if ui.button("取消").clicked() {
                                self.pending_run = None;
                            }
                        });
                    }
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(egui::RichText::new(&self.run_out).monospace().small());
                    });
                });
            if let Some(cmd) = run_now {
                self.exec(&cmd);
            }
            if git_now {
                self.show_git();
            }
        }

        if self.bottom == Some(BottomView::Find) {
            let mut do_find = false;
            let mut next = false;
            let has_hits = !self.find_hits.is_empty();
            egui::TopBottomPanel::bottom(BottomView::Find.panel_id())
                .resizable(BottomView::Find.resizable())
                .default_height(BottomView::Find.default_height())
                .show(ctx, |ui| {
                    if let Some(act) = bottom_tab_row(ui, BottomView::Find) {
                        self.bottom = act;
                    }
                    ui.horizontal(|ui| {
                        ui.label("查找");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.find_query)
                                .hint_text("输入后回车，光标会跳过去")
                                .desired_width(260.0),
                        );
                        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("查找").clicked() || enter {
                            do_find = true;
                        }
                        if ui
                            .add_enabled(has_hits, egui::Button::new("下一处"))
                            .clicked()
                        {
                            next = true;
                        }
                        ui.label(egui::RichText::new(&self.find_info).weak().small());
                    });
                });
            if do_find {
                self.do_find(ctx);
            }
            if next {
                self.next_hit(ctx);
            }
        }

        // 全项目搜索
        if self.bottom == Some(BottomView::Search) {
            let mut replace_all_files_out: Option<(Vec<PathBuf>, String)> = None;
            let mut undo_replace_out = false;
            let mut run_query: Option<String> = None;
            let mut pick: Option<(PathBuf, usize)> = None;
            egui::TopBottomPanel::bottom(BottomView::Search.panel_id())
                .resizable(BottomView::Search.resizable())
                .default_height(BottomView::Search.default_height())
                .show(ctx, |ui| {
                    if let Some(act) = bottom_tab_row(ui, BottomView::Search) {
                        self.bottom = act;
                    }
                    ui.horizontal(|ui| {
                        ui.label("全项目搜");
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.search.query)
                                .hint_text("输入关键词，回车搜索")
                                .desired_width(300.0),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("搜索").clicked() || enter {
                            run_query = Some(self.search.query.clone());
                        }
                        ui.label(egui::RichText::new(&self.search.info).weak().small());
                    });
                    // 全项目替换：动手前先把「几个文件、几处」写出来
                    let needle = self.search.query.clone();
                    let mut files: Vec<PathBuf> = Vec::new();
                    for h in &self.search.hits {
                        if !files.contains(&h.path) {
                            files.push(h.path.clone());
                        }
                    }
                    let total_hits = self.search.hits.len();
                    ui.horizontal(|ui| {
                        ui.label("替换为");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search_replace)
                                .hint_text("留空就是删掉这些匹配")
                                .desired_width(300.0),
                        );
                        let can = total_hits > 0 && !needle.is_empty();
                        if ui
                            .add_enabled(
                                can,
                                egui::Button::new(format!(
                                    "全部替换（{} 个文件 {total_hits} 处）",
                                    files.len()
                                )),
                            )
                            .clicked()
                        {
                            replace_all_files_out = Some((files.clone(), needle.clone()));
                        }
                        let undo_n = self.replace_snapshot.len();
                        if ui
                            .add_enabled(
                                undo_n > 0,
                                egui::Button::new(format!("撤销上次替换（{undo_n} 个文件）")),
                            )
                            .clicked()
                        {
                            undo_replace_out = true;
                        }
                    });
                    ui.separator();
                    let root = self.root.clone();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for h in &self.search.hits {
                            let rel = h
                                .path
                                .strip_prefix(&root)
                                .unwrap_or(&h.path)
                                .display()
                                .to_string();
                            let label = format!("{rel}:{}  {}", h.line, h.text);
                            if ui
                                .selectable_label(
                                    false,
                                    egui::RichText::new(label).monospace().small(),
                                )
                                .clicked()
                            {
                                pick = Some((h.path.clone(), h.line));
                            }
                        }
                        if self.search.hits.is_empty() && !self.search.info.is_empty() {
                            ui.label(egui::RichText::new("没有结果").weak().small());
                        }
                    });
                });
            if undo_replace_out {
                let mut back = 0usize;
                let snap = std::mem::take(&mut self.replace_snapshot);
                for (path, old) in &snap {
                    if std::fs::write(path, old).is_ok() {
                        back += 1;
                        if let Some(i) = self.tabs.iter().position(|d| &d.path == path) {
                            self.tabs[i].text = old.clone();
                            self.tabs[i].saved = old.clone();
                            self.tabs[i].dirty = false;
                        }
                    }
                }
                self.status = format!("已把 {back} 个文件写回替换前的样子");
                let (hits, info) = search_project(&self.files, &self.search.query);
                self.search.hits = hits;
                self.search.info = info;
                self.refresh();
            }
            if let Some((files, needle)) = replace_all_files_out.take() {
                let mut changed_files = 0usize;
                let mut changed_hits = 0usize;
                let mut failed: Vec<String> = Vec::new();
                // 先留快照：没在编辑器里打开的文件没有 Ctrl+Z 这条路，
                // 整批撤销只能靠这份旧内容写回去。
                self.replace_snapshot.clear();
                for path in &files {
                    let Ok(text) = std::fs::read_to_string(path) else {
                        failed.push(path.display().to_string());
                        continue;
                    };
                    let (new_text, n) = replace_text(&text, &needle, &self.search_replace, true);
                    if n == 0 {
                        continue;
                    }
                    self.replace_snapshot.push((path.clone(), text.clone()));
                    if std::fs::write(path, &new_text).is_err() {
                        failed.push(path.display().to_string());
                        continue;
                    }
                    // 这个文件要是在标签里开着，把编辑器里的内容一起换掉并喂撤销器，
                    // 这样它按 Ctrl+Z 能撤回；没打开的文件没有这条路径（见说明）
                    if let Some(i) = self.tabs.iter().position(|d| &d.path == path) {
                        let old = self.tabs[i].text.clone();
                        if let Some(id) = self.editor_id {
                            let mut st =
                                egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
                            if let Some(range) = st.cursor.char_range() {
                                st.undoer()
                                    .feed_state(ctx.input(|i| i.time), &(range, old));
                            }
                            st.store(ctx, id);
                        }
                        self.tabs[i].text = new_text;
                        self.tabs[i].saved = self.tabs[i].text.clone();
                        self.tabs[i].dirty = false;
                    }
                    changed_files += 1;
                    changed_hits += n;
                }
                self.status = format!(
                    "全项目替换：改了 {changed_files} 个文件 {changed_hits} 处{}",
                    if failed.is_empty() {
                        String::new()
                    } else {
                        format!("；{} 个文件写入失败", failed.len())
                    }
                );
                let (hits, info) = search_project(&self.files, &self.search.query);
                self.search.hits = hits;
                self.search.info = info;
                self.refresh();
            }
            if let Some(q) = run_query {
                let q = q.trim().to_string();
                if !q.is_empty() {
                    let (hits, info) = search_project(&self.files, &q);
                    self.search.hits = hits;
                    self.search.info = info;
                }
            }
            if let Some((p, line)) = pick {
                self.open(p);
                self.status = format!("第 {line} 行（文内跳光标还没做，先按行号找）");
            }
        }
    }
}
