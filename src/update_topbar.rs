//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 顶栏：三组图标按宽度预算收进「更多」，点中的格子（top_press）与动作（top_act）
    /// 都在本函数里就地执行——两样都是自画自用，不用往外传。不借用外层任何局部量。
    pub(crate) fn draw_top_bar(&mut self, ctx: &egui::Context) {
        let mut top_act: Option<TopAct> = None;
        // 顶栏点中的那一格：宽窗是图标、窄窗是「更多」菜单里的行，落到同一处执行
        let mut top_press: Option<TopSlot> = None;
        egui::TopBottomPanel::top("top")
            .frame(
                egui::Frame::none()
                    .fill(self.pal.bg)
                    .inner_margin(egui::Margin::symmetric(13.0, 4.0)),
            )
            .show(ctx, |ui| {
            // 无边框窗口的拖动要自己实现：整条顶栏先铺一层拖动感应区，
            // 按钮在这之后添加，位置重叠时 egui 让后加的控件优先，按钮照旧可点。
            let bar = ui.interact(
                ui.max_rect(),
                ui.id().with("topbar_drag"),
                egui::Sense::click_and_drag(),
            );
            if bar.drag_started() {
                let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                if maxed {
                    // 最大化时先把窗口还原；本帧不发拖动，松手再拖一次即可移动
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
            }
            if bar.double_clicked() {
                let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
            }
            ui.horizontal(|ui| {
                // 品牌标记：不再是「璧合」两个字，用程序自己的图标，和任务栏一致
                if let Some(tex) = &self.brand_tex {
                    let sz = 22.0;
                    ui.add(egui::Image::new((tex.id(), egui::vec2(sz, sz))));
                    ui.add_space(8.0);
                }
                ui.add_space(13.0);

                // ---- 顶栏三组：组1 文件 / 组2 视图工具 / 组3 窗口控制 ----
                // 布点顺序固定（TopSlot::GROUP1 / GROUP2），谁收起由 KEEP_ORDER 决定。
                // 硬约束：保存、打开、设置、三个窗口按钮在任何宽度下都在明面上；
                // 组内按 13 排开、组间留弹性空隙；命中区一律 44，收起来的从「更多」里点得到。
                let run_on = self.bottom == Some(BottomView::Run);
                let ai_on = self.right == Some(RightView::Ai);
                let dark_mode = self.dark_mode;
                let run_w = text_button_width(ui, "运行");
                let ai_w = text_button_width(ui, "AI");
                // 先扣掉右边不会收的那几样：三个窗口按钮 + 设置 + 「更多」+ 两条分隔 + 最小空隙。
                // 注意：`ui.available_width()` 是**品牌已经画完之后**的剩余宽度，
                // 品牌宽度不能再扣一次——第一版就是这么多扣了 43，960 下白白多收起好几格。
                let right_fixed = (HIT + TOP_GAP) * 4.0 + TOP_SEP * 2.0 + 21.0;
                // 保存与打开永远在明面上，它们也先扣掉，剩下的才拿去分给可收起的格子
                let always_w = (HIT + TOP_GAP) * 2.0;
                let budget = ui.available_width() - right_fixed - always_w;
                let keep = fit_top_slots(budget, run_w, ai_w);
                let mut pressed: Option<TopSlot> = None;
                // 收起来的格子：一个都不许消失，全进「更多」
                let hidden: Vec<TopSlot> = TopSlot::GROUP1
                    .iter()
                    .chain(TopSlot::GROUP2.iter())
                    .copied()
                    .filter(|s| !s.always_on_screen() && !keep.contains(s))
                    .collect();
                // 布点诊断：宽度或留下的格子一变就记一条。
                // 为什么要它：截图数不出准数（缩放、DPR 都会骗眼睛），
                // 「960 宽到底留了哪几格、预算多少」得由程序自己报。
                let bucket = ui.available_width() as i32;
                if self.top_probe.as_ref() != Some(&(bucket, keep.clone())) {
                    self.top_probe = Some((bucket, keep.clone()));
                    tree_log(&format!(
                        "TOPBAR avail={bucket} right_fixed={right_fixed:.0} always={always_w:.0} budget={budget:.0} keep={} hidden={}",
                        keep.len(),
                        hidden.len()
                    ));
                }

                // 组1
                for slot in TopSlot::GROUP1 {
                    if !keep.contains(&slot) && !slot.always_on_screen() {
                        continue;
                    }
                    // 删除与「地图/刷新/重读」之间一条分隔：文件操作与看/导航分开
                    if slot == TopSlot::Map {
                        ui.separator();
                    }
                    if top_slot_button(ui, slot, run_on, ai_on, dark_mode).clicked() {
                        pressed = Some(slot);
                    }
                }

                // 组2 + 组3 从右边往左排：组2 贴着设置，左组与它们之间那段空白就是弹性空隙
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // 组3 窗口控制：永远不收起（收了窗口就没法关）
                    if window_button(ui, "\u{E8BB}", "关闭").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                    if window_button(
                        ui,
                        if maxed { "\u{E923}" } else { "\u{E922}" },
                        if maxed { "还原窗口" } else { "最大化" },
                    )
                    .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maxed));
                    }
                    if window_button(ui, "\u{E921}", "最小化").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    ui.separator();
                    // 设置：同样不收起——它是一切被收起来的东西的回头路
                    if icon_button(ui, "\u{E713}", "设置").clicked() {
                        self.raise(Overlay::Settings);
                        self.show_settings = true;
                    }
                    ui.separator();
                    // 组2：从右往左画，所以倒着发，视觉上才是 搜索 → 大纲 → 主题 → 运行 → AI
                    for slot in TopSlot::GROUP2.iter().rev() {
                        if !keep.contains(slot) {
                            continue;
                        }
                        if top_slot_button(ui, *slot, run_on, ai_on, dark_mode).clicked() {
                            pressed = Some(*slot);
                        }
                    }
                    // 「更多」：跟其它图标走同一套绘制（icon_button），不单独给它写样式。
                    // 菜单用 egui 的 popup 挂在它下面；点菜单里的项会顺手把 popup 关掉。
                    if !hidden.is_empty() {
                        let more_tip =
                            format!("更多：这个宽度下放不下的 {} 个按钮都在这里", hidden.len());
                        let more = icon_button(ui, "\u{E712}", &more_tip);
                        let popup_id = egui::Id::new("top-more-popup");
                        if more.clicked() {
                            ui.memory_mut(|m| m.toggle_popup(popup_id));
                        }
                        egui::popup::popup_below_widget(
                            ui,
                            popup_id,
                            &more,
                            egui::PopupCloseBehavior::CloseOnClick,
                            |ui| {
                                // 弹层默认跟着按钮的 44 宽走，菜单项会被挤成一字一行。
                                // 给它一个下限，按最长的那个标签放得下就够。
                                ui.set_min_width(190.0);
                                for (title, group) in [
                                    ("文件", &TopSlot::GROUP1[..]),
                                    ("视图与工具", &TopSlot::GROUP2[..]),
                                ] {
                                    if !group.iter().any(|s| hidden.contains(s)) {
                                        continue;
                                    }
                                    ui.label(egui::RichText::new(title).weak().small());
                                    for slot in group {
                                        // 菜单行用树右键菜单同一套 menu_item：
                                        // 悬停才上底色，没有常驻边框——跟全程序其它菜单一致。
                                        if hidden.contains(slot)
                                            && menu_item(ui, slot.label(), "", 190.0, true)
                                                .clicked()
                                        {
                                            pressed = Some(*slot);
                                        }
                                    }
                                    ui.separator();
                                }
                            },
                        );
                    }
                    // 组1 与组2 之间的那条分隔放在这里：视觉上是右簇的最左端
                    ui.separator();
                });
                // 点中的那一格立刻交给唯一的执行处，宽窗点图标与窄窗点菜单走的是同一段
                if let Some(slot) = pressed {
                    top_press = Some(slot);
                }
            });
        });

        // 顶栏每一格的行为只此一处：宽窗点图标、窄窗点「更多」里的行，都落到这里。
        // 以前这些副作用散在顶栏那段闭包里，收进菜单就得再抄一份，抄一次错一次。
        match top_press {
            Some(TopSlot::Save) => self.save(),
            Some(TopSlot::Open) => {
                self.raise(Overlay::QuickOpen);
                self.quick_open = true;
                self.quick_query.clear();
            }
            Some(TopSlot::SaveAs) => {
                self.dialog = FileDialog {
                    open: true,
                    kind: DlgKind::SaveAs,
                    value: String::new(),
                    hint: "另存为的相对路径，如 notes/a.rs；原文件不动".into(),
                    err: None,
                };
                self.dialog_focus = true;
            }
            Some(TopSlot::SaveAll) => {
                let (n, bad) = self.save_all();
                self.status = if bad.is_empty() {
                    format!("全部保存：存了 {n} 个")
                } else {
                    format!("存了 {n} 个，{} 个失败：{}", bad.len(), bad.join("；"))
                };
            }
            Some(TopSlot::NewFile) => top_act = Some(TopAct::NewFile),
            Some(TopSlot::NewDir) => top_act = Some(TopAct::NewDir),
            Some(TopSlot::Rename) => top_act = Some(TopAct::Rename),
            Some(TopSlot::Delete) => top_act = Some(TopAct::Delete),
            Some(TopSlot::Map) => top_act = Some(TopAct::Map),
            Some(TopSlot::Refresh) => top_act = Some(TopAct::Refresh),
            Some(TopSlot::Reload) => top_act = Some(TopAct::Reload),
            Some(TopSlot::Search) => {
                // 换一次搜索就把上一次的结果清掉：留着旧关键词与旧结果，
                // 会让人以为眼前这几行是这一轮搜出来的。
                self.search = SearchState::default();
                self.bottom = if self.bottom == Some(BottomView::Search) {
                    None
                } else {
                    Some(BottomView::Search)
                };
            }
            Some(TopSlot::Outline) => {
                // 右轨三选一：开着大纲就收起，开着别的就换过来。
                self.right = if self.right == Some(RightView::Outline) {
                    None
                } else {
                    Some(RightView::Outline)
                };
            }
            Some(TopSlot::Theme) => {
                // 只改「目标」，不动这一帧的颜色：真正的应用在下一帧最开头统一做。
                // 过渡已经在走时，这次点击只把目标记下，等这一段走完再走向它。
                self.dark_mode = !self.dark_mode;
                if self.theme_anim.is_none() {
                    let to = if self.dark_mode { 1.0 } else { 0.0 };
                    self.theme_anim = Some((self.theme_t, to, std::time::Instant::now()));
                }
                ctx.request_repaint();
            }
            Some(TopSlot::Run) => {
                let on = self.bottom == Some(BottomView::Run);
                self.bottom = if on { None } else { Some(BottomView::Run) };
            }
            Some(TopSlot::Ai) => {
                let on = self.right == Some(RightView::Ai);
                self.right = if on { None } else { Some(RightView::Ai) };
            }
            None => {}
        }

        // 顶栏动作统一在这里执行：宽窗走图标、窄窗走菜单，行为只有一份
        match top_act {
            Some(TopAct::NewFile) => {
                self.dialog_parent = None;
                self.dialog = FileDialog {
                    open: true,
                    kind: DlgKind::New,
                    value: String::new(),
                    hint: "相对路径，如 src/app/main.rs，中间目录会一起建".into(),
                    err: None,
                };
            }
            Some(TopAct::NewDir) => {
                // 建在「右键点的那一层」或「当前选中的目录」里；都没有就建在根下。
                let parent = self
                    .dir_menu_target
                    .take()
                    .unwrap_or_else(|| self.selected_dir_or_root());
                self.open_new_dir_dialog(parent);
            }
            Some(TopAct::Rename) => {
                self.rename_target = None;
                if let Some(d) = self.tabs.get(self.active) {
                    self.dialog = FileDialog {
                        open: true,
                        kind: DlgKind::Rename,
                        value: d
                            .path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string(),
                        hint: "新文件名（只改名字，不改目录）".into(),
                        err: None,
                    };
                }
            }
            Some(TopAct::Delete) => {
                // 按当前选中的对象删：树里选了文件夹就删文件夹，选了文件就删文件，
                // 什么都没选才退回「当前标签页那个文件」。
                let target = self
                    .dir_menu_target
                    .take()
                    .or_else(|| self.selected_path_or_active())
                    .or_else(|| self.tabs.get(self.active).map(|d| d.path.clone()));
                if let Some(p) = target {
                    self.ask_delete(p);
                }
            }
            Some(TopAct::Map) => {
                // 地图是「点开时现扫」：文件改过以后旧地图会指到错的行，重扫一次最省心。
                self.right = if self.right == Some(RightView::Map) {
                    None
                } else {
                    let (files, info) = build_map(&self.files);
                    self.map = MapState { files, info };
                    Some(RightView::Map)
                };
            }
            Some(TopAct::Refresh) => {
                self.refresh();
                self.status = "文件树已刷新".into();
            }
            Some(TopAct::Reload) => {
                self.reload();
            }
            None => {}
        }
    }
}
