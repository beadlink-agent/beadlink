//! 界面控件小工具：命中区扩宽、图标/文字按钮、菜单行、顶栏槽位、大纲树控件、排版工具。
//! 从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

pub(crate) fn widen_hit(ui: &mut egui::Ui, resp: egui::Response, tag: &str) -> egui::Response {
    let w = HIT.max(resp.rect.width());
    let h = HIT.max(resp.rect.height());
    if (w - resp.rect.width()).abs() < 0.5 && (h - resp.rect.height()).abs() < 0.5 {
        return resp;
    }
    let rect = egui::Rect::from_center_size(resp.rect.center(), egui::vec2(w, h));
    ui.interact(rect, resp.id.with(tag), egui::Sense::click())
}

/// 只把命中区上下各撑开 `extra`，左右不动，视觉一点不变。
/// 标签条给标签留了上下各 5 的空白，这条空白就是给命中区的——补进去正好 44，
/// 又不会像四面一起长那样去抢隔壁控件。
pub(crate) fn widen_hit_vertical(ui: &mut egui::Ui, resp: &egui::Response, extra: f32, tag: &str) -> egui::Response {
    let rect = resp.rect.expand2(egui::vec2(0.0, extra));
    ui.interact(rect, resp.id.with(tag), egui::Sense::click())
}

/// 大纲与项目地图共用的小三角折叠箭头。
/// 不用 ▸/▾ 字形：和文件树同一个原因——这两个字符在部分字体里缺字会画成方块。
pub(crate) fn sym_fold_button(ui: &mut egui::Ui, open: bool) -> bool {
    sym_fold_button_at(ui, open).0
}

/// 同 sym_fold_button，但连箭头自己的矩形一起带出来：
/// 大纲整行可点的时候要把箭头那一小块挖掉，点它只折叠、不跳行。
pub(crate) fn sym_fold_button_at(ui: &mut egui::Ui, open: bool) -> (bool, egui::Rect) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(14.0, 22.0), egui::Sense::click());
    let c = rect.center();
    let r = 4.0;
    let pts = if open {
        vec![
            egui::pos2(c.x - r, c.y - r * 0.6),
            egui::pos2(c.x + r, c.y - r * 0.6),
            egui::pos2(c.x, c.y + r * 0.8),
        ]
    } else {
        vec![
            egui::pos2(c.x - r * 0.6, c.y - r),
            egui::pos2(c.x + r * 0.8, c.y),
            egui::pos2(c.x - r * 0.6, c.y + r),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(pts, ui.visuals().weak_text_color(), egui::Stroke::NONE));
    (resp.clicked(), rect)
}

/// 大纲符号行的命中区：整行矩形，若这一行有折叠箭头且折叠生效，就把箭头那一小块挖掉。
/// 返回 1 块（无箭头，或筛选时箭头不生效 → 整行都算）或 2 块（箭头左、箭头右）。
/// 拆开是为了「点行里任意位置（缩进、徽标、名字、行号、右侧空白）都算点这一行」，
/// 同时「点箭头只折叠」；两块几何上互不重叠，不靠控件叠放顺序决定谁吃到点击。
/// 纯函数，单测直接量它。
pub(crate) fn sym_row_hit_rects(
    row: egui::Rect,
    arrow: Option<egui::Rect>,
    fold_active: bool,
) -> Vec<egui::Rect> {
    match (arrow, fold_active) {
        (Some(a), true) => {
            let mut v = Vec::new();
            if a.left() - row.left() > 0.5 {
                v.push(egui::Rect::from_min_max(
                    row.min,
                    egui::pos2(a.left(), row.max.y),
                ));
            }
            if row.right() - a.right() > 0.5 {
                v.push(egui::Rect::from_min_max(
                    egui::pos2(a.right(), row.min.y),
                    row.max,
                ));
            }
            v
        }
        _ => vec![row],
    }
}

