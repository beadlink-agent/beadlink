//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 左侧文件树（含收起时那条窄边）。只借用外部一个量：面板宽度上限 tree_w_now。
    pub(crate) fn draw_tree_panel(&mut self, ctx: &egui::Context, tree_w_now: f32) {
        // 左侧文件树（可整体收起：收起时只留一条窄边，点一下展开）
        if self.tree_collapsed {
            // 收起时把滚动诊断的基准清掉：否则下次展开会和很久以前的偏移比，
            // 白记一行「没人滚却动了」，把诊断搅浑。
            self.tree_scroll_prev_off = None;
            // 窄边与面板同色、不描边：否则和编辑区之间会露出一条深色缝，看着像一道黑线
            let fill = ctx.style().visuals.panel_fill;
            egui::SidePanel::left("tree_stub")
                .frame(egui::Frame::none().fill(fill))
                .resizable(false)
                .exact_width(44.0)
                .show(ctx, |ui| {
                    // 箭头要正中对齐：按面板实际宽度算位置，不用固定留白猜
                    let w = ui.available_width();
                    ui.add_space(8.0);
                    let (rect, resp) = ui.allocate_exact_size(
                        egui::vec2(w, 28.0),
                        egui::Sense::click(),
                    );
                    if resp.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            4.0,
                            ui.visuals().widgets.hovered.bg_fill,
                        );
                    }
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "\u{E76C}",
                        egui::FontId::new(
                            14.0,
                            egui::FontFamily::Name(ICON_FAMILY.into()),
                        ),
                        ui.visuals().text_color(),
                    );
                    // 原来这里直接吃 28 高的矩形：窄边整条只有这一个控件，
                    // 把命中区撑到 44×44 不会抢谁的点击，视觉仍是那个箭头。
                    let hit = widen_hit(ui, resp, "tree-stub");
                    if hit.on_hover_text("展开文件栏").clicked() {
                        self.tree_collapsed = false;
                        ctx.request_repaint();
                    }
                });
        } else {
        egui::SidePanel::left("tree")
            // 宽度固定，不跟内容走。滚轮不再参与调宽——它归列表。
            .resizable(false)
            .exact_width(tree_w_now)
            .show(ctx, |ui| {
                // 整块面板的矩形：滚轮落在标题行或筛选框上时也要能滚列表，见下面「那条缝」。
                let tree_panel_rect = ui.max_rect();
                // 顶上一行：计数在左，收起按钮在右，夹着筛选框。找文件靠打字，不靠翻。
                ui.horizontal(|ui| {
                    ui.label("文件");
                    ui.label(egui::RichText::new(format!("{} 个", self.files.len())).weak().small());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let collapse = ui.add(
                            egui::Button::new(egui::RichText::new("\u{E76B}").family(egui::FontFamily::Name(ICON_FAMILY.into())).size(13.0))
                                .frame(false)
                                .min_size(egui::vec2(VIS, VIS)),
                        );
                        if widen_hit(ui, collapse, "tree-collapse").on_hover_text("收起文件栏").clicked() {
                            self.tree_collapsed = true;
                            ctx.request_repaint();
                        }
                    });
                });
                ui.add_space(8.0);
                // 筛选框做成 44 高：命中区达标，写字也不挤
                let filter = ui.add_sized(
                    [ui.available_width(), HIT],
                    egui::TextEdit::singleline(&mut self.tree_filter)
                        .hint_text("筛选：打字即过滤，回车打开第一条，Esc 清空")
                        .desired_width(f32::INFINITY),
                );
                let filtering = !self.tree_filter.trim().is_empty();
                if filter.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.tree_filter.clear();
                }
                // 筛选时把筛选框清掉的状态另算一遍，免得回车用旧值
                let q = self.tree_filter.trim().to_lowercase();
                // 只在名字上匹配：路径匹配会把整目录都带出来，反而更难找
                // 空白处右键：先把整块面板登记成可右键，再画行——
                // 后画的在上层，所以点在行上时行自己先吃到事件，空白处才落到这里。
                // 面板不再占整块区域抢右键（就是它把行的右键吃掉了）。
                // 空白处的菜单挪到「最后一行之下」那条矩形上，见 ScrollArea 之后。
                let mut blank_act = TreeMenuAct::default();
                let probe = tree_probe_on();
                if probe {
                    // 持续重绘才量得到帧间隔；平时程序是「有事才画」，空闲没有 dt 可比
                    ctx.request_repaint();
                }
                // 筛选时忽略折叠状态，否则命中的文件藏在收起的目录里看不见
                let collapsed = if filtering {
                    std::collections::HashSet::new()
                } else {
                    self.collapsed_dirs.clone()
                };
                let key = TreeKey {
                    root: self.root.clone(),
                    gen: self.files_gen,
                    filter: q.clone(),
                    collapsed,
                };
                let rebuild = self.tree_key.as_ref() != Some(&key);
                let root = self.root.clone();
                let active_path = self.tabs.get(self.active).map(|d| d.path.clone());
                let t_work = std::time::Instant::now();
                let rows: Vec<TreeRow> = if rebuild {
                    let shown_files: Vec<PathBuf> = if q.is_empty() {
                        self.files.clone()
                    } else {
                        self.files
                            .iter()
                            .filter(|p| {
                                p.file_name()
                                    .and_then(|s| s.to_str())
                                    .map(|n| n.to_lowercase().contains(&q))
                                    .unwrap_or(false)
                            })
                            .cloned()
                            .collect()
                    };
                    let built = build_tree_rows(&self.root, &shown_files, &self.dirs, &key.collapsed);
                    self.tree_key = Some(key);
                    built
                } else {
                    // 借出去画，画完放回来：不复制 2 万行的 PathBuf，也不跟可变借用打架
                    std::mem::take(&mut self.tree_rows)
                };
                if probe {
                    tree_probe_end(t_work, rebuild, self.files.len(), rows.len());
                }
                if filter.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    // 回车打开第一条命中的文件：打完字直接回车，手不离键盘。
                    // 取行列表里的第一条文件行——跟屏幕上看到的一致，也省得为回车多留一份筛选清单。
                    let first = rows.iter().find_map(|r| match r {
                        TreeRow::File(p, _) => Some(p.clone()),
                        _ => None,
                    });
                    if let Some(p) = first {
                        self.open(p);
                        ctx.request_repaint();
                    }
                }
                // 只渲染看得见的那几行：几千个文件的项目不该每帧铺几千个标签
                // 行高按间距阶梯取 44：文件树是主要找东西的地方，宁可可见行数少一些，也不让人在一堆挤在一起的名字里找。
                // 行高取阶梯上的 34：比 44 紧一档，文件多的时候不至于翻页。
                // 代价是行本身的命中区 34 高，低于 44 的硬规矩——这是按「更紧凑」的取舍。
                let row_h = 34.0;
                let guide = self.pal.guide;
                let mut pick: Option<PathBuf> = None;
                let mut toggle: Option<PathBuf> = None;
                // 最后画出来的那一行的底边：它下面的区域才算「空白」
                let mut last_row_bottom = f32::MIN;
                // 行级命中区要按「面板整行」算。别用滚动内容 ui 的 max_rect：
                // 那个只到最宽那一行的右边，行右边就点不着——真机上就是这么漏的。
                let panel_left = ui.max_rect().left();
                let panel_w = ui.available_width();
                // ---- 文件树的键盘导航（口径见 docs\界面\璧合改版-20261202.md §4.3）----
                // ↑↓ 按可见行走（跟主流 IDE 一致，比「只在本层」好用），
                // → 收起时展开、展开时进第一个子项，← 展开时折叠、其余情况回父项，
                // Enter 打开/展开，Home/End 到首尾，Esc 把焦点交还编辑器。
                let row_count = rows.len();
                if self.tree_sel.map(|i| i >= row_count).unwrap_or(false) {
                    self.tree_sel = None;
                }
                let mut nav_open: Option<PathBuf> = None;
                let mut nav_toggle: Option<PathBuf> = None;
                let mut nav_delete: Option<PathBuf> = None;
                let sel_before_keys = self.tree_sel;
                if self.tree_focus && row_count > 0 {
                    let k = ui.input(|i| {
                        [
                            i.key_pressed(egui::Key::ArrowUp),
                            i.key_pressed(egui::Key::ArrowDown),
                            i.key_pressed(egui::Key::ArrowLeft),
                            i.key_pressed(egui::Key::ArrowRight),
                            i.key_pressed(egui::Key::Home),
                            i.key_pressed(egui::Key::End),
                            i.key_pressed(egui::Key::Enter),
                            i.key_pressed(egui::Key::Escape),
                            i.key_pressed(egui::Key::F2),
                            i.key_pressed(egui::Key::Delete),
                        ]
                    });
                    if k[7] {
                        self.tree_focus = false;
                    }
                    // F2 重命名、Delete 删除：都针对树里选中的那一行。
                    // 删除照旧走 ask_delete 的二次确认，键盘这条路不另开捷径。
                    if let Some(i) = self.tree_sel {
                        if let Some(row) = rows.get(i) {
                            let target = match row {
                                TreeRow::Dir(p, _, _) => p.clone(),
                                TreeRow::File(p, _) => p.clone(),
                            };
                            if k[8] {
                                self.rename_target = Some(target.clone());
                                let name = target
                                    .file_name()
                                    .and_then(|s| s.to_str())
                                    .unwrap_or("")
                                    .to_string();
                                self.raise(Overlay::Dialog);
                                self.dialog = FileDialog {
                                    open: true,
                                    kind: DlgKind::Rename,
                                    value: name,
                                    hint: "新名字（只改名字，不改目录）".into(),
                                    err: None,
                                };
                                self.dialog_focus = true;
                            }
                            if k[9] {
                                nav_delete = Some(target.clone());
                            }
                        }
                    }
                    if k[0] {
                        self.tree_sel = Some(self.tree_sel.unwrap_or(row_count).saturating_sub(1));
                    }
                    if k[1] {
                        self.tree_sel = Some(match self.tree_sel {
                            Some(i) => (i + 1).min(row_count - 1),
                            None => 0,
                        });
                    }
                    if k[4] {
                        self.tree_sel = Some(0);
                    }
                    if k[5] {
                        self.tree_sel = Some(row_count - 1);
                    }
                    if self.tree_focus {
                        if let Some(i) = self.tree_sel {
                            let depth_of = |j: usize| match &rows[j] {
                                TreeRow::Dir(_, d, _) => *d,
                                TreeRow::File(_, d) => *d,
                            };
                            match &rows[i] {
                                TreeRow::Dir(p, d, closed) => {
                                    if (k[2] && !*closed) || (k[3] && *closed) || k[6] {
                                        nav_toggle = Some(p.clone());
                                    } else if k[3] && !*closed {
                                        // 展开着的时候 → 进第一个子项
                                        if i + 1 < row_count && depth_of(i + 1) > *d {
                                            self.tree_sel = Some(i + 1);
                                        }
                                    } else if k[2] {
                                        // ← 回父项：往上找第一个层级更浅的行
                                        let mut j = i;
                                        while j > 0 {
                                            j -= 1;
                                            if depth_of(j) < *d {
                                                self.tree_sel = Some(j);
                                                break;
                                            }
                                        }
                                    }
                                }
                                TreeRow::File(p, d) => {
                                    if k[6] {
                                        nav_open = Some(p.clone());
                                    }
                                    if k[2] {
                                        let mut j = i;
                                        while j > 0 {
                                            j -= 1;
                                            if depth_of(j) < *d {
                                                self.tree_sel = Some(j);
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                // 键盘把选中行挪动了：状态栏跟上、落盘跟上（以前只有鼠标点才更新）
                if self.tree_sel != sel_before_keys {
                    if let Some(i) = self.tree_sel {
                        if let Some(row) = rows.get(i) {
                            let p = match row {
                                TreeRow::Dir(p, _, _) => p.clone(),
                                TreeRow::File(p, _) => p.clone(),
                            };
                            self.status = p
                                .strip_prefix(&self.root)
                                .unwrap_or(&p)
                                .display()
                                .to_string();
                        }
                    }
                    self.persist_tree_state();
                }
                // 树跟随当前标签：切了标签就把树滚到那个文件并亮起来。
        // **不自动展开整条路径**——那会把用户自己摆好的展开状态冲掉。
        {
            let now_path = self.tabs.get(self.active).map(|d| d.path.clone());
            if !self.tree_follow_ready {
                // 第一帧只记住「现在是谁」，不当作切换——否则会把刚恢复的选中行冲掉
                self.tree_follow_ready = true;
                self.last_active_path = now_path;
            } else if now_path != self.last_active_path {
                match now_path.clone() {
                    // 这里必须把 last_active_path 一起更新掉：它表示「上一个停在哪个文件」。
                    // 只排一次跟随、却不更新它，下一帧还会被判成「切了标签」，
                    // 于是一帧一次「滚到选中行」——日志里几百行 who=sel-jump 就是这么来的。
                    Some(p) => {
                        self.tree_reveal = Some(p.clone());
                        self.last_active_path = Some(p);
                    }
                    None => self.last_active_path = None,
                }
            }
        }
        // 启动恢复与切换跟随都走这里：行在就选中并滚过去，不在就算了（绝不展开）
        if let Some(want) = self.tree_reveal.clone() {
            let found = rows.iter().position(|r| match r {
                TreeRow::Dir(p, _, _) => p == &want,
                TreeRow::File(p, _) => p == &want,
            });
            if let Some(i) = found {
                // 选中没变就不滚：跟随只该在「真的换了目标」时动一次。
                // 每帧都排一次滚动，滚轮一滚就被拉回去，看上去就是抽搐。
                if self.tree_sel != Some(i) {
                    self.tree_scroll_to_sel = true;
                }
                self.tree_sel = Some(i);
                self.status = want
                    .strip_prefix(&self.root)
                    .unwrap_or(&want)
                    .display()
                    .to_string();
                // 这里**不许**动 last_active_path：它只表示「上一个切到的标签」。
                // 一旦被恢复出来的选中行改写，下一帧就会误判成切了标签，把选中行冲回去。
            }
            self.tree_reveal = None;
        }
        let sel_row = if self.tree_focus { self.tree_sel } else { None };
                // 鼠标点了哪一行：点完把键盘选择跟焦点同步过去，接着按方向键就能上下走
                let mut clicked_row: Option<usize> = None;
                // 复制一份再进闭包：闭包里要可变借用 self，直接读 self.git 会打架
                let git_marks = self.git.marks.clone();
                let mut menu_new_dir: Option<std::path::PathBuf> = None;
                let mut menu_delete: Option<std::path::PathBuf> = None;
                // 行上的右键菜单先攒在这里，出循环统一执行
                let mut row_act = TreeMenuAct::default();
                // 刚建完目录：这一帧把树滚到选中那一行，否则它可能停在视野外，
                // 用户点了「新建文件夹」却看不到结果。
                let scroll_to_sel = self.tree_scroll_to_sel;
                let mut scrolled = false;
                // ---- 滚动抽搐诊断：只记，不改行为 ----
                // 要回答的问题是「谁在改滚动偏移」。这一帧先记下用户实际给的滚轮增量，
                // 画完再拿滚动区自己的偏移和上一帧比：没收到滚轮却变了，就是程序自己在动。
                let scroll_in = ui.input(|i| (i.raw_scroll_delta, i.smooth_scroll_delta));
                // 行宽的最小/最大值：选中描边如果让行宽变了，横向滚动条就会忽隐忽现，
                // 纵向滚动条跟着来回顶——这是「抽搐」最典型的成因，所以把两个极值都记下来。
                let mut row_w_min = f32::INFINITY;
                let mut row_w_max = 0.0f32;
                // 刚建完目录：直接把滚动位置放到那一行附近。用 scroll_to_rect 在虚拟化列表里
                // 不一定能落到位，这里按「行号 × 行高」算偏移，确定性更好。
                let mut area = egui::ScrollArea::vertical();
                if self.tree_scroll_to_sel {
                    if let Some(i) = self.tree_sel {
                        let off = (i as f32 * row_h - 120.0).max(0.0);
                        area = area.vertical_scroll_offset(off);
                    }
                    self.tree_scroll_to_sel = false;
                }
                let sa = area.show_rows(ui, row_h, rows.len(), |ui, range| {
                    for (offset, row) in rows[range.clone()].iter().enumerate() {
                        let abs = range.start + offset;
                        // 下一行的层级：比本行浅（或没有下一行）说明本行是这个父级最后一个孩子，
                        // 父级那根引导线到这里收口，不再往下延伸。
                        let next_depth = rows.get(abs + 1).map(|r| match r {
                            TreeRow::Dir(_, d, _) => *d,
                            TreeRow::File(_, d) => *d,
                        });
                        let depth_now = match row {
                            TreeRow::Dir(_, d, _) => *d,
                            TreeRow::File(_, d) => *d,
                        };
                        let ends_here = match next_depth {
                            Some(nd) => nd < depth_now,
                            None => true,
                        };
                        let (depth, is_dir, closed, path) = match row {
                            TreeRow::Dir(p, d, c) => (*d, true, *c, p.clone()),
                            TreeRow::File(p, d) => (*d, false, false, p.clone()),
                        };
                        let rel = path.strip_prefix(&root).unwrap_or(&path);
                        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("?");
                        // 「选中」只有一处来源：这一帧的 tree_sel 行号（见 selected_row_path）。
                        // 填充色与描边都从它算，所以不可能再各指一行。
                        // 落盘那份 cfg.tree_sel 只在行号还没有时兜第一帧，不再参与画。
                        let sel_path =
                            selected_row_path(self.tree_sel, &rows, &self.cfg.tree_sel);
                        let selected = sel_path.as_deref() == Some(path.as_path());
                        // 整行按面板宽度画死，名字超宽就截断。行宽绝不超过面板，
                        // 面板宽度才不会被内容来回推。
                        let row_w = ui.available_width();
                        row_w_min = row_w_min.min(row_w);
                        row_w_max = row_w_max.max(row_w);
                        let indent = 8.0 + depth as f32 * 28.0;
                        let text_w = (row_w - indent - 8.0).max(24.0);
                        // 刚建完目录：滚到这一行，否则它可能停在视野外
                        if scroll_to_sel && sel_row == Some(abs) {
                            let r = egui::Rect::from_min_size(
                                ui.cursor().min,
                                egui::vec2(row_w, row_h),
                            );
                            ui.scroll_to_rect(r, Some(egui::Align::Center));
                            scrolled = true;
                        }
                        // 这一行的顶边：整行矩形要用它。放在 horizontal 之前取，
                        // 里面已经加了缩进与间距，取里面的坐标会偏。
                        let row_top = ui.cursor().top();
                        last_row_bottom = (row_top + row_h).max(last_row_bottom);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            // 层级引导线：每往里一层一条竖线，最后一级收成拐角，
                            // 像资源管理器那样指到这一行上。
                            let cur = ui.cursor();
                            let painter = ui.painter().with_clip_rect(ui.clip_rect());
                            // 引导线要与行内容同一条基线：每往里一层刚好缩进 21，
                            // 竖线就画在祖先那一层的起点上，末级再折一段横向指向本行内容。
                            // 上一版横段只伸出 10，比内容起点短了半格，看着像飘着的。
                            // 步长要明显大于「文件夹中心到行起点」的 21.5，否则末级那段横线只剩几个像素，
                            // 看起来就是一根直到底的竖线。30 让横段留出约 16 像素，拐角才看得出来。
                            const STEP: f32 = 28.0;
                            const BASE: f32 = 8.0;
                            // 往上多画半格：第一根线要接到父级那一行里去，
                            // 只从本行顶开始画，看起来和上面的文件夹是断开的。
                            let top = cur.top() - 6.0;
                            let bottom = cur.top() + row_h;
                            let mid = cur.top() + row_h / 2.0;
                            // 竖线贴着「子级内容起点」走，离文件名只留 6px：
                            // 太靠左会像浮在空处，贴着内容才看得出层级归属。
                            const GUIDE_GAP: f32 = 6.0;
                            let stroke = egui::Stroke::new(1.0, guide);
                            for lvl in 0..depth {
                                // 第 lvl 层的线，落在第 lvl+1 层内容起点前 GUIDE_GAP 处
                                let x = cur.left() + indent - GUIDE_GAP
                                    - (depth - 1 - lvl) as f32 * STEP;
                                // 外层（还有子级的）竖线接满整行，保证整列连续；
                                // 最内层是「这一行自己的归属线」，画到行中间拐弯就停，
                                // 再往下延伸会多出一截没有意义的竖笔画。
                                if lvl + 1 == depth {
                                    // 本行的归属线：竖线到行中间，横线接向内容
                                    let end = cur.left() + indent - 2.0;
                                    let stop = if ends_here { mid } else { bottom };
                                    painter.add(egui::Shape::line(
                                        vec![
                                            egui::pos2(x, top),
                                            egui::pos2(x, stop),
                                        ],
                                        stroke,
                                    ));
                                    painter.add(egui::Shape::line_segment(
                                        [egui::pos2(x, mid), egui::pos2(end, mid)],
                                        stroke,
                                    ));
                                } else {
                                    painter.add(egui::Shape::line_segment(
                                        [egui::pos2(x, top), egui::pos2(x, bottom)],
                                        stroke,
                                    ));
                                }
                            }
                            ui.add_space(indent);
                            let name_font = egui::FontId::proportional(15.0);
                            if is_dir {
                                // 目录行照文件管理器的排法：折叠箭头 → 文件夹图标 → 名字，
                                // 展开与收起用两张不同的文件夹图标（E838 / E8B7）。
                                let (rect, resp) = ui
                                    .allocate_exact_size(egui::vec2(text_w, row_h), egui::Sense::click());
                                if selected {
                                    ui.painter().rect_filled(
                                        rect,
                                        4.0,
                                        ui.visuals().selection.bg_fill,
                                    );
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        4.0,
                                        ui.visuals().widgets.hovered.bg_fill,
                                    );
                                }
                                let weak = ui.visuals().weak_text_color();
                                let strong = ui.visuals().text_color();
                                // 文件夹用一点冷蓝，比正文亮一档：既有别于文件，
                                // 又不占用「橙色＝AI 改过」这个语义色。
                                let folder_color = self.pal.folder;
                                let painter = ui.painter();
                                let mut x = rect.left() + 2.0;
                                // 箭头不再用 ▸/▾ 字形：这两个符号在部分字体里缺字，
                                // 会渲染成方块。自己画三角形，任何机器上都一样。
                                {
                                    let cc = egui::pos2(x + 4.0, rect.center().y);
                                    let r = 4.0;
                                    let pts = if closed {
                                        vec![
                                            egui::pos2(cc.x - r * 0.6, cc.y - r),
                                            egui::pos2(cc.x + r * 0.8, cc.y),
                                            egui::pos2(cc.x - r * 0.6, cc.y + r),
                                        ]
                                    } else {
                                        vec![
                                            egui::pos2(cc.x - r, cc.y - r * 0.6),
                                            egui::pos2(cc.x + r, cc.y - r * 0.6),
                                            egui::pos2(cc.x, cc.y + r * 0.8),
                                        ]
                                    };
                                    painter.add(egui::Shape::convex_polygon(pts, weak, egui::Stroke::NONE));
                                }
                                x += 12.0;
                                draw_folder(painter, x, rect.center().y, folder_color);
                                x += 19.0;
                                let shown =
                                    fit_text(ui, name, rect.right() - x - 4.0, name_font.clone());
                                painter.text(
                                    egui::pos2(x, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    shown,
                                    name_font,
                                    strong,
                                );
                                // 键盘选中的那一行描一圈：树里没有别的地方能表示「焦点在这」。
                                // 已经画了选中底色的行不再描边——两个状态同指一行时，
                                // 底＋边叠在一起看着比别处重，正是「两行都像选中」那种观感的来源之一。
                                if sel_row == Some(abs) && !selected {
                                    ui.painter().rect_stroke(
                                        rect,
                                        4.0,
                                        egui::Stroke::new(
                                            1.5,
                                            ui.visuals().selection.stroke.color,
                                        ),
                                    );
                                }
                                // 三角、点选、右键都交给行级的那个 interact（见 horizontal 之后），
                                // 这里只负责画。以前整行只有文字那一块能吃点击，
                                // 行内空白就漏到了面板的「空白菜单」上。
                                let _ = &resp;
                            } else {
                                // 文件行的字比目录行小一档（13）：层级越低越轻，
                                // 目录名字撑住结构，文件名退到第二层。
                                let file_font = egui::FontId::proportional(13.0);
                                let icon_font = egui::FontId::new(
                                    12.0,
                                    egui::FontFamily::Name(ICON_FAMILY.into()),
                                );
                                let icon_w = 18.0;
                                let (irect, _) = ui.allocate_exact_size(
                                    egui::vec2(icon_w, row_h),
                                    egui::Sense::hover(),
                                );
                                ui.painter().text(
                                    irect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "\u{E7C3}",
                                    icon_font,
                                    ui.visuals().weak_text_color(),
                                );
                                let (trect, tresp) = ui.allocate_exact_size(
                                    egui::vec2((text_w - icon_w).max(24.0), row_h),
                                    egui::Sense::click(),
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        trect,
                                        4.0,
                                        ui.visuals().selection.bg_fill,
                                    );
                                } else if tresp.hovered() {
                                    ui.painter().rect_filled(
                                        trect,
                                        4.0,
                                        ui.visuals().widgets.hovered.bg_fill,
                                    );
                                }
                                let shown =
                                    fit_text(ui, name, trect.width() - 8.0, file_font.clone());
                                ui.painter().text(
                                    egui::pos2(trect.left() + 4.0, trect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    shown.clone(),
                                    file_font.clone(),
                                    ui.visuals().text_color(),
                                );
                                // git 标记：跟着文件名后面走，隔 8 像素。
                                // 之前贴死在行尾，短文件名下面会空出一大段，看着像没连上。
                                let rel_key = rel.to_string_lossy().replace('\\', "/");
                                if let Some(&m) = git_marks.get(&rel_key) {
                                    let color = match m {
                                        'M' => look::MARK_MOD,
                                        'A' => look::MARK_ADD,
                                        'D' => look::MARK_DEL,
                                        _ => ui.visuals().weak_text_color(),
                                    };
                                    let name_w = ui.fonts(|f| {
                                        f.layout_no_wrap(
                                            shown.clone(),
                                            file_font.clone(),
                                            egui::Color32::WHITE,
                                        )
                                        .size()
                                        .x
                                    });
                                    let mx = (trect.left() + 4.0 + name_w + 8.0)
                                        .min(trect.right() - 12.0);
                                    ui.painter().text(
                                        egui::pos2(mx, trect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        m.to_string(),
                                        egui::FontId::proportional(13.0),
                                        color,
                                    );
                                }
                                // 同上：有选中底色就不再描边，一行只留一种「像选中」的样子
                                if sel_row == Some(abs) && !selected {
                                    ui.painter().rect_stroke(
                                        trect,
                                        4.0,
                                        egui::Stroke::new(
                                            1.5,
                                            ui.visuals().selection.stroke.color,
                                        ),
                                    );
                                }
                                // 右键菜单：建在当前这一层（文件就用它所在的目录）。
                                // sense 已经是 click，secondary 也能进来。
                                let target_dir = if is_dir {
                                    path.clone()
                                } else {
                                    path.parent()
                                        .map(|p| p.to_path_buf())
                                        .unwrap_or_else(|| root.clone())
                                };
                                // 删除针对的是这一行本身（文件或文件夹）
                                let target_path = path.clone();
                                // 点选与右键同样交给行级 interact；这里只留一句悬停提示。
                                // target_dir / target_path 下面行级那段会重新算，这里不重复。
                                let _ = (&target_path, &target_dir, tresp);
                            }
                        });
                        // ---- 行级命中：整行矩形（内容左边缘 → 右边缘）----
                        // 画完之后再注册，所以它压在行内那些文字块上面：
                        // 点文字、点行内空白、点缩进区，落到的都是这一行。
                        let row_rect = egui::Rect::from_min_max(
                            egui::pos2(panel_left, row_top),
                            egui::pos2(panel_left + panel_w, row_top + row_h),
                        );
                        let resp = ui.interact(
                            row_rect,
                            egui::Id::new(("tree-row", abs)),
                            egui::Sense::click(),
                        );
                        if resp.clicked() || resp.double_clicked() {
                            key_log(&format!(
                                "TREE_PTR click={} double={} row={abs} dir={is_dir} path={}",
                                resp.clicked(),
                                resp.double_clicked(),
                                rel.display()
                            ));
                        }
                        // 右键菜单的目标：目录就是它自己，文件是它所在的目录
                        let menu_dir = if is_dir {
                            path.clone()
                        } else {
                            path.parent()
                                .map(|p| p.to_path_buf())
                                .unwrap_or_else(|| root.clone())
                        };
                        let can_del = may_delete(&self.root_for_menu(), &path).is_ok();
                        let menu_target = path.clone();
                        resp.context_menu(|ui| {
                            tree_menu(
                                ui,
                                Some(menu_target.clone()),
                                is_dir,
                                rel.display().to_string(),
                                can_del,
                                menu_dir.clone(),
                                &mut row_act,
                            );
                        });
                        let resp = resp.on_hover_text(if is_dir {
                            "点一下收起或展开".to_string()
                        } else {
                            rel.display().to_string()
                        });
                        if resp.clicked() {
                            clicked_row = Some(abs);
                            // 命中结果记在这里：只有松开那一刻 egui 才肯说点中了谁。
                            // 和 TREE_PRESS 配对读——那一条给几何位置，这一条给真正的落点。
                            if let Some(p) = resp.interact_pointer_pos() {
                                tree_log(&format!(
                                    "TREE_HIT pos=({:.0},{:.0}) row={abs} dir={is_dir}",
                                    p.x, p.y
                                ));
                            }
                            // 单击就执行：文件打开、目录展开/收起（见 RowClick 的注释）。
                            // 不再等 double_clicked()：它要求两下落在同一个控件上，
                            // 而第一次点击会滚动/刷新，第二下的落点常常就换了行。
                            match row_click_action(is_dir) {
                                RowClick::ToggleDir => toggle = Some(path.clone()),
                                RowClick::OpenFile => pick = Some(path.clone()),
                            }
                        }
                    }
                });
                // 空白处右键：只认「最后一行之下」那条矩形，行上的位置一律交给行自己。
                // 这样两者在几何上互不重叠，不依赖绘制顺序谁在上层。
                if sa.inner_rect.height() > 1.0 {
                    let top = if last_row_bottom.is_finite() {
                        last_row_bottom
                    } else {
                        sa.inner_rect.top()
                    };
                    let blank = egui::Rect::from_min_max(
                        egui::pos2(sa.inner_rect.left(), top.max(sa.inner_rect.top())),
                        sa.inner_rect.max,
                    );
                    if blank.height() > 1.0 {
                        let blank_resp = ui.interact(
                            blank,
                            ui.id().with("tree-blank"),
                            egui::Sense::click(),
                        );
                        let new_at = self.selected_dir_or_root();
                        blank_resp.context_menu(|ui| {
                            tree_menu(
                                ui,
                                None,
                                false,
                                String::new(),
                                true,
                                new_at.clone(),
                                &mut blank_act,
                            );
                        });
                    }
                }
                // ---- 那条缝：指针在标题行、筛选框上时，把滚轮转给列表 ----
                // egui 只让「指针落在其上」的那个滚动区吃滚轮。可用户不会先对准列表再滚：
                // 指针放在「文件 N 个」那行或筛选框上一滚没反应，第一反应就是卡了，
                // 界面上也没有任何提示说「请往下移一点」。
                // 所以面板内、列表外的滚轮，这里手动转给列表，并把这个增量消费掉，
                // 免得同一个增量又被别的滚动区吃一次（那会滚两倍）。
                //
                // 消费掉之后有一条是**刻意**的：列表已经到顶或到底时，增量被吃、列表不动，
                // 用户会觉得「滚了没反应」。这里的取舍是**不把增量还回去**——指针停在文件
                // 面板上，滚轮就只作用于文件面板，到头就停；不还，是因为一还就会出现
                // 「我在树下滚，编辑区却动了」这种更糟的错位。要改这条先想清楚这一点。
                if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
                    let wheel_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if wheel_y != 0.0 && tree_panel_rect.contains(p) && !sa.inner_rect.contains(p)
                    {
                        // 上限按内容尺寸算：转发也要能在两端停住，不能越滚越出界
                        let max_off = (sa.content_size.y - sa.inner_rect.height()).max(0.0);
                        let id = sa.id;
                        ui.data_mut(|d| {
                            let st = d.get_persisted_mut_or_default::<egui::containers::scroll_area::State>(id);
                            st.offset.y = (st.offset.y - wheel_y).clamp(0.0, max_off);
                        });
                        ui.input_mut(|i| {
                            i.smooth_scroll_delta.y = 0.0;
                            i.raw_scroll_delta.y = 0.0;
                        });
                        // 下一帧日志用：这次偏移的变化是面板转发造成的，不是没人给
                        self.tree_scroll_fwd_pending = true;
                        ctx.request_repaint();
                    }
                }
                // ---- 滚动抽搐诊断：每帧记一行（有变化就记，平静时每 15 帧记一行心跳）----
                // off=滚动区当前偏移，dy=比上一帧差多少，in=这一帧收到的滚轮增量，
                // content/view=内容与视口尺寸，hbar/vbar=横向是否溢出、纵向是否在滚，
                // row_w=这一帧行宽的极值，who=这次偏移变化是谁引起的：
                //   input=滚轮给的，sel-jump=「滚到选中行」那一下，unknown=没人给却自己动了。
                {
                    use std::sync::atomic::{AtomicU64, Ordering};
                    static SF: AtomicU64 = AtomicU64::new(0);
                    let f = SF.fetch_add(1, Ordering::Relaxed) + 1;
                    let pass = ctx.cumulative_pass_nr();
                    let off_now = sa.state.offset;
                    let content = sa.content_size;
                    let view = sa.inner_rect.size();
                    // 同一趟绘制里比不出东西（读到的「上一帧」就是这一趟自己），直接跳过。
                    let prev = match self.tree_scroll_prev_off {
                        Some((p, o)) if p != pass => Some(o),
                        _ => None,
                    };
                    let moved = prev.map(|p| (p - off_now).length() > 0.01).unwrap_or(false);
                    let dy = prev.map(|p| off_now.y - p.y).unwrap_or(0.0);
                    let hbar = content.x > view.x + 0.5;
                    let vbar = content.y > view.y + 0.5;
                    let raw = scroll_in.0.y.abs() + scroll_in.0.x.abs();
                    let smooth = scroll_in.1.y.abs() + scroll_in.1.x.abs();
                    // 指针在哪儿、在不在文件树的滚动区里——这两条是「滚轮到了却没滚动」
                    // 唯一缺的证词：egui 只给「指针落在滚动区上」的那个滚动区吃滚轮，
                    // 指针若落在编辑区或窗口外，滚轮事件照收，偏移一点不动。
                    let ptr = ctx.input(|i| i.pointer.hover_pos());
                    let hover = ptr.map(|p| sa.inner_rect.contains(p)).unwrap_or(false);
                    let win = ptr
                        .map(|p| ctx.screen_rect().contains(p))
                        .unwrap_or(false);
                    let who = if raw > 0.0 {
                        "input"
                    } else if self.tree_scroll_fwd_pending {
                        // 上一帧把滚轮从面板上半截转给了列表，偏移的变化记在这一趟
                        "panel-fwd"
                    } else if smooth > 0.0 {
                        // 平滑量的尾巴：滚轮事件已经过去了，这一帧只是在衰减。
                        // 以前把这种帧也记成 input，看着像「滚轮一直在来」，会把人带偏。
                        "sm-tail"
                    } else if scroll_to_sel {
                        "sel-jump"
                    } else if moved {
                        "unknown"
                    } else {
                        "idle"
                    };
                    if moved || raw > 0.0 || scroll_to_sel || f % 15 == 0 {
                        scroll_log(&format!(
                            "SCROLL f={f} pass={pass} off=({:.1},{:.1}) dy={dy:.1} in=({:.1},{:.1}) smooth_y={:.1} content=({:.1},{:.1}) view=({:.1},{:.1}) hbar={} vbar={} rows={} row_h={row_h:.0} row_w=({:.1},{:.1}) panel_w={panel_w:.1} ptr=({:.0},{:.0}) hover={} win={} sel={:?} focus={} to_sel={} scrolled={} who={who}",
                            off_now.x,
                            off_now.y,
                            scroll_in.0.x,
                            scroll_in.0.y,
                            scroll_in.1.y,
                            content.x,
                            content.y,
                            view.x,
                            view.y,
                            if hbar { 1 } else { 0 },
                            if vbar { 1 } else { 0 },
                            rows.len(),
                            row_w_min,
                            row_w_max,
                            ptr.map(|p| p.x).unwrap_or(-1.0),
                            ptr.map(|p| p.y).unwrap_or(-1.0),
                            if hover { 1 } else { 0 },
                            if win { 1 } else { 0 },
                            self.tree_sel,
                            self.tree_focus,
                            scroll_to_sel,
                            if scrolled { 1 } else { 0 },
                        ));
                    }
                    self.tree_scroll_prev_off = Some((pass, off_now));
                    self.tree_scroll_fwd_pending = false;
                }
                // ---- 点击诊断：滚动区里每一次左键按下都记一条，不管有没有命中 ----
                // 为什么加这一条：原来的 TREE_PTR 只在「点中了行」时才写；而「点不动」
                // 恰恰是没点中任何行，最需要证据的时候日志一片空白。
                // 这里只记录、不改任何行为：按下、换算行号、报命中结果。
                if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                    if ui.input(|i| i.pointer.primary_pressed()) && sa.inner_rect.contains(pos) {
                        // 行间距要和 show_rows 用的一致：它按「行高 + 项间距」铺行
                        let pitch = row_h + ui.spacing().item_spacing.y;
                        let off_y = sa.state.offset.y;
                        // 第 0 行的顶边在「滚动区顶 - 偏移」，所以先减顶边再加偏移
                        let rel = pos.y - sa.inner_rect.top() + off_y;
                        let idx_f = (rel / pitch).floor();
                        let idx = if idx_f >= 0.0 { idx_f as usize } else { usize::MAX };
                        let in_range = idx_f >= 0.0 && idx < rows.len();
                        // 这里**不写命中结果**：egui 的「点中了谁」要等松开那一刻才算出来，
                        // 按下这一帧 `clicked_row` 还是空的。以前这里写 hit=上一帧的值，
                        // 真手单击时上一帧什么都没点，于是每一次点击都记成 hit=none——
                        // 最需要它说话的地方在撒谎。命中看配对的 TREE_HIT 那一条。
                        tree_log(&format!(
                            "TREE_PRESS pos=({:.0},{:.0}) off={off_y:.1} row_h={row_h:.0} pitch={pitch:.1} idx={idx} in_range={}",
                            pos.x,
                            pos.y,
                            if in_range { 1 } else { 0 }
                        ));
                    }
                }
                if scrolled {
                    self.tree_scroll_to_sel = false;
                }
                if let Some(p) = menu_delete {
                    self.ask_delete(p);
                    ctx.request_repaint();
                }
                // 右键菜单的动作：空白处那份与行上那份合并执行
                for act in [blank_act, row_act] {
                    if let Some(p) = act.copy {
                        ctx.copy_text(p);
                    }
                    if let Some(p) = act.reveal {
                        // 失败必须留痕：状态栏说一句，别让「点了没反应」成为唯一现象
                        if let Err(e) = reveal_in_explorer(&p) {
                            self.status = e;
                        }
                    }
                    if let Some(p) = act.rename {
                        let name = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string();
                        self.rename_target = Some(p);
                        self.raise(Overlay::Dialog);
                        self.dialog = FileDialog {
                            open: true,
                            kind: DlgKind::Rename,
                            value: name,
                            hint: "新名字（只改名字，不改目录）".into(),
                            err: None,
                        };
                        self.dialog_focus = true;
                    }
                    if let Some(p) = act.delete {
                        self.ask_delete(p);
                    }
                    if let Some(p) = act.open {
                        if p.is_dir() {
                            // 目录的「打开」就是展开并选中
                            self.collapsed_dirs.remove(&p);
                            self.tree_reveal = Some(p);
                        } else {
                            self.open(p);
                        }
                        ctx.request_repaint();
                    }
                    if let Some(dir) = act.new_dir {
                        self.open_new_dir_dialog(dir);
                        ctx.request_repaint();
                    }
                    if let Some(dir) = act.new_file {
                        self.open_new_file_dialog(dir);
                        ctx.request_repaint();
                    }
                }
                if let Some(dir) = menu_new_dir {
                    self.open_new_dir_dialog(dir);
                    ctx.request_repaint();
                }
                if let Some(p) = pick {
                    self.open(p);
                    // 状态是这一步才改的，而这一帧已经画完了；不主动要一帧，
                    // 画面会停在旧状态，直到下一次输入（比如鼠标移进来）才刷新。
                    ctx.request_repaint();
                }
                if let Some(d) = toggle {
                    if !self.collapsed_dirs.remove(&d) {
                        self.collapsed_dirs.insert(d);
                    }
                    ctx.request_repaint();
                }
                if let Some(p) = nav_delete {
                    self.ask_delete(p);
                    ctx.request_repaint();
                }
                // 键盘走出来的动作：跟鼠标点出来的是同一套，不再另写一份
                if let Some(i) = clicked_row {
                    self.tree_sel = Some(i);
                    self.tree_focus = true;
                    // 鼠标与键盘走同一条：tree_sel 变了才写状态栏与配置。
                    // 这里在赋值之后，存下去的就是刚点中的那一行。
                    if let Some(row) = rows.get(i) {
                        let p = match row {
                            TreeRow::Dir(p, _, _) => p.clone(),
                            TreeRow::File(p, _) => p.clone(),
                        };
                        self.status = p
                            .strip_prefix(&self.root)
                            .unwrap_or(&p)
                            .display()
                            .to_string();
                    }
                    self.persist_tree_state();
                }
                if let Some(d) = nav_toggle {
                    if !self.collapsed_dirs.remove(&d) {
                        self.collapsed_dirs.insert(d);
                    }
                    ctx.request_repaint();
                }
                if let Some(p) = nav_open {
                    self.open(p);
                    ctx.request_repaint();
                }
                // 行放回缓存：下一帧键没变就直接用
                self.tree_rows = rows;
            });
        }
    }
}
