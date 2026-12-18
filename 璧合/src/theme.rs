//! 从 main.rs 拆出来的模块（纯搬移，不改逻辑）。
//! 需要用到 crate 里其它东西时走 `use super::*`。
use super::*;

/// 命中区 44×44、视觉 28×28。44 是 Apple HIG 给的「点得准」下限，不是「画得大」：
/// 可点范围按 44 给，图标与鼠标悬停的底色仍按 28 画，界面不会因此变胖。
/// 顶栏一度挤到关闭按钮被压掉半个，当时的临时办法是把 44 收到 40——那是错的：
/// 正确的解法是把按钮变少（显示类的四个已移到状态栏），按钮从 21 个减到 17 个之后
/// 44 放得下，这里恢复成 HIG 的 44。
/// 界面里反复出现的语义色与尺寸，收在一处。
/// 之前同一个橙色在文件树、git 清单、diff 里各写一遍字面量，
/// 改一处忘两处，视觉上就会出现「同一个意思两种橙」。
pub(crate) mod look {
    use egui::Color32;
    /// 改动（M）
    pub const MARK_MOD: Color32 = Color32::from_rgb(0xc4, 0x73, 0x2a);
    /// 新增（A）
    pub const MARK_ADD: Color32 = Color32::from_rgb(0x4c, 0xa6, 0x6b);
    /// 删除（D）
    pub const MARK_DEL: Color32 = Color32::from_rgb(0xc0, 0x4a, 0x4a);
    /// 控件圆角：只用一个值，避免 3 和 4 混着出现
    pub const RADIUS: f32 = 4.0;
    /// 图标字号：顶栏、状态栏、面板里统一 13
    pub const ICON: f32 = 13.0;
}

/// 主题色板：同一组名字，深浅各一套值。
///
/// 以前这些颜色散在十几处 `if self.dark_mode { A } else { B }` 里，切换时只能整体跳变，
/// 想插值就得一处一处补。现在收成一张表，切换时按**同一个进度 `t`**（0＝浅、1＝深）
/// 把每个色值插一遍，再用这套色画整帧——所以不会出现「这一帧里文件树还是深、代码区已经浅」。
/// 面板/浮层的底色、文字色这些由 egui 的 `Visuals` 管，在 `mix_visuals` 里同样按 `t` 插。
#[derive(Clone, Copy)]
pub(crate) struct Palette {
    /// 窗口底、清屏色、顶栏、状态栏
    pub(crate) bg: egui::Color32,
    /// 对话框与浮层底
    pub(crate) dialog: egui::Color32,
    /// 文件树层级引导线
    pub(crate) guide: egui::Color32,
    /// 文件夹图标
    pub(crate) folder: egui::Color32,
    pub(crate) code_bg: egui::Color32,
    pub(crate) code_border: egui::Color32,
    /// 行号
    pub(crate) num: egui::Color32,
    /// 语法：正文 / 关键字 / 字符串 / 数字 / 注释
    pub(crate) syn_def: egui::Color32,
    pub(crate) syn_kw: egui::Color32,
    pub(crate) syn_str: egui::Color32,
    pub(crate) syn_num: egui::Color32,
    pub(crate) syn_com: egui::Color32,
}

