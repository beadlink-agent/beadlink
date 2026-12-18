//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    pub(crate) fn draw_right_panels(&mut self, ctx: &egui::Context, right_cap: f32) {
        // 大纲
        if self.right == Some(RightView::Outline) {
            let (syms, source) = self.outline_symbols();
            let cur_line = self.cursor_line_of(ctx);
            let cur_key = cur_line.and_then(|l| outline::cursor_key(&syms, l, ""));
            let mut jump: Option<usize> = None;
            egui::SidePanel::right(RightView::Outline.panel_id())
                .resizable(true)
                .default_width(RightView::Outline.default_width())
                .max_width(right_cap)
                .show(ctx, |ui| {
                    if let Some(act) = right_tab_row(ui, RightView::Outline) {
                        self.right = act;
                    }
                    ui.label("当前文件大纲");
                    ui.separator();
                    // 顶部筛选框：输入即过滤（对齐 VS Code Outline 底部那个 find 输入框）
                    ui.add(
                        egui::TextEdit::singleline(&mut self.outline_filter)
                            .hint_text("筛选符号…")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if self.tabs.is_empty() {
                            ui.label(
                                egui::RichText::new("先打开一个文件，才有大纲。")
                                    .weak()
                                    .small(),
                            );
                        } else if syms.is_empty() {
                            let msg = if source == outline::SymSource::Flat {
                                "这个文件类型认不出层级，退化为平铺；里面也没找到函数或类。"
                            } else {
                                "这个文件里没认出可列出的符号。"
                            };
                            ui.label(egui::RichText::new(msg).weak().small());
                        } else {
                            let needle = self.outline_filter.trim().to_lowercase();
                            if !needle.is_empty()
                                && !syms.iter().any(|s| outline::sym_visible(s, &needle))
                            {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "没有匹配「{}」的符号。",
                                        self.outline_filter.trim()
                                    ))
                                    .weak()
                                    .small(),
                                );
                            } else {
                                jump = sym_tree_ui(
                                    ui,
                                    &syms,
                                    "",
                                    0,
                                    &needle,
                                    &mut self.outline_fold,
                                    cur_key.as_deref(),
                                );
                                if source == outline::SymSource::Flat {
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new("这个文件类型认不出层级，退化为平铺。")
                                            .weak()
                                            .small(),
                                    );
                                }
                            }
                        }
                    });
                });
            if let Some(line) = jump {
                self.pending_jump = Some(line);
            }
        }

        // 项目地图（全项目）
        if self.right == Some(RightView::Map) {
            let mut jump: Option<(PathBuf, usize)> = None;
            // 第一次打开这张面板（还没扫过）就自动扫一次：从右侧标签直接点进来时，
            // 不该先看到一张「还没扫到符号」的空面板，还得再点一下重扫。
            let mut rebuild = self.map.files.is_empty() && self.map.info.is_empty();
            egui::SidePanel::right(RightView::Map.panel_id())
                .resizable(true)
                .default_width(RightView::Map.default_width())
                .max_width(right_cap)
                .show(ctx, |ui| {
                    if let Some(act) = right_tab_row(ui, RightView::Map) {
                        self.right = act;
                    }
                    ui.horizontal(|ui| {
                        if ui.button("重扫").clicked() {
                            rebuild = true;
                        }
                    });
                    ui.label(egui::RichText::new(&self.map.info).weak().small());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.map_filter)
                            .hint_text("筛选文件或符号…")
                            .desired_width(f32::INFINITY),
                    );
                    ui.separator();
                    let root = self.root.clone();
                    let needle = self.map_filter.trim().to_lowercase();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if self.map.files.is_empty() {
                            ui.label(
                                egui::RichText::new("还没扫到符号。点「重扫」再看一次。")
                                    .weak()
                                    .small(),
                            );
                            return;
                        }
                        let mut matched_any = false;
                        // 文件已按路径排序，同目录的自然相邻——按目录分组列出来
                        let mut i = 0usize;
                        while i < self.map.files.len() {
                            let dir_of = |p: &Path| p.parent().map(|x| x.to_path_buf()).unwrap_or_default();
                            let dir = dir_of(&self.map.files[i].path);
                            let mut j = i;
                            while j < self.map.files.len() && dir_of(&self.map.files[j].path) == dir {
                                j += 1;
                            }
                            if !self.map.files[i..j]
                                .iter()
                                .any(|f| map_file_matches(f, &needle))
                            {
                                i = j;
                                continue;
                            }
                            matched_any = true;
                            let rel_dir = dir.strip_prefix(&root).unwrap_or(&dir).display().to_string();
                            let dir_open = !needle.is_empty() || !self.map_dir_fold.contains(&dir);
                            ui.horizontal(|ui| {
                                if sym_fold_button(ui, dir_open) && needle.is_empty() {
                                    if self.map_dir_fold.contains(&dir) {
                                        self.map_dir_fold.remove(&dir);
                                    } else {
                                        self.map_dir_fold.insert(dir.clone());
                                    }
                                }
                                let shown = if rel_dir.is_empty() {
                                    "./".to_string()
                                } else {
                                    format!("{rel_dir}/")
                                };
                                ui.label(egui::RichText::new(shown).size(13.0).strong());
                            });
                            if dir_open {
                                for f in &self.map.files[i..j] {
                                    if !map_file_matches(f, &needle) {
                                        continue;
                                    }
                                    let name = f
                                        .path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("?")
                                        .to_string();
                                    let nore = f
                                        .path
                                        .strip_prefix(&root)
                                        .unwrap_or(&f.path)
                                        .display()
                                        .to_string();
                                    let fkey = format!("file:{nore}");
                                    let name_hit = needle.is_empty()
                                        || name.to_lowercase().contains(&needle);
                                    let syms_hit = f
                                        .syms
                                        .iter()
                                        .any(|s| outline::sym_visible(s, &needle));
                                    let f_open = !needle.is_empty() || !self.map_fold.contains(&fkey);
                                    ui.horizontal(|ui| {
                                        ui.add_space(8.0);
                                        if sym_fold_button(ui, f_open) && needle.is_empty() {
                                            if self.map_fold.contains(&fkey) {
                                                self.map_fold.remove(&fkey);
                                            } else {
                                                self.map_fold.insert(fkey.clone());
                                            }
                                        }
                                        let t = if name_hit && !needle.is_empty() {
                                            egui::RichText::new(&name).size(13.0).strong()
                                        } else {
                                            egui::RichText::new(&name).size(13.0)
                                        };
                                        ui.label(t);
                                    });
                                    if f_open && (!needle.is_empty() && syms_hit || needle.is_empty())
                                    {
                                        if let Some(line) = sym_tree_ui(
                                            ui,
                                            &f.syms,
                                            &format!("{fkey}."),
                                            1,
                                            &needle,
                                            &mut self.map_fold,
                                            None,
                                        ) {
                                            jump = Some((f.path.clone(), line));
                                        }
                                    }
                                }
                            }
                            i = j;
                        }
                        if !matched_any {
                            ui.label(
                                egui::RichText::new(format!(
                                    "没有匹配「{}」的文件或符号。",
                                    self.map_filter.trim()
                                ))
                                .weak()
                                .small(),
                            );
                        }
                    });
                });
            if rebuild {
                let (files, info) = build_map(&self.files);
                self.map = MapState { files, info };
            }
            if let Some((p, line)) = jump {
                self.open(p);
                self.pending_jump = Some(line);
                self.status = format!("项目地图：第 {line} 行");
            }
        }


        // AI 面板
        if self.right == Some(RightView::Ai) {
            let mut start = false;
            let mut stop = false;
            let mut apply = false;
            let mut revert = false;
            let mut use_sel = false;
            let mut apply_idx: Option<usize> = None;
            egui::SidePanel::right(RightView::Ai.panel_id())
                .resizable(true)
                .default_width(RightView::Ai.default_width())
                .max_width(right_cap)
                .show(ctx, |ui| {
                    if let Some(act) = right_tab_row(ui, RightView::Ai) {
                        self.right = act;
                    }
                    ui.horizontal(|ui| {
                        for (task, label) in [
                            (AiTask::Explain, "解释"),
                            (AiTask::Annotate, "注释"),
                            (AiTask::Edit, "修改"),
                        ] {
                            if ui.selectable_label(self.ai_task == task, label).clicked() {
                                self.ai_task = task;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("行范围");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.ai_lines)
                                .hint_text("如 10-25；留空用整个文件")
                                .desired_width(180.0),
                        );
                        if ui.button("用当前选区").clicked() {
                            use_sel = true;
                        }
                    });
                    if self.ai_task == AiTask::Edit {
                        ui.label("要求");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.ai_inst)
                                .hint_text("例如：出错时直接返回，不要打印")
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.horizontal(|ui| {
                        let running = matches!(self.ai_state, AiState::Streaming);
                        if ui
                            .add_enabled(!running, egui::Button::new("开始"))
                            .clicked()
                        {
                            start = true;
                        }
                        if ui.add_enabled(running, egui::Button::new("停止")).clicked() {
                            stop = true;
                        }
                        if ui.button("应用到编辑器").clicked() {
                            apply = true;
                        }
                        if ui
                            .add_enabled(
                                self.tabs
                                    .get(self.active)
                                    .map(|d| d.dirty)
                                    .unwrap_or(false),
                                egui::Button::new("还原为已保存"),
                            )
                            .clicked()
                        {
                            revert = true;
                        }
                        if ui.button("清空").clicked() {
                            self.ai_out.clear();
                            self.ai_state = AiState::Idle;
                        }
                    });
                    let st = match &self.ai_state {
                        AiState::Idle => "还没开始".to_string(),
                        AiState::Streaming => "正在接收…".to_string(),
                        AiState::Done => "写完了".to_string(),
                        AiState::Stopped => "已停止，上面是停下之前收到的".to_string(),
                        AiState::Failed(e) => format!("没成：{e}"),
                    };
                    let tone = match &self.ai_state {
                        AiState::Failed(_) => egui::Color32::from_rgb(0xd9, 0x7a, 0x7a),
                        _ => ui.style().visuals.weak_text_color(),
                    };
                    ui.label(egui::RichText::new(st).small().color(tone));
                    if !self.prov_note.is_empty() {
                        ui.label(
                            egui::RichText::new(format!("本文件 AI 改过：{}", self.prov_note))
                                .small()
                                .weak(),
                        );
                    }
                    ui.separator();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.ai_out)
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY)
                                .desired_rows(24),
                        );
                    });
                    if !self.proposals.is_empty() {
                        ui.separator();
                        ui.label(
                            egui::RichText::new(format!(
                                "这次要改 {} 个文件：逐个确认，确认前一个都不动",
                                self.proposals.len()
                            ))
                            .small()
                            .strong(),
                        );
                        for (i, p) in self.proposals.iter().enumerate() {
                            let exists = safe_rel_path(&self.root, &p.path).is_some();
                            let tag = if p.applied {
                                "已应用"
                            } else if !exists {
                                "文件不存在，不动"
                            } else {
                                "待确认"
                            };
                            ui.horizontal(|ui| {
                                if ui
                                    .add_enabled(
                                        exists && !p.applied,
                                        egui::Button::new("应用").small(),
                                    )
                                    .clicked()
                                {
                                    apply_idx = Some(i);
                                }
                                ui.label(
                                    egui::RichText::new(format!("{} · {}", p.path, tag)).small(),
                                );
                            });
                            egui::CollapsingHeader::new(format!(
                                "看内容（{} 行）",
                                p.code.lines().count()
                            ))
                            .id_source(("prop", i))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .id_source(("prop_scroll", i))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(&p.code).monospace().small(),
                                        );
                                    });
                            });
                        }
                    }
                });
            if use_sel {
                self.fill_lines_from_sel();
            }
            if start {
                self.start_ai(ctx);
            }
            if stop {
                self.stop_ai();
            }
            if apply {
                self.apply_ai();
            }
            if let Some(i) = apply_idx {
                self.apply_proposal(i);
            }
            if revert {
                if let Some(d) = self.tabs.get_mut(self.active) {
                    d.text = d.saved.clone();
                    d.dirty = false;
                    self.status = "已还原成上次保存的版本".into();
                }
            }
        }
    }
}
