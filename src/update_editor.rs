//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 编辑区（含标签条、行号槽、文本编辑、外部改动提示条）。不借用外层任何局部量。
    pub(crate) fn draw_editor_panel(&mut self, ctx: &egui::Context) {
        // 编辑区（含标签页）
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.tabs.is_empty() {
                ui.centered_and_justified(|ui| ui.label("左侧选一个文件，或按 Ctrl+P"));
                return;
            }

            // 标签条：窄标签，当前那个压在底色上；关闭叉常驻但平时是淡的
            let mut switch_to: Option<usize> = None;
            let mut close_idx: Option<usize> = None;
            // 上下各留 5：标签本体仍是 34，整条变成 44。这 10px 不是装饰，
            // 是标签的命中区——点标签上下边缘也算点在它身上（见 widen_hit_vertical）。
            // 上下各留 5：标签本体仍是 34，整条变成 44。这 10px 不是装饰，
            // 是标签的命中区——点标签上下边缘也算点在它身上（见 widen_hit_vertical）。
            //
            // 整条放进横向滚动区：标签挤满时能滚到最后一个，不再硬裁掉看不见的。
            // egui 的单向滚动区会把竖直滚轮换算成横向滚动，所以鼠标停在标签条上直接滚就行，
            // 不用按 Shift（见 scroll_area.rs 里 always_scroll_enabled_direction 那段）。
            let tab_paths: Vec<std::path::PathBuf> =
                self.tabs.iter().map(|d| d.path.clone()).collect();
            egui::ScrollArea::horizontal()
                .id_salt("editor-tabs")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                // 宽度不跟着内容收缩：默认 auto_shrink 会让滚动区自己涨到内容那么宽，
                // 于是它被外面裁掉、却没有可滚的余量——标签多出来就直接看不见了。
                // 高度仍跟着内容（44），这一条是标签条能不能滚的关键。
                .auto_shrink([false, true])
                .max_height(44.0)
                .show(ui, |ui| {
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        // 间距改成 0，改由每个标签自己排：8（框内左）→ 文字 → 8 → 叉 →
                        // 8（框内右）→ 4（两个框之间）。不这么做的话，egui 里
                        // `Button::frame(false)` 会把 button_padding 置零，按钮矩形就等于文字矩形，
                        // 框线贴着字——上一轮就是这么贴上的。
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for i in 0..self.tabs.len() {
                            let selected = i == self.active;
                            // 标签文字：重名才补目录，太长中段省略（见 tab_label / middle_ellipsis）。
                            // 扩展名留在尾巴里——`.rs` 与 `.md` 有信息量，不能被省略号吃掉。
                            let mut label = middle_ellipsis(
                                &tab_label(&self.tabs[i].path, &tab_paths),
                                TAB_MAX_UNITS,
                            );
                            if self.tabs[i].dirty {
                                label.push_str(" ●");
                            }
                            // 标签不用整块底色：浅色下未选中的整块底色比选中还抢眼。
                            // 选中的靠底下一道强调线 + 正文色，未选中的只留弱色文字，安静得多。
                            let text = if selected {
                                egui::RichText::new(label).size(13.0)
                            } else {
                                egui::RichText::new(label).size(13.0).weak()
                            };
                            // 左内边距：排进布局里，不是把框往外扩（外扩上一轮刚修掉）
                            let frame_left = ui.cursor().left();
                            ui.add_space(8.0);
                            let tab_resp = ui.add(
                                egui::Button::new(text)
                                    .frame(false)
                                    .min_size(egui::vec2(0.0, 34.0)),
                            );
                            ui.add_space(8.0);
                            // 悬停给一层很淡的底：标签没有边框，不给反馈就像死的
                            if tab_resp.hovered() && !selected {
                                ui.painter().rect_filled(
                                    tab_resp.rect,
                                    look::RADIUS,
                                    ui.visuals().widgets.hovered.bg_fill,
                                );
                            }
                            // 选中那道强调线挪到画完边框之后再画（见下面），
                            // 这样它落在框里侧，不会和边框重叠成一条粗线。
                            if widen_hit_vertical(ui, &tab_resp, 5.0, "tab").clicked() {
                                switch_to = Some(i);
                            }
                            // 关闭叉：不在当前标签上也看得见，只比正文淡一档
                            let xcolor = if selected {
                                ui.visuals().weak_text_color()
                            } else {
                                ui.visuals().gray_out(ui.visuals().weak_text_color())
                            };
                            // 关闭叉：字号 12 → 14、视觉 18×20 → 22×22，
                            // 命中区仍靠 widen_hit 撑到 44（视觉变大不能让命中区跟着占地方）。
                            let xbtn = ui.add(
                                egui::Button::new(
                                    egui::RichText::new("×").size(14.0).color(xcolor),
                                )
                                .frame(false)
                                .rounding(look::RADIUS)
                                .min_size(egui::vec2(22.0, 22.0)),
                            );
                            let x_hovered = xbtn.hovered();
                            if widen_hit(ui, xbtn, "tab-close")
                                .on_hover_text("关掉这个标签")
                                .clicked()
                            {
                                close_idx = Some(i);
                            }
                            // 右内边距 8（框内）+ 两个框之间 4（阶梯上的 4 那一档），
                            // 都排进布局；框本身不外扩。
                            ui.add_space(8.0);
                            let frame_right = ui.cursor().left();
                            ui.add_space(4.0);
                            // ---- 边框：一格一格的界限靠它，仍然不铺整块底色 ----
                            // 当初不铺底色的理由还在：浅色主题下未选中铺了底比选中还抢眼。
                            // 现在三档只靠边框的亮度分开，全部取自现有色板：
                            //   未选中 = 边框色淡下去（退到背景里）
                            //   悬停   = 边框色满亮度（提一档）
                            //   选中   = 强调色 1.5 描边 + 底下一道强调线
                            // 框的矩形 = 上一行记下的 frame_left..frame_right，
                            // 这两点已经含了「文字左边 8」与「叉号右边 8」，所以框线不会贴字，
                            // 也不需要把框往外扩。高度 24 = 行高 16 + 上下各 4，
                            // 竖直方向按按钮矩形居中，保证字不偏上不偏下。
                            const TAB_FRAME_H: f32 = 24.0;
                            let frame = egui::Rect::from_min_max(
                                egui::pos2(
                                    frame_left,
                                    tab_resp.rect.center().y - TAB_FRAME_H * 0.5,
                                ),
                                egui::pos2(
                                    frame_right,
                                    tab_resp.rect.center().y + TAB_FRAME_H * 0.5,
                                ),
                            );
                            let border_color = if selected {
                                ui.visuals().selection.stroke.color
                            } else if tab_resp.hovered() || x_hovered {
                                self.pal.code_border
                            } else {
                                alpha(self.pal.code_border, 110)
                            };
                            let stroke_w = if selected { 1.5 } else { 1.0 };
                            // 内描边：矩形先收缩半个线宽，笔画整个落在框里，一点不吃外部空间。
                            // 这样相邻两框之间的空隙就等于间距本身（8），稳定 ≥ 4。
                            ui.painter().rect_stroke(
                                frame.shrink(stroke_w * 0.5),
                                look::RADIUS,
                                egui::Stroke::new(stroke_w, border_color),
                            );
                            if selected {
                                let accent = ui.visuals().selection.stroke.color;
                                ui.painter().line_segment(
                                    [
                                        egui::pos2(frame.left() + 5.0, frame.bottom() - 2.0),
                                        egui::pos2(frame.right() - 5.0, frame.bottom() - 2.0),
                                    ],
                                    egui::Stroke::new(2.0, accent),
                                );
                            }
                        }
                    });
                    ui.add_space(5.0);
                });

            if let Some(i) = switch_to {
                self.active = i;
            }
            if let Some(i) = close_idx {
                self.close_tab(i);
            }
            ui.separator();

            let pal = self.pal;
            let active = self.active;
            let font_size = self.cfg.font_or_default();
            let marked: std::collections::HashSet<usize> =
                parse_line_range_any(&self.prov_note).into_iter().collect();
            let mut sel_range: Option<(usize, usize)> = None;
            let mut editor_id_out: Option<egui::Id> = None;
            let mut menu_at: Option<(egui::Pos2, usize, (usize, usize))> = None;
            let mut gutter_pick: Option<(usize, usize)> = None;
            let prev_sel = self.last_sel;
            // 「谁在改这个文件」：按当前标签的路径取。取不到、或路径不是这个文件，都不显示
            let agent_note = self
                .tabs
                .get(active)
                .and_then(|t| self.agent_note_for(&t.path));
            // 跳行后要滚到的那一行：先取出来（等会儿编辑区里借了 d，不能再借 self）。
            let scroll_line = self.scroll_to_line.take();
            if let Some(d) = self.tabs.get_mut(active) {
                // 面包屑：绝对路径太长，一眼抓不到「哪个文件的哪一层」。
                // 只留末三级，目录用弱色、文件名用正文色，层级之间用 › 分隔。
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let parts: Vec<String> = d
                        .path
                        .components()
                        .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_owned()))
                        .collect();
                    let keep = 3;
                    let start = parts.len().saturating_sub(keep);
                    ui.label(egui::RichText::new("…").size(13.0).weak());
                    for (i, seg) in parts[start..].iter().enumerate() {
                        if i > 0 {
                            ui.label(egui::RichText::new("›").size(13.0).weak());
                        }
                        let last = start + i + 1 == parts.len();
                        let text = egui::RichText::new(seg).size(13.0);
                        if last {
                            ui.label(text);
                        } else {
                            ui.label(text.weak());
                        }
                    }
                });
                // 「某个 Bot 正在改这个文件」：一行 28 高的细条，就在面包屑下面。
                // 只有路径正好是当前文件时才出现，别的文件在改跟这一段代码无关。
                if let Some((who, what)) = agent_note.as_ref() {
                    ui.add_space(4.0);
                    draw_agent_activity(ui, who, what);
                }
                // 磁盘上那份被别的程序改过：顶部给一条提示，能展开看并排对比，看完再选。
                if d.external {
                    let mut take_disk = false;
                    let mut keep_mine = false;
                    egui::Frame::none()
                        .fill(egui::Color32::from_rgb(0x3a, 0x2d, 0x18))
                        .inner_margin(egui::Margin::symmetric(13.0, 8.0))
                        .rounding(look::RADIUS)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("磁盘上的版本已经变了")
                                        .size(13.0)
                                        .color(egui::Color32::from_rgb(0xe8, 0xa3, 0x3d)),
                                );
                                if ui
                                    .button(if self.ext_review_open { "收起对比" } else { "查看改动" })
                                    .clicked()
                                {
                                    self.ext_review_open = !self.ext_review_open;
                                }
                                if ui.button("接受外部改动（重新载入）").clicked() {
                                    take_disk = true;
                                }
                                if ui.button("保留我的").clicked() {
                                    keep_mine = true;
                                }
                            });
                            if self.ext_review_open {
                                // 并排对比：左 = 编辑器里的版本，右 = 磁盘上的版本。
                                // 只有真的展开才读盘、才算；结果按「路径 + 两边文本指纹」
                                // 缓存，没变就不每帧重算。懒加载，平时不多花一分钱。
                                let disk_text = std::fs::read(&d.path)
                                    .ok()
                                    .map(|b| decode_bytes(&b, None).0)
                                    .unwrap_or_default();
                                let key = (
                                    hash_bytes(d.text.as_bytes()),
                                    hash_bytes(disk_text.as_bytes()),
                                );
                                let stale = match self.ext_review.as_ref() {
                                    Some(c) => c.path != d.path || c.key != key,
                                    None => true,
                                };
                                if stale {
                                    let rows = diff::diff_side_by_side(&d.text, &disk_text);
                                    let shown = diff::collapse_same(&rows, 3);
                                    self.ext_review = Some(diff::ReviewCache {
                                        path: d.path.clone(),
                                        key,
                                        rows: shown,
                                    });
                                }
                                ui.add_space(8.0);
                                if let Some(cache) = self.ext_review.as_ref() {
                                    draw_ext_review(ui, &cache.rows);
                                }
                            }
                        });
                    if take_disk {
                        self.reload_external = true;
                    }
                    if keep_mine {
                        self.keep_mine = true;
                    }
                    ui.add_space(8.0);
                }
                ui.add_space(4.0);
                // 大文件打开的第一帧：先把窗口与骨架画出来，整篇排版留到下一帧。
                // 原来这一帧要一口气排两万行，两百多毫秒什么都不显示。
                if self.defer_paint {
                    self.defer_paint = false;
                    // 这一帧没排版，滚不了：把目标行放回去，下一帧接着滚。
                    self.scroll_to_line = scroll_line;
                    log_t0();
                    frame_log("骨架帧：只画「正在准备排版…」");
                    LOG_NEXT_LAYOUT.store(true, std::sync::atomic::Ordering::Relaxed);
                    ctx.request_repaint();
                    ui.centered_and_justified(|ui| {
                        ui.label(egui::RichText::new("正在准备排版…").weak().small());
                    });
                    return;
                }
                let mut layouter = layouter_for(
                    Some(d.path.clone()),
                    pal,
                    self.wrap_code,
                    font_size,
                    self.galley_cache.clone(),
                );
                egui::ScrollArea::both().show(ui, |ui| {
                    // 行号按「显示行」画（Zed 的做法）：先留出左侧一条固定宽度的槽，
                    // 编辑器排版出来后，照着 galley 的每个视觉行画号；折行产生的续行不编号。
                    // 整块（行号槽 + 代码）包在同一个框里，行号才落在代码框内。
                    // 代码区底色与边框也来自同一张色板，跟着主题进度一起淡
                    let (code_bg, code_border) = (pal.code_bg, pal.code_border);
                    egui::Frame::none()
                        .fill(code_bg)
                        .stroke(egui::Stroke::new(1.0, code_border))
                        .rounding(look::RADIUS)
                        .inner_margin(egui::Margin::same(13.0))
                        .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        // 行号槽的宽度按「最大行号有几位」算，不写死。
                        // 写死 21 px 时，五位数（10000）只画得出后四位，看起来就像回绕成 0000——
                        // 其实数字一直是对的，是被裁掉了首位。12000 行要五位。
                        let gutter_w = gutter_width_for(ui, d.text.lines().count(), font_size);
                        let gutter_left = ui.cursor().min.x;
                        ui.allocate_space(egui::vec2(gutter_w, 0.0));
                        // 每个标签必须有自己的控件 id：egui 的 TextEditState（光标、撤销历史）
                        // 是按 id 存的，共用 id 会让 Ctrl+Z 把上一个标签的正文还原进当前文件。
                        let tab_id = ui.make_persistent_id(("editor", d.path.clone()));
                        let output = egui::TextEdit::multiline(&mut d.text)
                            .id_source(tab_id)
                            .font(egui::TextStyle::Monospace)
                            .code_editor()
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .desired_rows(28)
                            .layouter(&mut layouter)
                            .show(ui);
                        if output.response.changed() {
                            d.dirty = d.text != d.saved;
                        }
                        editor_id_out = Some(output.response.id);
                        if LOG_NEXT_LAYOUT.swap(false, std::sync::atomic::Ordering::Relaxed) {
                            frame_log("整篇排版帧：已完成，内容可以画了");
                        }
                        // 跳行后把目标行滚进可见区并居中。
                        // 位置用刚排出来的 galley 现算（折行也能对）；横向把目标点钉在
                        // 可视区中线上，居中公式在 x 轴就算出 0，长行不会被横着拽走。
                        // 动画关掉：点下去立刻到位，符合「点了就跳过去」的预期。
                        if let Some(line) = scroll_line {
                            let idx = line_start_char(&d.text, line);
                            let target = output
                                .galley
                                .pos_from_ccursor(egui::text::CCursor::new(idx))
                                .translate(output.galley_pos.to_vec2());
                            let mid_x = ui.clip_rect().center().x;
                            let line_rect = egui::Rect::from_min_max(
                                egui::pos2(mid_x, target.min.y),
                                egui::pos2(mid_x, target.max.y),
                            );
                            ui.scroll_to_rect_animation(
                                line_rect,
                                Some(egui::Align::Center),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                        // 右键：落在编辑器里就记下位置和那一行，菜单在闭包外面画。
                        if let Some(pos) = ui.input(|i| {
                            if i.pointer.secondary_released() {
                                i.pointer.interact_pos()
                            } else {
                                None
                            }
                        }) {
                            if output.response.rect.contains(pos) {
                                let c = output.galley.cursor_from_pos(pos - output.galley_pos);
                                let click_line = line_of_char(&d.text, c.ccursor.index);
                                // 右键会把光标挪到点击处、选区就没了；所以用上一帧的选区判断：
                                // 点在选区内就整段处理，点在选区外就只处理这一行。
                                let mut range = (click_line, click_line);
                                if let Some((a, b)) = prev_sel {
                                    if b > a {
                                        let f = line_of_char(&d.text, a);
                                        let t = line_of_char(&d.text, b);
                                        if click_line >= f && click_line <= t {
                                            range = (f, t);
                                        }
                                    }
                                }
                                menu_at = Some((pos, click_line, range));
                            }
                        }
                        if let Some(r) = output.cursor_range {
                            let (a, b) = (r.primary.ccursor.index, r.secondary.ccursor.index);
                            sel_range = Some((a.min(b), a.max(b)));
                        }

                        let painter = ui.painter();
                        let num_color = pal.num;
                        let orange = egui::Color32::from_rgb(0xd9, 0x8a, 0x3d);
                        let num_font = egui::FontId::monospace(font_size);
                        // 先挑出看得见的行、算出它们属于第几行，再只画这几行。
                        // 行号顺着 galley 的行顺序累加（行末尾有没有换行，galley 自己记着），
                        // 不再每行从文本头部数一遍——那是 O(行数 × 文本长度)，2 万行单帧要几秒。
                        let clip = ui.clip_rect();
                        let row_hits = visible_gutter_rows(
                            &output.galley,
                            output.galley_pos.y,
                            clip,
                            gutter_left,
                            gutter_w,
                        );
                        let mut prev_line = 0usize;
                        for (doc_line, top, h) in &row_hits {
                            let (doc_line, top, h) = (*doc_line, *top, *h);
                            if marked.contains(&doc_line) {
                                painter.rect_filled(
                                    egui::Rect::from_min_size(
                                        egui::pos2(gutter_left, top),
                                        egui::vec2(3.0, h),
                                    ),
                                    0.0,
                                    orange,
                                );
                                // 整行铺一层极淡的橙：一眼看出这段是 AI 动过的，
                                // 又不至于把代码本身压暗（照 GLM-5.4 的做法）
                                painter.rect_filled(
                                    egui::Rect::from_min_size(
                                        egui::pos2(gutter_left, top),
                                        egui::vec2(clip.right() - gutter_left, h),
                                    ),
                                    0.0,
                                    orange.gamma_multiply(0.08),
                                );
                                // 右端挂一个小角标，滚动区里也能看出「这行是 AI 写的」
                                painter.text(
                                    egui::pos2(clip.right() - 6.0, top + h / 2.0),
                                    egui::Align2::RIGHT_CENTER,
                                    "AI",
                                    egui::FontId::proportional(10.0),
                                    orange.gamma_multiply(0.9),
                                );
                            }
                            if doc_line != prev_line {
                                painter.text(
                                    egui::pos2(gutter_left + gutter_w - 4.0, top + h / 2.0),
                                    egui::Align2::RIGHT_CENTER,
                                    doc_line.to_string(),
                                    num_font.clone(),
                                    if marked.contains(&doc_line) {
                                        orange
                                    } else {
                                        num_color
                                    },
                                );
                                prev_line = doc_line;
                            }
                        }

                        // 点行号选中这一整行
                        let gutter_rect = egui::Rect::from_min_max(
                            egui::pos2(gutter_left, output.galley_pos.y),
                            egui::pos2(
                                gutter_left + gutter_w,
                                output.galley_pos.y + output.galley.size().y,
                            ),
                        );
                        let gresp = ui.interact(
                            gutter_rect,
                            egui::Id::new("editor_gutter"),
                            egui::Sense::click(),
                        );
                        if gresp.clicked() {
                            if let Some(p) = gresp.interact_pointer_pos() {
                                for (dl, top, h) in &row_hits {
                                    if p.y >= *top && p.y <= *top + *h {
                                        gutter_pick = Some(line_char_range(&d.text, *dl));
                                        break;
                                    }
                                }
                            }
                        }
                    });
                        });
                });
            }
            if let Some(s) = sel_range {
                self.last_sel = Some(s);
            }
            if let Some(id) = editor_id_out {
                self.editor_id = Some(id);
            }
            // 大纲/项目地图点了一行：等编辑器这一帧画完、拿到（可能是新标签的）编辑器 id 再跳。
            // 放在这里而不是点击那一刻：切标签后编辑器 id 会换，旧 id 跳的是上一个文件。
            if let Some(line) = self.pending_jump.take() {
                if self.editor_id.is_some() {
                    self.jump_to_line(ctx, line);
                }
            }
            if self.reload_external {
                self.reload_external = false;
                self.reload();
                if let Some(d) = self.tabs.get_mut(self.active) {
                    d.external = false;
                }
                // 看完/没看就接受了：把审阅面板收起来，下次外部改动重新从收起状态开始
                self.ext_review_open = false;
                self.ext_review = None;
                self.status = "已按磁盘上的版本重新载入".into();
            }
            if self.keep_mine {
                self.keep_mine = false;
                // 保留我的：把基线对齐到磁盘现在这一版，之后保存就是有意覆盖
                if let Some(d) = self.tabs.get_mut(self.active) {
                    d.external = false;
                    d.disk_hash = file_hash(&d.path);
                }
                self.ext_review_open = false;
                self.ext_review = None;
                self.status = "保留编辑器里的内容；下次保存会覆盖磁盘那一版".into();
            }
            if let Some((p, l, r)) = menu_at {
                self.ctx_menu = Some((p, l));
                self.ctx_range = Some(r);
            }
            if let Some((a, b)) = gutter_pick {
                if let Some(id) = self.editor_id {
                    set_caret_range(ctx, id, a, b);
                }
            }
        });
    }
}