/// 大纲与项目地图共用的符号行：缩进 → 折叠箭头 → 类型徽标 → 名字 → 行号。
/// `fold` 是折叠键集合（键是「前缀 + 下标」的路径，不按行号——文本一改行号就错位）；
/// `cur_key` 是光标所在符号的键（只在大纲里传；地图恒为 None）。
/// 筛选时全部展开：筛到的方法不许藏在收起的父节点下面。
/// 返回被点中的行号（1 起）。
pub(crate) fn sym_tree_ui(
    ui: &mut egui::Ui,
    syms: &[outline::Sym],
    prefix: &str,
    depth: usize,
    needle: &str,
    fold: &mut std::collections::HashSet<String>,
    cur_key: Option<&str>,
) -> Option<usize> {
    let mut picked = None;
    for (i, s) in syms.iter().enumerate() {
        if !needle.is_empty() && !outline::sym_visible(s, needle) {
            continue;
        }
        let key = format!("{prefix}{i}");
        let has_kids = !s.children.is_empty();
        let open = if !needle.is_empty() {
            true
        } else {
            !fold.contains(&key)
        };
        let weak = ui.visuals().weak_text_color();
        let row_left = ui.cursor().min.x;
        let row_w = ui.available_width();
        // 箭头自己的矩形（有子项才有）：整行点击要把它挖掉，点箭头只折叠。
        let mut arrow_rect: Option<egui::Rect> = None;
        let row = ui.horizontal(|ui| {
            ui.add_space(4.0 + depth as f32 * 13.0);
            if has_kids {
                let (clicked, rect) = sym_fold_button_at(ui, open);
                arrow_rect = Some(rect);
                if clicked && needle.is_empty() {
                    if fold.contains(&key) {
                        fold.remove(&key);
                    } else {
                        fold.insert(key.clone());
                    }
                }
            } else {
                ui.add_space(14.0);
            }
            ui.add_sized(
                [18.0, 20.0],
                egui::Label::new(egui::RichText::new(s.kind.badge()).size(12.0).color(weak)),
            )
            .on_hover_text(s.kind.label());
            let is_cur = cur_key == Some(key.as_str());
            let text = if is_cur {
                egui::RichText::new(&s.name).size(13.0).strong()
            } else {
                egui::RichText::new(&s.name).size(13.0)
            };
            // 名字只负责画与高亮；点击归下面那条整行命中区统一接——
            // 点名字、徽标、行号、缩进或右侧空白都算点这一行（以前只挂在名字上）。
            ui.selectable_label(is_cur, text)
                .on_hover_text(s.kind.label());
            ui.label(egui::RichText::new(s.line.to_string()).size(12.0).color(weak));
        });
        // 整行命中：横向从行首铺到栏右边，竖向取这一行的高度。
        // 画完再注册，所以它压在行内那些标签上面，落在行里哪一处都算。
        // 折叠箭头那一小块挖掉（点它只折叠）；筛选时全部展开、箭头不生效，
        // 那一块也归整行。两个命中区几何上不重叠，不靠谁压谁。
        let row_rect = egui::Rect::from_min_max(
            egui::pos2(row_left, row.response.rect.top()),
            egui::pos2(row_left + row_w, row.response.rect.bottom()),
        );
        let mut row_hit = false;
        for (k, rect) in sym_row_hit_rects(row_rect, arrow_rect, needle.is_empty())
            .into_iter()
            .enumerate()
        {
            let r = ui.interact(
                rect,
                egui::Id::new(("sym-row", &key, k)),
                egui::Sense::click(),
            );
            row_hit |= r.on_hover_text(s.kind.label()).clicked();
        }
        if row_hit {
            picked = Some(s.line);
        }
        if has_kids && open {
            if let Some(line) =
                sym_tree_ui(ui, &s.children, &format!("{key}."), depth + 1, needle, fold, cur_key)
            {
                picked.get_or_insert(line);
            }
        }
    }
    picked
}

/// 项目地图里一个文件命中筛选吗：文件名命中，或它下面有命中的符号。
pub(crate) fn map_file_matches(f: &MapFile, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let name = f.path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    name.contains(needle) || f.syms.iter().any(|s| outline::sym_visible(s, needle))
}

/// 顶栏里那些低频操作：宽的时候平铺成图标，窄的时候收进「更多」菜单，
/// 两种情况走同一套动作，免得改了两处行为不一致。
#[derive(Clone, Copy)]
pub(crate) enum TopAct { NewFile, NewDir, Rename, Delete, Map, Refresh, Reload }

