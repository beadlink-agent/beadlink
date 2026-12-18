//! 从 main.rs 拆出来的模块（纯搬移，不改逻辑）。
//! 需要用到 crate 里其它东西时走 `use super::*`。
use super::*;

/// 面板顶部那排标签。点一下切过去，点当前那个就收起，右端还有一个 ×。
/// 返回 Some(None) 是要关掉，Some(Some(v)) 是切到 v，None 是没动。
///
/// 面板窄到放不下三个标签时只留放得下的那几个，并保证当前那个一定看得见：
/// 把标签挤掉一半、点了又点不准，比不显示更糟。× 永远保留——它是唯一的出口。
pub(crate) fn view_tab_row<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    cur: T,
    all: &[T],
    label: fn(T) -> &'static str,
) -> Option<Option<T>> {
    const CLOSE_W: f32 = 44.0;
    let mut out: Option<Option<T>> = None;
    ui.horizontal(|ui| {
        let mut shown_current = false;
        for v in all {
            if ui.available_width() - CLOSE_W < text_button_width(ui, label(*v)) {
                break;
            }
            shown_current |= *v == cur;
            if text_button(ui, label(*v), "切到这一栏；再点一下收起", *v == cur).clicked() {
                out = Some(if *v == cur { None } else { Some(*v) });
            }
        }
        if !shown_current {
            ui.label(egui::RichText::new(label(cur)).size(13.0).strong());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if text_button(ui, "×", "收起这块面板", false).clicked() {
                out = Some(None);
            }
        });
    });
    out
}

pub(crate) fn right_tab_row(ui: &mut egui::Ui, cur: RightView) -> Option<Option<RightView>> {
    view_tab_row(ui, cur, &RightView::ALL, RightView::label)
}

pub(crate) fn bottom_tab_row(ui: &mut egui::Ui, cur: BottomView) -> Option<Option<BottomView>> {
    view_tab_row(ui, cur, &BottomView::ALL, BottomView::label)
}

/// 会浮在编辑器上面的东西。浮层同一时刻只许出现一个——以前它们各管各的，
/// 草稿提示、快速打开、跳到行能同时挂在屏上互相压着。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overlay {
    QuickOpen,
    Settings,
    Dialog,
    Replace,
    Drafts,
}

#[derive(Default)]
pub(crate) struct FileDialog {
    pub(crate) open: bool,
    pub(crate) kind: DlgKind,
    pub(crate) value: String,
    pub(crate) hint: String,
    /// 建文件夹时名字不合法：当场红字写在这里，不静默失败。
    pub(crate) err: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(crate) enum DlgKind {
    #[default]
    New,
    NewDir,
    Rename,
    /// 跳到指定行
    Goto,
    /// 另存为
    SaveAs,
}

/// 关之前要问一下：关某个标签，还是关整个程序
#[derive(Clone, Copy)]
pub(crate) enum CloseAsk {
    Tab(usize),
    Quit,
}

/// 右轨只留一种视图。两个面板同时开会把编辑区连续挤压两次，那是最明显的偏移感；
/// 以前靠每个调用点手写「关掉另外两个」，漏一处就又能叠起来。现在用 Option 把它变成
/// 类型上的约束：想开第二个必须先写掉第一个。
#[derive(PartialEq, Clone, Copy, Debug)]
pub(crate) enum RightView {
    Outline,
    Map,
    Ai,
}

impl RightView {
    const ALL: [RightView; 3] = [RightView::Outline, RightView::Map, RightView::Ai];

    pub(crate) fn label(self) -> &'static str {
        match self {
            RightView::Outline => "大纲",
            RightView::Map => "项目地图",
            RightView::Ai => "AI",
        }
    }

    /// 每个视图用自己的面板 id：宽度是按 id 记的，大纲 260 的宽度不该套给 AI，
    /// 换一次视图把宽度重置一遍，又要重新拖。
    pub(crate) fn panel_id(self) -> &'static str {
        match self {
            RightView::Outline => "right_outline",
            RightView::Map => "right_map",
            RightView::Ai => "right_ai",
        }
    }

    pub(crate) fn default_width(self) -> f32 {
        match self {
            RightView::Outline => 260.0,
            RightView::Map => 320.0,
            RightView::Ai => 440.0,
        }
    }
}

/// 底板四选一：问题 / 运行 / 查找 / 全项目搜索。
/// 以前四块各自独立，能叠成四层，编辑区只剩一条缝；叠起来的时候谁也说不清
/// 该先关哪个。现在同时只开一块。
#[derive(PartialEq, Clone, Copy, Debug)]
pub(crate) enum BottomView {
    Problems,
    Run,
    Find,
    Search,
}

impl BottomView {
    const ALL: [BottomView; 4] = [
        BottomView::Problems,
        BottomView::Run,
        BottomView::Find,
        BottomView::Search,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            BottomView::Problems => "问题",
            BottomView::Run => "运行",
            BottomView::Find => "查找",
            BottomView::Search => "全项目搜索",
        }
    }

    pub(crate) fn panel_id(self) -> &'static str {
        match self {
            BottomView::Problems => "bottom_problems",
            BottomView::Run => "bottom_run",
            BottomView::Find => "bottom_find",
            BottomView::Search => "bottom_search",
        }
    }

    /// 默认高度沿用各自原来的数，查找那块是一行输入框加一行标签，给 88 就够。
    pub(crate) fn default_height(self) -> f32 {
        match self {
            BottomView::Problems => 140.0,
            BottomView::Run => 180.0,
            BottomView::Find => 88.0,
            BottomView::Search => 240.0,
        }
    }

    /// 拖高度只对多行内容有意义；查找就一行，能拖反而误触。
    pub(crate) fn resizable(self) -> bool {
        self != BottomView::Find
    }
}