/// 外部改动的并排对比：左「编辑器里的版本」右「磁盘上的版本」。
/// 配色沿用底部 git diff 面板那一套（绿 = 磁盘新增或改后的行，红 = 编辑器里被换掉/删掉的行），
/// 等宽 12 号字；行号各按各的版本走（左旧右新本来就是两份文件）。
fn draw_ext_review(ui: &mut egui::Ui, rows: &[diff::ShowRow]) {
    let weak = ui.visuals().weak_text_color();
    let add = look::MARK_ADD;
    let del = look::MARK_DEL;
    let text = ui.visuals().text_color();
    egui::ScrollArea::both()
        .id_source("ext-review")
        .max_height(213.0)
        .show(ui, |ui| {
            egui::Grid::new("ext-review-grid")
                .num_columns(2)
                .spacing([21.0, 2.0])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("编辑器里的版本").size(12.0).color(weak));
                    ui.label(egui::RichText::new("磁盘上的版本").size(12.0).color(weak));
                    ui.end_row();
                    for row in rows {
                        match row {
                            diff::ShowRow::Gap(n) => {
                                ui.label(
                                    egui::RichText::new(format!("⋯ 中间 {n} 行没改"))
                                        .size(12.0)
                                        .color(weak),
                                );
                                ui.label(" ");
                                ui.end_row();
                            }
                            diff::ShowRow::Pair(r) => {
                                draw_diff_cell(ui, r.left.as_ref(), r.kind, true, weak, add, del, text);
                                draw_diff_cell(ui, r.right.as_ref(), r.kind, false, weak, add, del, text);
                                ui.end_row();
                            }
                        }
                    }
                });
        });
}

/// 并排对比里的一格：行号 + 文本；按「相同 / 改了 / 只有一边」上颜色，跟 git diff 一个说法。
fn draw_diff_cell(
    ui: &mut egui::Ui,
    cell: Option<&diff::DiffCell>,
    kind: diff::DiffKind,
    is_left: bool,
    weak: egui::Color32,
    add: egui::Color32,
    del: egui::Color32,
    text: egui::Color32,
) {
    use diff::DiffKind::*;
    let (s, color) = match (cell, kind, is_left) {
        (Some(c), Same, _) => (format!("{:>4}  {}", c.no, c.text), weak),
        (Some(c), Changed, true) | (Some(c), LeftOnly, true) => {
            (format!("{:>4} − {}", c.no, c.text), del)
        }
        (Some(c), Changed, false) | (Some(c), RightOnly, false) => {
            (format!("{:>4} + {}", c.no, c.text), add)
        }
        _ => (String::new(), text),
    };
    if s.is_empty() {
        ui.label(" ");
    } else {
        ui.label(egui::RichText::new(s).monospace().size(12.0).color(color));
    }
}