/// 同一个颜色只改透明度（不新造色相）。
/// 「未选中的边框」就是这么来的：边框色淡下去，退到背景里，而不是另配一个灰度。
pub(crate) fn alpha(c: egui::Color32, a: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// 键盘聚焦时画一圈描边：egui 没有 CSS 那种 :focus-visible，
/// 只能靠 has_focus()。键盘 Tab 走一圈时，至少能看见当前落在哪个控件上。
pub(crate) fn focus_ring(ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect) {
    if !resp.has_focus() {
        return;
    }
    let color = ui.visuals().selection.stroke.color;
    ui.painter()
        .rect_stroke(rect.expand(2.0), 4.0, egui::Stroke::new(1.5, color));
}

/// 画一个图标按钮：所有图标统一 14 号字，视觉 28×28 的格子，命中区 44×44。
/// 免得大小不一看起来像拼凑的。悬停给出中文说明。
pub(crate) fn icon_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(HIT, HIT), egui::Sense::click());
    let vis = egui::Rect::from_center_size(rect.center(), egui::vec2(VIS, VIS));
    let accent = ui.visuals().widgets.hovered.bg_fill;
    let painter = ui.painter();
    if resp.is_pointer_button_down_on() {
        painter.rect_filled(vis, 4.0, ui.visuals().widgets.active.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(vis, 4.0, accent);
    }
    painter.text(
        vis.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::new(look::ICON, egui::FontFamily::Name(ICON_FAMILY.into())),
        ui.visuals().text_color(),
    );
    focus_ring(ui, &resp, vis);
    resp.on_hover_text(tip)
}

/// 窗口右上角的最小化 / 最大化 / 关闭：系统标题栏拆掉后得自己画。
/// 命中区同样 44×44，但只画一个 26 高的浅底，别在标题栏上压出一排大色块。
pub(crate) fn window_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(HIT, HIT), egui::Sense::click());
    let vis = egui::Rect::from_center_size(rect.center(), egui::vec2(34.0, 26.0));
    let painter = ui.painter();
    if resp.is_pointer_button_down_on() {
        painter.rect_filled(vis, 4.0, ui.visuals().widgets.active.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(vis, 4.0, ui.visuals().widgets.hovered.bg_fill);
    }
    painter.text(
        vis.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::new(12.0, egui::FontFamily::Name(ICON_FAMILY.into())),
        ui.visuals().text_color(),
    );
    focus_ring(ui, &resp, vis);
    resp.on_hover_text(tip)
}

/// 一条菜单项：整行可点、悬停整行高亮、快捷键靠右。照 Windows 菜单的排法。
pub(crate) fn menu_item(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    width: f32,
    enabled: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, 28.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, 3.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let color = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    painter.text(
        egui::pos2(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(13.0),
        color,
    );
    if !shortcut.is_empty() {
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            shortcut,
            egui::FontId::proportional(12.0),
            ui.visuals().weak_text_color(),
        );
    }
    if enabled {
        focus_ring(ui, &resp, rect);
    }
    resp
}

/// 顶栏里的文字按钮：同上，命中区 44、视觉 28，选中与悬停靠底色区分。
pub(crate) fn text_button(ui: &mut egui::Ui, label: &str, tip: &str, selected: bool) -> egui::Response {
    let font = egui::FontId::proportional(12.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, ui.visuals().text_color());
    let w = (galley.size().x + 20.0).max(44.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, HIT), egui::Sense::click());
    let vis = egui::Rect::from_center_size(rect.center(), egui::vec2(w, VIS));
    let painter = ui.painter();
    if resp.is_pointer_button_down_on() {
        painter.rect_filled(vis, 4.0, ui.visuals().widgets.active.bg_fill);
    } else if selected {
        painter.rect_filled(vis, 4.0, ui.visuals().selection.bg_fill);
    } else if resp.hovered() {
        painter.rect_filled(vis, 4.0, ui.visuals().widgets.hovered.bg_fill);
    }
    painter.galley(
        vis.center() - galley.size() / 2.0,
        galley,
        ui.visuals().text_color(),
    );
    focus_ring(ui, &resp, vis);
    resp.on_hover_text(tip)
}


/// text_button 会占多宽，先算出来才知道还塞不塞得下。
pub(crate) fn text_button_width(ui: &egui::Ui, label: &str) -> f32 {
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    (galley.size().x + 20.0).max(44.0)
}

// ---------------------------------------------------------------------------
// 顶栏：三组、按剩余宽度收起
// ---------------------------------------------------------------------------