/// sRGB 分量（0–1）→ 线性光分量。插值要在线性光里做：
/// 在 sRGB 数值上直接插，深到浅的中段会发灰发浑，那正是「脏灰段」的来源。
pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 两个颜色按 `t` 混（0＝a，1＝b）。在线性光里混，再转回 sRGB。
/// 透明度也一并插——浮层的半透明底同样要跟着走。
pub(crate) fn mix_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| {
        let (p, q) = (
            srgb_to_linear(x as f32 / 255.0),
            srgb_to_linear(y as f32 / 255.0),
        );
        (linear_to_srgb(p + (q - p) * t) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    let alpha = (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8;
    egui::Color32::from_rgba_unmultiplied(
        ch(a.r(), b.r()),
        ch(a.g(), b.g()),
        ch(a.b(), b.b()),
        alpha,
    )
}

impl Palette {
    pub(crate) fn dark() -> Self {
        let from_rgb = egui::Color32::from_rgb;
        Self {
            bg: from_rgb(0x1a, 0x1d, 0x23),
            dialog: from_rgb(0x22, 0x27, 0x2f),
            guide: from_rgb(0x5a, 0x63, 0x73),
            folder: from_rgb(0x8f, 0xb3, 0xe6),
            code_bg: from_rgb(0x1a, 0x1d, 0x23),
            code_border: from_rgb(0x33, 0x38, 0x42),
            num: from_rgb(0x6b, 0x73, 0x82),
            syn_def: from_rgb(220, 223, 228),
            syn_kw: from_rgb(199, 146, 234),
            syn_str: from_rgb(152, 195, 121),
            syn_num: from_rgb(209, 154, 102),
            syn_com: from_rgb(127, 138, 153),
        }
    }

    pub(crate) fn light() -> Self {
        let from_rgb = egui::Color32::from_rgb;
        Self {
            bg: from_rgb(0xf7, 0xf4, 0xef),
            dialog: from_rgb(0xfd, 0xfb, 0xf7),
            guide: from_rgb(0xc8, 0xbe, 0xae),
            folder: from_rgb(0x3f, 0x6f, 0xb5),
            // 米白而不是纯白：纯白在纸感配色里显得刺，跟面板底也断层
            code_bg: from_rgb(0xfc, 0xfa, 0xf6),
            code_border: from_rgb(0xe4, 0xdc, 0xcd),
            // 行号原来 0x9a948a：在 0xfc 的代码底上只有 2.89:1，13 号等宽字看不清。
            // 行号也是"正在显示的文字"，按 4.5:1 卡，取 0x6f7175（算得 4.69:1，截图上量 5.12:1）。
            num: from_rgb(0x6f, 0x71, 0x75),
            syn_def: from_rgb(0x1e, 0x1f, 0x22),
            syn_kw: from_rgb(0x8b, 0x2a, 0xc9),
            syn_str: from_rgb(0x22, 0x7a, 0x33),
            syn_num: from_rgb(0xb3, 0x50, 0x00),
            // 注释色原来 0x747a84：在米白底上只有 3.94:1，13 号等宽字不够看
            syn_com: from_rgb(0x66, 0x6c, 0x74),
        }
    }

    /// 按进度取一套中间色：`t`=0 全浅、`t`=1 全深。
    pub(crate) fn mix(t: f32) -> Self {
        let (l, d) = (Self::light(), Self::dark());
        let m = |a: egui::Color32, b: egui::Color32| mix_color(a, b, t);
        Self {
            bg: m(l.bg, d.bg),
            dialog: m(l.dialog, d.dialog),
            guide: m(l.guide, d.guide),
            folder: m(l.folder, d.folder),
            code_bg: m(l.code_bg, d.code_bg),
            code_border: m(l.code_border, d.code_border),
            num: m(l.num, d.num),
            syn_def: m(l.syn_def, d.syn_def),
            syn_kw: m(l.syn_kw, d.syn_kw),
            syn_str: m(l.syn_str, d.syn_str),
            syn_num: m(l.syn_num, d.syn_num),
            syn_com: m(l.syn_com, d.syn_com),
        }
    }

    /// 给排版缓存用的键：色板一变就要重排，不然文字会停在上一个中间色上。
    pub(crate) fn key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for c in [
            self.bg, self.dialog, self.guide, self.folder, self.code_bg, self.code_border,
            self.num, self.syn_def, self.syn_kw, self.syn_str, self.syn_num, self.syn_com,
        ] {
            c.to_array().hash(&mut h);
        }
        h.finish()
    }
}

/// 把两套 `Visuals` 按同一个 `t` 混成一套：面板底、浮层底、文字色、边框、选中色、
/// 控件五态、滚动条、阴影都跟着走。只混「颜色」，字体、圆角、间距这些不随主题变。
pub(crate) fn mix_visuals(light: &egui::Visuals, dark: &egui::Visuals, t: f32) -> egui::Visuals {
    let m = |a: egui::Color32, b: egui::Color32| mix_color(a, b, t);
    let stroke = |a: egui::Stroke, b: egui::Stroke| egui::Stroke::new(
        a.width + (b.width - a.width) * t.clamp(0.0, 1.0),
        m(a.color, b.color),
    );
    let mut v = light.clone();
    v.panel_fill = m(light.panel_fill, dark.panel_fill);
    v.window_fill = m(light.window_fill, dark.window_fill);
    v.faint_bg_color = m(light.faint_bg_color, dark.faint_bg_color);
    v.extreme_bg_color = m(light.extreme_bg_color, dark.extreme_bg_color);
    v.hyperlink_color = m(light.hyperlink_color, dark.hyperlink_color);
    v.window_stroke = stroke(light.window_stroke, dark.window_stroke);
    v.override_text_color = match (light.override_text_color, dark.override_text_color) {
        (Some(a), Some(b)) => Some(m(a, b)),
        (None, Some(b)) => Some(b),
        (Some(a), None) => Some(a),
        (None, None) => None,
    };
    v.selection.bg_fill = m(light.selection.bg_fill, dark.selection.bg_fill);
    v.selection.stroke = stroke(light.selection.stroke, dark.selection.stroke);
    // 控件五态：非交互（面板与文字）/ 常态 / 悬停 / 按下 / 展开
    let pairs = [
        (&light.widgets.noninteractive, &dark.widgets.noninteractive),
        (&light.widgets.inactive, &dark.widgets.inactive),
        (&light.widgets.hovered, &dark.widgets.hovered),
        (&light.widgets.active, &dark.widgets.active),
        (&light.widgets.open, &dark.widgets.open),
    ];
    let outs = [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ];
    for ((a, b), out) in pairs.into_iter().zip(outs) {
        out.bg_fill = m(a.bg_fill, b.bg_fill);
        out.weak_bg_fill = m(a.weak_bg_fill, b.weak_bg_fill);
        out.bg_stroke = stroke(a.bg_stroke, b.bg_stroke);
        out.fg_stroke = stroke(a.fg_stroke, b.fg_stroke);
    }
    v.popup_shadow.color = m(light.popup_shadow.color, dark.popup_shadow.color);
    v.window_shadow.color = m(light.window_shadow.color, dark.window_shadow.color);
    v
}
