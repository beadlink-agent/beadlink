//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 各种浮层：快速打开、设置、草稿恢复、替换、新建/重命名对话框、未保存确认、删除确认、编辑器右键菜单。
    /// 不借用外层任何局部量。
    pub(crate) fn draw_overlays(&mut self, ctx: &egui::Context) {
        // 快速打开
        if self.quick_open {
            let mut open = self.quick_open;
            // Esc 收起面板：以前只能点右上角的叉。
            // 不能直接在闭包里改 self.quick_open——闭包结束前那句 `self.quick_open = open`
            // 会把它盖回去（第一次就这么白改了）；也不能改 open，它正被 .open(&mut open) 借着。
            // 所以闭包里只落一个标记，出了闭包再决定。
            let mut esc_close = false;
            let qo = egui::Window::new("快速打开")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(560.0)
                .show(ctx, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.quick_query)
                            .hint_text("输入文件名片段，回车打开第一个")
                            .desired_width(f32::INFINITY),
                    );
                    let mut pick_recent: Option<PathBuf> = None;
            let q = self.quick_query.to_lowercase();
            // 最近打开：文件已经不在的，标出来而不是静默失败
            if q.is_empty() && !self.cfg.recent.is_empty() {
                ui.label(egui::RichText::new("最近打开").size(12.0).weak());
                let recent = self.cfg.recent.clone();
                for r in recent {
                    let p = PathBuf::from(&r);
                    let gone = !p.exists();
                    let name = if gone {
                        format!("（文件已不在）{}", r)
                    } else {
                        r.clone()
                    };
                    let label = ui.add_enabled(
                        !gone,
                        egui::SelectableLabel::new(false, egui::RichText::new(name).small()),
                    );
                    if label.clicked() {
                        pick_recent = Some(p.clone());
                    }
                    if gone {
                        label.on_hover_text("这个文件在磁盘上找不到了");
                    }
                }
                ui.separator();
            }
                    let mut pick: Option<PathBuf> = None;
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for p in self.files.clone() {
                            let name = p.display().to_string();
                            if !q.is_empty() && !name.to_lowercase().contains(&q) {
                                continue;
                            }
                            if ui.selectable_label(false, &name).clicked() {
                                pick = Some(p);
                            }
                        }
                    });
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        if let Some(first) = self
                            .files
                            .iter()
                            .find(|p| q.is_empty() || p.display().to_string().to_lowercase().contains(&q))
                            .cloned()
                        {
                            pick = Some(first);
                        }
                    }
                    if let Some(p) = pick_recent {
                        self.open(p);
                        self.quick_open = false;
                    } else if let Some(p) = pick {
                        self.open(p);
                        self.quick_open = false;
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        esc_close = true;
                    }
                });
            if esc_close {
                open = false;
            }
            if let Some(inner) = &qo {
                key_log(&format!(
                    "quick_open painted rect={:?} files={} recent={}",
                    inner.response.rect,
                    self.files.len(),
                    self.cfg.recent.len()
                ));
            } else {
                key_log("quick_open NOT painted (window.show returned None)");
            }
            self.quick_open = open;
        }

        // 设置
        if self.show_settings {
            let mut open = true;
            let mut save_clicked = false;
            let mut test_clicked = false;
            let mut rescan = false;
            egui::Window::new("设置")
                .open(&mut open)
                .collapsible(false)
                .default_width(560.0)
                .show(ctx, |ui| {
                    ui.label("模型地址");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.base_input)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    ui.label("模型名");
                    ui.add(egui::TextEdit::singleline(&mut self.model_input).desired_width(240.0));
                    ui.add_space(4.0);
                    ui.label("密钥");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.key_input)
                            .password(true)
                            .hint_text(if self.cfg.key_blob.is_empty() {
                                "还没保存过，填一次就行"
                            } else {
                                "已保存过；重填会覆盖"
                            })
                            .desired_width(f32::INFINITY),
                    );
                    ui.label(
                        egui::RichText::new(
                            "密钥用当前 Windows 账户加密后存在本机配置文件里，文件里看不到原文；换机器或换账户要重新填。",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.label("珠联地址（可不填；填了就按这个地址找珠联）");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.beadlink_input)
                            .hint_text("例如 http://127.0.0.1:8790")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(8.0);
                    // 默认不列 tmp 与 backups：它们是过程产物，进树只是噪音。
                    // 真要翻 tmp 里的文件就打开这个勾。
                    let mut list_process = self.cfg.list_process_dirs;
                    if ui
                        .checkbox(&mut list_process, "文件树里也列出 tmp 与 backups")
                        .on_hover_text("默认不列：这两个目录是过程产物，工作区里光 tmp 就六千多个文件")
                        .changed()
                    {
                        self.cfg.list_process_dirs = list_process;
                        let _ = secret::save(&self.cfg);
                        rescan = true;
                    }
                    // 「减少动态」：开着时所有过渡直接置 0（不是缩短）——WCAG 2.3.3 的要求。
                    // 主题切换因此一次到位，不插值；这是无障碍硬要求，不是可选项。
                    let mut reduce = self.cfg.reduce_motion;
                    if ui
                        .checkbox(&mut reduce, "减少动态（主题切换一次到位，不做过渡）")
                        .on_hover_text("给晕动敏感的人用：过渡时长直接置 0，不是变短")
                        .changed()
                    {
                        self.cfg.reduce_motion = reduce;
                        let _ = secret::save(&self.cfg);
                        // 关掉动画后立刻落到终点，别留一半的中间色
                        if reduce {
                            self.theme_anim = None;
                            self.theme_t = if self.dark_mode { 1.0 } else { 0.0 };
                        }
                    }
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("快捷键")
                        .id_source("settings_keys")
                        .default_open(false)
                        .show(ui, |ui| {
                            egui::Grid::new("settings_keys_grid")
                                .num_columns(2)
                                .spacing([21.0, 4.0])
                                .show(ui, |ui| {
                                    for (key, what) in SHORTCUTS {
                                        ui.label(
                                            egui::RichText::new(*key).monospace().size(13.0),
                                        );
                                        ui.label(egui::RichText::new(*what).size(13.0));
                                        ui.end_row();
                                    }
                                });
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "文件树里：↑↓ 走行，→ 展开或进第一个子项，← 折叠或回到父项，Enter 打开，Home / End 到首尾。",
                                )
                                .small()
                                .weak(),
                            );
                        });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("保存").clicked() {
                            save_clicked = true;
                        }
                        if ui.button("测试连接").clicked() {
                            test_clicked = true;
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(&self.ai_test_out).small());
                });
            if rescan {
                // 改了「列不列 tmp」就得重扫一遍，不然界面上的说法和树里的内容对不上
                self.refresh();
                self.tree_key = None;
                self.status = if self.cfg.list_process_dirs {
                    "文件树里也会列出 tmp 与 backups".into()
                } else {
                    "文件树不列 tmp 与 backups".into()
                };
            }
            if save_clicked {
                self.save_settings();
            }
            if test_clicked {
                self.test_ai(ctx);
            }
            if !open {
                self.show_settings = false;
            }
        }

        // 上次没存下来的草稿：开窗就问一句，不自动往编辑器里塞东西。
        // 被别的浮层让过位就不再自动弹（drafts_closed），免得一直压在最底下。
        if !self.drafts.is_empty() && !self.drafts_closed {
            let mut open = true;
            let items = self.drafts.clone();
            egui::Window::new("上次有未保存的内容，要恢复吗")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(520.0)
                .show(ctx, |ui| {
                    for (path, text) in &items {
                        ui.horizontal(|ui| {
                            let name = path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("(未知文件)");
                            ui.label(format!("{name}（{} 行未保存）", text.lines().count()));
                            if ui.button("恢复").clicked() {
                                self.open(path.clone());
                                if let Some(i) = self.tabs.iter().position(|d| d.path == *path) {
                                    self.tabs[i].text = text.clone();
                                    self.tabs[i].dirty = self.tabs[i].text != self.tabs[i].saved;
                                    self.active = i;
                                }
                                self.drafts.retain(|(p, _)| p != path);
                                // 草稿先留着：用户还没保存也没说丢弃
                                self.status = format!("已恢复 {}", path.display());
                            }
                            if ui.button("丢弃").clicked() {
                                drop_draft(path);
                                self.drafts.retain(|(p, _)| p != path);
                                self.status = "已丢弃这份草稿".into();
                            }
                        });
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("恢复后草稿仍然留着，等你保存或者再点一次丢弃。")
                            .size(12.0)
                            .weak(),
                    );
                });
            if !open {
                self.drafts.clear();
            }
        }

        // 替换面板（Ctrl+H）
        if self.replace_open {
            egui::Window::new("替换（当前文件）")
                .collapsible(false)
                .resizable(false)
                .default_width(460.0)
                .show(ctx, |ui| {
                    // 打开那一帧把焦点交给「查找」框：不然键盘还留在编辑器上，
                    // 打字全进了正文，面板里永远是占位提示、命中数一直是 0。
                    let mut asked_focus = false;
                    ui.horizontal(|ui| {
                        ui.label("查找");
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut self.find_query)
                                .hint_text("要被替换的文字")
                                .desired_width(280.0),
                        );
                        if self.replace_focus {
                            r.request_focus();
                            asked_focus = true;
                        }
                    });
                    if asked_focus {
                        self.replace_focus = false;
                    }
                    // 回车 = 替换下一处；Esc = 关窗（只在这个窗口开着时生效）
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if esc {
                        self.replace_open = false;
                    }
                    if enter {
                        let needle = self.find_query.clone();
                        if !needle.is_empty() {
                            let repl = self.replace_with.clone();
                            self.replace_in_doc(ctx, &needle, &repl, false);
                            self.replace_note = "回车替换了一处；Ctrl+Z 可以撤回".into();
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("替换为");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.replace_with)
                                .hint_text("留空就是把它们删掉")
                                .desired_width(280.0),
                        );
                    });
                    // 命中数：动手之前就先摊开，别让人凭感觉全换
                    let needle = self.find_query.clone();
                    let hits = if needle.is_empty() {
                        0
                    } else {
                        self.tabs
                            .get(self.active)
                            .map(|d| d.text.matches(&needle).count())
                            .unwrap_or(0)
                    };
                    ui.label(
                        egui::RichText::new(if needle.is_empty() {
                            "填了查找词才数命中有几处".to_string()
                        } else {
                            format!("命中有 {hits} 处")
                        })
                        .size(12.0)
                        .weak(),
                    );
                    ui.add_space(4.0);
                    let mut all_n: Option<usize> = None;
                    let mut one_n: Option<usize> = None;
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(hits > 0, egui::Button::new("替换下一处"))
                            .clicked()
                        {
                            one_n = Some(1);
                        }
                        if ui
                            .add_enabled(hits > 0, egui::Button::new(format!("全部替换（{hits} 处）")))
                            .clicked()
                        {
                            all_n = Some(hits);
                        }
                        if ui.button("关闭").clicked() {
                            self.replace_open = false;
                        }
                    });
                    if let Some(n) = one_n {
                        let repl = self.replace_with.clone();
                        let done = self.replace_in_doc(ctx, &needle, &repl, false);
                        self.replace_note = if done > 0 {
                            format!("已替换 1 处（这次一共找到 {n} 处）")
                        } else {
                            "没替换：命中的位置没找到".to_string()
                        };
                    }
                    if let Some(_) = all_n {
                        let repl = self.replace_with.clone();
                        let done = self.replace_in_doc(ctx, &needle, &repl, true);
                        self.replace_note = format!("已替换 {done} 处；按 Ctrl+Z 可以整次撤回");
                    }
                    if !self.replace_note.is_empty() {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(&self.replace_note).size(12.0));
                    }
                });
        }

        // 新建文件 / 新建文件夹 / 重命名
        if self.dialog.open {
            let mut open = true;
            let kind = self.dialog.kind;
            let title = match kind {
                DlgKind::New => "新建文件",
                DlgKind::NewDir => "新建文件夹",
                DlgKind::Rename => "重命名",
                DlgKind::Goto => "跳到行",
                DlgKind::SaveAs => "另存为",
            };
            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(&self.dialog.hint);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.dialog.value).desired_width(360.0),
                    );
                    // 刚打开那一帧把焦点交给输入框：不然回车没有落点
                    if self.dialog_focus {
                        self.dialog_focus = false;
                        resp.request_focus();
                    }
                    // 出错的当场红字：不静默失败，也不关掉窗口让人重来一遍
                    if let Some(e) = self.dialog.err.clone() {
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(e)
                                .size(13.0)
                                .color(egui::Color32::from_rgb(0xe5, 0x53, 0x4b)),
                        );
                    }
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    let mut submit = false;
                    ui.horizontal(|ui| {
                        if ui.button("确定").clicked() {
                            submit = true;
                        }
                        if ui.button("取消").clicked() {
                            self.dialog.open = false;
                        }
                    });
                    if enter {
                        submit = true;
                    }
                    if esc {
                        self.dialog.open = false;
                    }
                    if submit {
                        match kind {
                            DlgKind::New => {
                                let v = self.dialog.value.clone();
                                if !v.trim().is_empty() {
                                    self.create_file(v.trim());
                                }
                                self.dialog.open = false;
                            }
                            DlgKind::NewDir => {
                                let parent = self
                                    .dialog_parent
                                    .clone()
                                    .unwrap_or_else(|| self.root.clone());
                                let v = self.dialog.value.clone();
                                match self.create_dir_here(parent, &v) {
                                    Ok(_) => self.dialog.open = false,
                                    // 名字不合法就留在窗口里，红字说清原因
                                    Err(e) => self.dialog.err = Some(e),
                                }
                            }
                            DlgKind::Rename => {
                                let v = self.dialog.value.clone();
                                // 树里按 F2 时改的是选中那一行；顶栏进来的还是当前标签
                                let from = self
                                    .rename_target
                                    .take()
                                    .or_else(|| self.tabs.get(self.active).map(|d| d.path.clone()));
                                if let Some(from) = from {
                                    self.rename_file(&from, v.trim());
                                }
                                self.dialog.open = false;
                            }
                            DlgKind::SaveAs => {
                                let v = self.dialog.value.clone();
                                match self.save_as(&v) {
                                    Ok(_) => self.dialog.open = false,
                                    Err(e) => self.dialog.err = Some(e),
                                }
                            }
                            DlgKind::Goto => {
                                let raw = self.dialog.value.trim().to_string();
                                let total = self
                                    .tabs
                                    .get(self.active)
                                    .map(|d| d.text.lines().count())
                                    .unwrap_or(0);
                                match goto_target(&raw, total) {
                                    Ok(n) => {
                                        self.jump_to_line(ctx, n);
                                        self.status = format!("跳到第 {n} 行（共 {total} 行）");
                                        self.dialog.open = false;
                                    }
                                    Err(e) => self.dialog.err = Some(e),
                                }
                            }
                        }
                    }
                });
            if !open {
                self.dialog.open = false;
            }
        }

        let mut open = true;
        // 未保存确认：关标签、关程序都先问一句。
        // 之前三个出口都不看脏标记，改的东西一关就没。
        if let Some(ask) = self.pending_close {
            let (title, what) = match ask {
                CloseAsk::Tab(i) => (
                    "有未保存的改动",
                    self.tabs
                        .get(i)
                        .map(|d| {
                            d.path
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("这个文件")
                                .to_owned()
                        })
                        .unwrap_or_else(|| "这个文件".to_string()),
                ),
                CloseAsk::Quit => {
                    let n = self.tabs.iter().filter(|d| d.dirty).count();
                    ("有未保存的改动", format!("{n} 个文件"))
                }
            };
            let mut action: Option<u8> = None;
            egui::Window::new(title)
                // 必须显式给窗框：默认没有底，字会直接飘在代码上
                .frame(
                    egui::Frame::window(&ctx.style())
                        .fill(self.pal.dialog)
                        .inner_margin(egui::Margin::same(21.0)),
                )
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(format!("{} 改了还没保存。", what));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("保存并关闭").clicked() {
                            action = Some(1);
                        }
                        if ui.button("不保存").clicked() {
                            action = Some(2);
                        }
                        if ui.button("取消").clicked() {
                            action = Some(3);
                        }
                    });
                });
            match action {
                Some(1) => {
                    match ask {
                        CloseAsk::Tab(i) => {
                            self.active = i;
                            self.save();
                            // 存下来了才真的关
                            if !self.tabs.get(i).map(|d| d.dirty).unwrap_or(false) {
                                self.close_tab_now(i);
                            }
                        }
                        CloseAsk::Quit => {
                            for i in 0..self.tabs.len() {
                                if self.tabs.get(i).map(|d| d.dirty).unwrap_or(false) {
                                    self.active = i;
                                    self.save();
                                }
                            }
                            if !self.tabs.iter().any(|d| d.dirty) {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    }
                    self.pending_close = None;
                }
                Some(2) => {
                    match ask {
                        CloseAsk::Tab(i) => self.close_tab_now(i),
                        CloseAsk::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                    }
                    self.pending_close = None;
                }
                Some(_) => self.pending_close = None,
                None => {}
            }
        }

        // 删除确认：写清删的是什么、是文件还是文件夹、里面几项
        if let Some(ask) = self.confirm_delete.clone() {
            egui::Window::new("确认删除")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    let name = ask
                        .path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("(项目根)")
                        .to_string();
                    if ask.is_dir {
                        ui.label(format!("要删除文件夹「{name}」吗？"));
                        if ask.items > 0 {
                            ui.label(format!("里面有 {} 项，会一起删掉。", ask.items));
                        } else {
                            ui.label("这是个空文件夹。");
                        }
                    } else {
                        ui.label(format!("要删除文件「{name}」吗？"));
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("会移进回收站，需要的话可以从那里找回。")
                            .size(12.0)
                            .weak(),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("删除").clicked() {
                            self.delete_now(&ask);
                            self.confirm_delete = None;
                        }
                        if ui.button("取消").clicked() {
                            self.confirm_delete = None;
                        }
                    });
                });
            if !open {
                self.confirm_delete = None;
            }
        }

        // 编辑器右键菜单：作用范围是「有选中就整段、没选中就这一行」
        if let Some((pos, line)) = self.ctx_menu {
            let (from, to) = self.ctx_range.unwrap_or((line, line));
            let mut act: Option<AiTask> = None;
            let mut do_copy = false;
            let mut close = false;
            let w = 236.0;
            let area = egui::Area::new(egui::Id::new("editor_ctx"))
                .fixed_pos(pos)
                .constrain(true)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .inner_margin(egui::Margin::same(4.0))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.set_min_width(w);
                            ui.add_space(4.0);
                            let title = if from == to {
                                format!("第 {from} 行")
                            } else {
                                format!("第 {from}–{to} 行（{} 行）", to - from + 1)
                            };
                            ui.label(egui::RichText::new(title).size(12.0).weak());
                            ui.add_space(4.0);
                            ui.separator();
                            if menu_item(ui, "解释这段", "Ctrl+1", w, true).clicked() {
                                act = Some(AiTask::Explain);
                            }
                            if menu_item(ui, "补注释", "Ctrl+2", w, true).clicked() {
                                act = Some(AiTask::Annotate);
                            }
                            if menu_item(ui, "修改这段…", "Ctrl+3", w, true).clicked() {
                                act = Some(AiTask::Edit);
                            }
                            ui.separator();
                            if menu_item(ui, "复制这几行", "Ctrl+C", w, true).clicked() {
                                do_copy = true;
                            }
                        });
                });
            let clicked_outside =
                ctx.input(|i| i.pointer.primary_clicked()) && !area.response.contains_pointer();
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            if do_copy {
                if let Some(d) = self.tabs.get(self.active) {
                    let text = slice_lines_for_copy(&d.text, from, to);
                    if !text.is_empty() {
                        ctx.copy_text(text);
                        self.status = format!("已复制第 {from}–{to} 行");
                    }
                }
                close = true;
            }
            if let Some(task) = act {
                self.right = Some(RightView::Ai);
                self.ai_task = task;
                self.ai_lines = if from == to {
                    from.to_string()
                } else {
                    format!("{from}-{to}")
                };
                self.start_ai(ctx);
                close = true;
            }
            if close || clicked_outside || esc {
                self.ctx_menu = None;
                self.ctx_range = None;
            }
        }
    }
}