/// 顶栏上的一格。
///
/// **画在哪**由 GROUP1 / GROUP2 决定，**先收谁**由 KEEP_ORDER 决定，两件事分开写：
/// 混在一起的话，窗口一拉窄图标就会跳位置，人会找不到自己刚用的那个。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TopSlot {
    Save,
    Open,
    SaveAs,
    SaveAll,
    NewFile,
    NewDir,
    Rename,
    Delete,
    Map,
    Refresh,
    Reload,
    Search,
    Outline,
    Theme,
    Run,
    Ai,
}

impl TopSlot {
    /// 组1 文件类：从左往右的排法。删除后面有一条分隔，和「看/导航」分开。
    pub(crate) const GROUP1: [TopSlot; 11] = [
        TopSlot::Save,
        TopSlot::Open,
        TopSlot::SaveAs,
        TopSlot::SaveAll,
        TopSlot::NewFile,
        TopSlot::NewDir,
        TopSlot::Rename,
        TopSlot::Delete,
        TopSlot::Map,
        TopSlot::Refresh,
        TopSlot::Reload,
    ];
    /// 组2 视图工具：从左往右的排法。
    pub(crate) const GROUP2: [TopSlot; 5] = [
        TopSlot::Search,
        TopSlot::Outline,
        TopSlot::Theme,
        TopSlot::Run,
        TopSlot::Ai,
    ];
    /// 收起的先后：这张表从「最该留下」排到「最先收」。
    ///
    /// 按「用得多不多」重排过（2026-12-10 第二版）：上一版按「哪一组」排，
    /// 结果 1300 宽时搜索已经进了菜单、而另存为还占着位置——那是错的。
    /// 现在的顺序：搜索 → 大纲 → 主题 → 运行 → AI → 新建文件 → 八个低频文件操作
    /// （重命名、新建文件夹、全部保存、另存为、删除、项目地图、刷新、重读，越靠后越先收）。
    /// **保存与打开不在这张表里**——它们在任何宽度下都留在明面上，
    /// 跟设置、窗口控制一样不参与预算判断（设置是改回一切的入口）。
    pub(crate) const KEEP_ORDER: [TopSlot; 14] = [
        TopSlot::Search,
        TopSlot::Outline,
        TopSlot::Theme,
        TopSlot::Run,
        TopSlot::Ai,
        TopSlot::NewFile,
        TopSlot::Rename,
        TopSlot::NewDir,
        TopSlot::SaveAll,
        TopSlot::SaveAs,
        TopSlot::Delete,
        TopSlot::Map,
        TopSlot::Refresh,
        TopSlot::Reload,
    ];

    /// 这一格要多宽。图标格是 44 的命中区；「运行」「AI」是文字按钮，比图标宽一点。
    pub(crate) fn width(self, run_w: f32, ai_w: f32) -> f32 {
        match self {
            TopSlot::Run => run_w,
            TopSlot::Ai => ai_w,
            _ => HIT,
        }
    }

    /// 永远留在明面上的格子：保存与打开是最高频的两个，再窄也不收。
    /// 它们不在 KEEP_ORDER 里，所以预算判断都跳过它们——用这一条统一认。
    pub(crate) fn always_on_screen(self) -> bool {
        matches!(self, TopSlot::Save | TopSlot::Open)
    }

    /// 组1 里「地图」前面有一条分隔，它是这条分隔的代价。归到某一格上算，免得重复扣。
    pub(crate) fn extra(self) -> f32 {
        if self == TopSlot::Map {
            TOP_SEP
        } else {
            0.0
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            TopSlot::Save => "保存",
            TopSlot::Open => "打开…",
            TopSlot::SaveAs => "另存为…",
            TopSlot::SaveAll => "全部保存",
            TopSlot::NewFile => "新建文件…",
            TopSlot::NewDir => "新建文件夹…",
            TopSlot::Rename => "重命名当前文件…",
            TopSlot::Delete => "删除",
            TopSlot::Map => "项目地图",
            TopSlot::Refresh => "刷新文件树",
            TopSlot::Reload => "从磁盘重读当前文件",
            TopSlot::Search => "全项目搜索",
            TopSlot::Outline => "当前文件大纲",
            TopSlot::Theme => "切换深色 / 浅色",
            TopSlot::Run => "运行",
            TopSlot::Ai => "AI 面板",
        }
    }
}

/// 顶栏格子之间的间距：取设计阶梯上的 8（基准档）。
/// 试过 13：视觉更松，但 1920 宽下连「运行」也会被挤进菜单——工具栏的密度优先。
pub(crate) const TOP_GAP: f32 = 8.0;
/// 一条分隔的真实代价：它自己占一个间距宽，两侧各再吃一个间距。
pub(crate) const TOP_SEP: f32 = 24.0;

/// 按预算决定哪些格子留在明面上。
///
/// 判据不是「窗口多宽」，是「扣掉品牌、窗口控制、设置和最小空隙之后还剩多少」——
/// 宽窗窄窗的差别都在这一笔减法里，剩下的才拿来放可收起的格子。
/// 从 KEEP_ORDER 头往尾放，**装不下就停**：这张表是「从最先收到最后收」的全序，
/// 所以留下的永远是一段前缀，不会出现「窄的挤进去、宽的（运行）反倒被跳过」这种跳位。
pub(crate) fn fit_top_slots(budget: f32, run_w: f32, ai_w: f32) -> Vec<TopSlot> {
    let mut left = budget;
    let mut keep = Vec::new();
    for slot in TopSlot::KEEP_ORDER {
        let need = slot.width(run_w, ai_w) + TOP_GAP + slot.extra();
        if need > left {
            break;
        }
        left -= need;
        keep.push(slot);
    }
    keep
}

/// 画顶栏的一格。图标、提示、选中态都只在这里定义一次：
/// 窗口宽时它画成图标，窄时同一个格子被收进「更多」菜单，行为不会再写第二份。
pub(crate) fn top_slot_button(
    ui: &mut egui::Ui,
    slot: TopSlot,
    run_on: bool,
    ai_on: bool,
    dark_mode: bool,
) -> egui::Response {
    match slot {
        TopSlot::Save => icon_button(ui, "\u{E74E}", "保存（Ctrl+S）"),
        TopSlot::Open => icon_button(ui, "\u{E838}", "打开（Ctrl+P）"),
        TopSlot::SaveAs => icon_button(ui, "\u{E74E}", "另存为"),
        TopSlot::SaveAll => icon_button(ui, "\u{E8C8}", "全部保存（所有改了没存的标签）"),
        TopSlot::NewFile => icon_button(ui, "\u{E710}", "新建文件"),
        TopSlot::NewDir => icon_button(ui, "\u{E8F4}", "新建文件夹"),
        TopSlot::Rename => icon_button(ui, "\u{E8AC}", "重命名当前文件"),
        TopSlot::Delete => icon_button(ui, "\u{E74D}", "删除（当前选中的文件或文件夹）"),
        TopSlot::Map => icon_button(ui, "\u{E81E}", "项目地图"),
        TopSlot::Refresh => icon_button(ui, "\u{E72C}", "刷新文件树"),
        TopSlot::Reload => icon_button(ui, "\u{E777}", "从磁盘重读当前文件"),
        TopSlot::Search => icon_button(ui, "\u{E721}", "全项目搜索（Ctrl+Shift+F）"),
        TopSlot::Outline => icon_button(ui, "\u{E8FD}", "当前文件大纲（再点一下收起）"),
        TopSlot::Theme => icon_button(
            ui,
            "\u{E706}",
            if dark_mode {
                "切换到浅色"
            } else {
                "切换到深色"
            },
        ),
        TopSlot::Run => text_button(ui, "运行", "运行命令与项目命令", run_on),
        TopSlot::Ai => text_button(ui, "AI", "AI 面板：解释、注释、修改", ai_on),
    }
}


/// 「某个 Bot 正在这个文件里工作」的一条细提示：28 高、静态。
/// 不闪、不呼吸、不抢焦点、不自动滚动，点了也没动作——它只是一块告示牌。
pub(crate) fn draw_agent_activity(ui: &mut egui::Ui, who: &str, what: &str) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 28.0),
        // 只是告示，不吃点击：不该从代码区手里抢走任何一次点击
        egui::Sense::hover(),
    );
    let v = ui.visuals().clone();
    ui.painter().rect_filled(rect, look::RADIUS, v.faint_bg_color);
    // 左边一道 3 宽的强调条：静态色块，不用动效也能看出「这里有人在动」
    ui.painter().rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 4.0),
            egui::vec2(3.0, rect.height() - 8.0),
        ),
        look::RADIUS,
        v.selection.bg_fill,
    );
    let font = egui::FontId::proportional(13.0);
    let name_galley = ui.fonts(|f| f.layout_no_wrap(who.to_owned(), font.clone(), v.text_color()));
    let name_w = name_galley.size().x;
    let text_h = name_galley.size().y;
    let mut x = rect.left() + 13.0;
    ui.painter().galley(
        egui::pos2(x, rect.center().y - text_h / 2.0),
        name_galley,
        v.text_color(),
    );
    x += name_w + 6.0;
    let rest = if what.is_empty() {
        "正在改这个文件".to_owned()
    } else {
        format!("正在改这个文件 · {what}")
    };
    // 太长就截断：这一条只有 28 高，多出来的字不许把编辑区顶下去
    let rest = fit_text(ui, &rest, (rect.right() - 8.0 - x).max(24.0), font.clone());
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        rest,
        font,
        v.weak_text_color(),
    );
}

/// 把一段文字裁到给定宽度：超了就从尾巴截掉、补省略号。
/// 文件树必须这么做——egui 的侧栏会跟着内容变宽，一个长文件名就能把面板顶大，
/// 而且顶大以后不会自己缩回去，看起来就像「选中文件后面板被固定住」。
pub(crate) fn fit_text(ui: &egui::Ui, text: &str, max_w: f32, font: egui::FontId) -> String {
    let width = |t: &str| {
        ui.fonts(|f| {
            f.layout_no_wrap(t.to_owned(), font.clone(), egui::Color32::WHITE)
                .size()
                .x
        })
    };
    if max_w <= 0.0 || width(text) <= max_w {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len().saturating_sub(1);
    loop {
        let cand: String = chars[..n].iter().collect::<String>() + "…";
        if width(&cand) <= max_w {
            return cand;
        }
        if n == 0 {
            return "…".to_owned();
        }
        n -= 1;
    }
}

/// 「某个 Bot 正在这个文件里工作」的一条状态：来自状态文件，不是网络。
pub(crate) struct AgentAct {
    pub(crate) path: std::path::PathBuf,
    pub(crate) who: String,
    pub(crate) what: String,
}

/// 状态文件的位置。默认 `%LOCALAPPDATA%\bihe\agent-activity.json`；
/// `BIHE_ACTIVITY_FILE` 可以指到别处——自检要指到 tmp 里，不然每测一次就得动真实配置目录。
pub(crate) fn agent_activity_path() -> std::path::PathBuf {
    if let Ok(p) = std::env::var("BIHE_ACTIVITY_FILE") {
        if !p.trim().is_empty() {
            return std::path::PathBuf::from(p);
        }
    }
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("bihe").join("agent-activity.json")
}

/// 两条路径是不是同一个文件。Windows 上大小写与分隔符都可能不同，
/// 所以按「统一成小写、斜杠统一成反斜杠」之后比较，而不是直接比字符串。
pub(crate) fn same_file_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// 解析状态文件。缺字段、空字段、坏 JSON 一律当「没人在改」——
/// 宁可什么都不显示，也不显示一条假的。
pub(crate) fn parse_agent_activity(raw: &str) -> Option<AgentAct> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let path = v.get("path")?.as_str()?.trim().to_string();
    let who = v
        .get("who")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let what = v
        .get("what")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if path.is_empty() || who.is_empty() {
        return None;
    }
    Some(AgentAct {
        path: std::path::PathBuf::from(path),
        who,
        what,
    })
}


/// 画一个文件夹：一个左上角的标签 + 一个圆角本体，形状参照资源管理器。
/// 不用字体里的 E8B7——那是「带书签的页面」，不是文件夹，渲染出来对不上。
pub(crate) fn draw_folder(painter: &egui::Painter, left: f32, cy: f32, color: egui::Color32) {
    let w = 15.0_f32;
    let h = 11.5_f32;
    let tab_w = 6.0_f32;
    let tab_h = 2.8_f32;
    let top = cy - h / 2.0;
    painter.rect_filled(
        egui::Rect::from_min_size(egui::pos2(left, top), egui::vec2(tab_w, tab_h)),
        1.0,
        color,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(left, top + tab_h * 0.6),
            egui::pos2(left + w, top + h),
        ),
        2.0,
        color,
    );
}
