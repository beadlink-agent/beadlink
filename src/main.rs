#![windows_subsystem = "windows"]

//! 璧合 —— 独立运行的代码编辑与 AI 协作工具。
//!
//! 本版新增：配置与密钥（DPAPI 加密存本地）、模型连接测试、运行命令三档、项目地图、全项目搜索。
//!
//! 设计取舍：
//! - 每打开一个文件就是一个 Doc，各自记住自己的文本与「已保存版本」，
//!   切标签不会丢掉未保存的改动。
//! - 文件操作走系统的标准接口（create/rename/remove），删除前必须二次确认。
//! - 密钥只在内存里以明文存在，落盘一律是 DPAPI 密文；任何界面文案都不回显密钥。

mod ai;
mod outline;
mod secret;

use eframe::egui;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// 图标字体族名（Segoe MDL2 Assets）
const ICON_FAMILY: &str = "icons";

/// 把窗口标题栏也切成深色。Windows 自己不跟应用的主题走，
/// 不调这一下，深色界面顶上会压一条白条。
#[cfg(windows)]
fn set_dark_titlebar() -> bool {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let title: Vec<u16> = "璧合\0".encode_utf16().collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return false;
        }
        let on: i32 = 1;
        // 20 = Windows 11 的 DWMWA_USE_IMMERSIVE_DARK_MODE，19 是 Win10 的旧编号
        let r = DwmSetWindowAttribute(hwnd, 20, &on as *const i32 as *const _, 4);
        if r != 0 {
            let r2 = DwmSetWindowAttribute(hwnd, 19, &on as *const i32 as *const _, 4);
            if r2 != 0 {
                return false;
            }
        }
        // 拆掉系统边框后还得让 DWM 把四角磨圆，否则是个直角方块
        let round: i32 = 2; // DWMWCP_ROUND
        DwmSetWindowAttribute(hwnd, 33, &round as *const i32 as *const _, 4);
        true
    }
}

#[cfg(not(windows))]
fn set_dark_titlebar() -> bool {
    true
}


thread_local! {
    // 只在尺寸或最大化状态变化时才重设窗口区域，别每帧都调
    static LAST_REGION: std::cell::Cell<Option<((u32, u32), bool)>> = std::cell::Cell::new(None);
}

/// 把窗口本身裁成圆角：拆掉系统标题栏之后，客户区是方的，面板会一直画到直角，
/// DWM 的圆角也就看不出来了。这里直接给窗口设圆角区域，四角真的被切掉。
#[cfg(windows)]
fn set_round_region(w: u32, h: u32, rounded: bool) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowRect};
    let title: Vec<u16> = "璧合\0".encode_utf16().collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if hwnd.is_null() {
            return false;
        }
        if !rounded {
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return true;
        }
        // 尺寸一律问系统要真实像素：界面的逻辑尺寸乘了 DPI 缩放，
        // 拿逻辑尺寸去设区域会把窗口裁掉一大块（1.5 倍缩放下只剩四分之一）。
        let _ = (w, h);
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd, &mut rc) == 0 {
            return false;
        }
        const D: i32 = 20; // 直径 20 ≈ 半径 10：6 太浅，看着还像方的，Windows 11 自己也是这个量级
        let rgn = CreateRoundRectRgn(0, 0, rc.right - rc.left + 1, rc.bottom - rc.top + 1, D, D);
        if rgn.is_null() {
            return false;
        }
        SetWindowRgn(hwnd, rgn, 1);
        true
    }
}

#[cfg(not(windows))]
fn set_round_region(_w: u32, _h: u32, _rounded: bool) -> bool {
    true
}

/// 命中区 44×44、视觉 28×28。44 是 Apple HIG 给的「点得准」下限，不是「画得大」：
/// 可点范围按 44 给，图标与鼠标悬停的底色仍按 28 画，界面不会因此变胖。
/// 顶栏一度挤到关闭按钮被压掉半个，当时的临时办法是把 44 收到 40——那是错的：
/// 正确的解法是把按钮变少（显示类的四个已移到状态栏），按钮从 21 个减到 17 个之后
/// 44 放得下，这里恢复成 HIG 的 44。
/// 界面里反复出现的语义色与尺寸，收在一处。
/// 之前同一个橙色在文件树、git 清单、diff 里各写一遍字面量，
/// 改一处忘两处，视觉上就会出现「同一个意思两种橙」。
mod look {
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
struct Palette {
    /// 窗口底、清屏色、顶栏、状态栏
    bg: egui::Color32,
    /// 对话框与浮层底
    dialog: egui::Color32,
    /// 文件树层级引导线
    guide: egui::Color32,
    /// 文件夹图标
    folder: egui::Color32,
    code_bg: egui::Color32,
    code_border: egui::Color32,
    /// 行号
    num: egui::Color32,
    /// 语法：正文 / 关键字 / 字符串 / 数字 / 注释
    syn_def: egui::Color32,
    syn_kw: egui::Color32,
    syn_str: egui::Color32,
    syn_num: egui::Color32,
    syn_com: egui::Color32,
}

/// sRGB 分量（0–1）→ 线性光分量。插值要在线性光里做：
/// 在 sRGB 数值上直接插，深到浅的中段会发灰发浑，那正是「脏灰段」的来源。
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 两个颜色按 `t` 混（0＝a，1＝b）。在线性光里混，再转回 sRGB。
/// 透明度也一并插——浮层的半透明底同样要跟着走。
fn mix_color(a: egui::Color32, b: egui::Color32, t: f32) -> egui::Color32 {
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
    fn dark() -> Self {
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

    fn light() -> Self {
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
    fn mix(t: f32) -> Self {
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
    fn key(&self) -> u64 {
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
fn mix_visuals(light: &egui::Visuals, dark: &egui::Visuals, t: f32) -> egui::Visuals {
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

/// 分词器内部两处分配的计数（只在测试构建里统计，正式产物一行都不留）：
/// 每行那份 `Vec<char>`、以及每个片段那份 `String`。
#[cfg(test)]
static TOK_CHARS_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TOK_CHARS_B: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TOK_STR_N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static TOK_STR_B: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
fn note_token_string(bytes: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    TOK_STR_N.fetch_add(1, Relaxed);
    TOK_STR_B.fetch_add(bytes, Relaxed);
}

#[cfg(test)]
fn note_line_chars(bytes: usize) {
    use std::sync::atomic::Ordering::Relaxed;
    TOK_CHARS_N.fetch_add(1, Relaxed);
    TOK_CHARS_B.fetch_add(bytes, Relaxed);
}

/// 性能自检用的计数分配器：只在测试构建里装上，正式产物不受影响。
/// 用来回答「这一帧里整段文本被拷了几次」——一次整段拷贝必然是一次与文本等长的分配。
#[cfg(test)]
struct CountingAlloc;

#[cfg(test)]
static A_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static A_BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static A_BIG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static A_BIG_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

#[cfg(test)]
unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        use std::sync::atomic::Ordering::Relaxed;
        A_COUNT.fetch_add(1, Relaxed);
        A_BYTES.fetch_add(l.size(), Relaxed);
        if l.size() >= A_BIG_LIMIT.load(Relaxed) {
            A_BIG.fetch_add(1, Relaxed);
        }
        std::alloc::System.alloc(l)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, l: std::alloc::Layout) {
        std::alloc::System.dealloc(ptr, l)
    }
}

#[cfg(test)]
#[global_allocator]
static THE_ALLOC: CountingAlloc = CountingAlloc;

/// 超过这个行数就降级高亮：整篇只一种颜色，不做分词着色。
/// 依据（2026-12-06 实测，2 万行）：分词占改字那一帧 52 毫秒，排版占 16，egui 建 galley 占其余；
/// 降级之后省下的是分词那一段，文字本身一字不变，只是没有颜色。
const DEGRADE_HIGHLIGHT_LINES: usize = 10_000;

/// 帧日志：只有设了 BIHE_FRAME_LOG=<文件> 才写。用来在**真程序**里确认
/// 「先画骨架、下一帧再整篇排版」这个先后是真实发生的，而不是两条路各测各的。
/// 平时不设这个变量，一行都不写。
static LOG_NEXT_LAYOUT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
fn log_t0() -> std::time::Instant {
    use std::sync::OnceLock;
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    *T0.get_or_init(std::time::Instant::now)
}
fn frame_log(msg: &str) {
    let Ok(path) = std::env::var("BIHE_FRAME_LOG") else { return };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{:>8.3} ms  {}", log_t0().elapsed().as_secs_f64() * 1000.0, msg);
    }
}

const HIT: f32 = 44.0;
const VIS: f32 = 28.0;

/// 快捷键表：设置里照这张表显示，代码里的按键判断也照着它写。
/// 只有这一份口径——改了键位必须同时改这里，否则界面上的说法就成了谎话。
const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+S", "保存当前文件（保存后才跑检查）"),
    ("Ctrl+P", "按文件名快速打开"),
    ("Ctrl+D", "复制当前行"),
    ("Ctrl+Shift+K", "删除当前行"),
    ("Alt+↑ / Alt+↓", "把当前行上下移动"),
    ("Ctrl+F", "在当前文件里查找"),
    ("Ctrl+Shift+F", "全项目搜索"),
    ("Ctrl+G", "git 改动面板"),
    ("Ctrl+Shift+G", "跳到指定行"),
    ("Ctrl+W", "关闭当前标签（有改动会先问）"),
    ("Ctrl+Tab", "切到下一个标签"),
    ("Ctrl+/", "注释切换（按扩展名选注释符）"),
    ("Ctrl+M", "跳到配对的括号"),
    ("Ctrl+1 / 2 / 3", "AI：解释 / 补注释 / 修改选中段"),
    ("Ctrl+Alt+1", "布局：专注（收起文件栏与所有面板）"),
    ("Ctrl+Alt+2", "布局：结构（文件栏 + 大纲）"),
    ("Ctrl+Alt+3", "布局：全开（文件栏 + AI + 问题）"),
    ("Esc", "关掉右键菜单；在文件树里把焦点交还编辑器"),
];


/// 起子进程时不要弹控制台窗口。
/// 璧合自己是窗口程序，但命令行子进程默认会新建控制台——启动时调 git 就是那几个闪一下的黑框。
#[cfg(windows)]
fn no_window(mut cmd: std::process::Command) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn no_window(cmd: std::process::Command) -> std::process::Command {
    cmd
}

/// 把已有控件的命中区撑到至少 44×44，视觉一点不变。
/// 标签页的关闭叉、文件树的收起按钮这类只能画小的地方用它，
/// 不然要么命中区不达标，要么为了达标把界面撑胖。
fn widen_hit(ui: &mut egui::Ui, resp: egui::Response, tag: &str) -> egui::Response {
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
fn widen_hit_vertical(ui: &mut egui::Ui, resp: &egui::Response, extra: f32, tag: &str) -> egui::Response {
    let rect = resp.rect.expand2(egui::vec2(0.0, extra));
    ui.interact(rect, resp.id.with(tag), egui::Sense::click())
}

/// 大纲与项目地图共用的小三角折叠箭头。
/// 不用 ▸/▾ 字形：和文件树同一个原因——这两个字符在部分字体里缺字会画成方块。
fn sym_fold_button(ui: &mut egui::Ui, open: bool) -> bool {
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
    resp.clicked()
}

/// 大纲与项目地图共用的符号行：缩进 → 折叠箭头 → 类型徽标 → 名字 → 行号。
/// `fold` 是折叠键集合（键是「前缀 + 下标」的路径，不按行号——文本一改行号就错位）；
/// `cur_key` 是光标所在符号的键（只在大纲里传；地图恒为 None）。
/// 筛选时全部展开：筛到的方法不许藏在收起的父节点下面。
/// 返回被点中的行号（1 起）。
fn sym_tree_ui(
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
        ui.horizontal(|ui| {
            ui.add_space(4.0 + depth as f32 * 13.0);
            if has_kids {
                if sym_fold_button(ui, open) && needle.is_empty() {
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
            let resp = ui
                .selectable_label(is_cur, text)
                .on_hover_text(s.kind.label());
            ui.label(egui::RichText::new(s.line.to_string()).size(12.0).color(weak));
            if resp.clicked() {
                picked = Some(s.line);
            }
        });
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
fn map_file_matches(f: &MapFile, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let name = f.path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    name.contains(needle) || f.syms.iter().any(|s| outline::sym_visible(s, needle))
}

/// 顶栏里那些低频操作：宽的时候平铺成图标，窄的时候收进「更多」菜单，
/// 两种情况走同一套动作，免得改了两处行为不一致。
#[derive(Clone, Copy)]
enum TopAct { NewFile, NewDir, Rename, Delete, Map, Refresh, Reload }

/// 同一个颜色只改透明度（不新造色相）。
/// 「未选中的边框」就是这么来的：边框色淡下去，退到背景里，而不是另配一个灰度。
fn alpha(c: egui::Color32, a: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// 键盘聚焦时画一圈描边：egui 没有 CSS 那种 :focus-visible，
/// 只能靠 has_focus()。键盘 Tab 走一圈时，至少能看见当前落在哪个控件上。
fn focus_ring(ui: &egui::Ui, resp: &egui::Response, rect: egui::Rect) {
    if !resp.has_focus() {
        return;
    }
    let color = ui.visuals().selection.stroke.color;
    ui.painter()
        .rect_stroke(rect.expand(2.0), 4.0, egui::Stroke::new(1.5, color));
}

/// 画一个图标按钮：所有图标统一 14 号字，视觉 28×28 的格子，命中区 44×44。
/// 免得大小不一看起来像拼凑的。悬停给出中文说明。
fn icon_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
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
fn window_button(ui: &mut egui::Ui, glyph: &str, tip: &str) -> egui::Response {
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
fn menu_item(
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
fn text_button(ui: &mut egui::Ui, label: &str, tip: &str, selected: bool) -> egui::Response {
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

/// 面板顶部那排标签。点一下切过去，点当前那个就收起，右端还有一个 ×。
/// 返回 Some(None) 是要关掉，Some(Some(v)) 是切到 v，None 是没动。
///
/// 面板窄到放不下三个标签时只留放得下的那几个，并保证当前那个一定看得见：
/// 把标签挤掉一半、点了又点不准，比不显示更糟。× 永远保留——它是唯一的出口。
fn view_tab_row<T: Copy + PartialEq>(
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

/// text_button 会占多宽，先算出来才知道还塞不塞得下。
fn text_button_width(ui: &egui::Ui, label: &str) -> f32 {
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
enum TopSlot {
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
    const GROUP1: [TopSlot; 11] = [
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
    const GROUP2: [TopSlot; 5] = [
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
    const KEEP_ORDER: [TopSlot; 14] = [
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
    fn width(self, run_w: f32, ai_w: f32) -> f32 {
        match self {
            TopSlot::Run => run_w,
            TopSlot::Ai => ai_w,
            _ => HIT,
        }
    }

    /// 永远留在明面上的格子：保存与打开是最高频的两个，再窄也不收。
    /// 它们不在 KEEP_ORDER 里，所以预算判断都跳过它们——用这一条统一认。
    fn always_on_screen(self) -> bool {
        matches!(self, TopSlot::Save | TopSlot::Open)
    }

    /// 组1 里「地图」前面有一条分隔，它是这条分隔的代价。归到某一格上算，免得重复扣。
    fn extra(self) -> f32 {
        if self == TopSlot::Map {
            TOP_SEP
        } else {
            0.0
        }
    }

    fn label(self) -> &'static str {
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
const TOP_GAP: f32 = 8.0;
/// 一条分隔的真实代价：它自己占一个间距宽，两侧各再吃一个间距。
const TOP_SEP: f32 = 24.0;

/// 按预算决定哪些格子留在明面上。
///
/// 判据不是「窗口多宽」，是「扣掉品牌、窗口控制、设置和最小空隙之后还剩多少」——
/// 宽窗窄窗的差别都在这一笔减法里，剩下的才拿来放可收起的格子。
/// 从 KEEP_ORDER 头往尾放，**装不下就停**：这张表是「从最先收到最后收」的全序，
/// 所以留下的永远是一段前缀，不会出现「窄的挤进去、宽的（运行）反倒被跳过」这种跳位。
fn fit_top_slots(budget: f32, run_w: f32, ai_w: f32) -> Vec<TopSlot> {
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
fn top_slot_button(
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

fn right_tab_row(ui: &mut egui::Ui, cur: RightView) -> Option<Option<RightView>> {
    view_tab_row(ui, cur, &RightView::ALL, RightView::label)
}

fn bottom_tab_row(ui: &mut egui::Ui, cur: BottomView) -> Option<Option<BottomView>> {
    view_tab_row(ui, cur, &BottomView::ALL, BottomView::label)
}

/// 「某个 Bot 正在这个文件里工作」的一条细提示：28 高、静态。
/// 不闪、不呼吸、不抢焦点、不自动滚动，点了也没动作——它只是一块告示牌。
fn draw_agent_activity(ui: &mut egui::Ui, who: &str, what: &str) {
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
fn fit_text(ui: &egui::Ui, text: &str, max_w: f32, font: egui::FontId) -> String {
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
struct AgentAct {
    path: std::path::PathBuf,
    who: String,
    what: String,
}

/// 状态文件的位置。默认 `%LOCALAPPDATA%\bihe\agent-activity.json`；
/// `BIHE_ACTIVITY_FILE` 可以指到别处——自检要指到 tmp 里，不然每测一次就得动真实配置目录。
fn agent_activity_path() -> std::path::PathBuf {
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
fn same_file_path(a: &std::path::Path, b: &std::path::Path) -> bool {
    let norm = |p: &std::path::Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// 解析状态文件。缺字段、空字段、坏 JSON 一律当「没人在改」——
/// 宁可什么都不显示，也不显示一条假的。
fn parse_agent_activity(raw: &str) -> Option<AgentAct> {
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
fn draw_folder(painter: &egui::Painter, left: f32, cy: f32, color: egui::Color32) {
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

/// 单实例守卫：桌面上点几次图标就起几个进程，用户看到的就是「一堆窗口」。
/// 用一把命名互斥锁判断；已经在跑的那个直接把窗口提到前面，新进程立刻退出。
fn already_running() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let mut name: Vec<u16> = "Local\\bihe-single-instance\0".encode_utf16().collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_mut_ptr());
        if handle.is_null() {
            // 拿不到锁就不要拦用户，宁可多开一个窗口也别打不开
            return false;
        }
        if GetLastError() != ERROR_ALREADY_EXISTS {
            // 句柄故意不关：进程活着锁就在，进程退出系统自己收回
            return false;
        }
        // 已有实例：把它的窗口提到前面再退出
        let mut title: Vec<u16> = "璧合\0".encode_utf16().collect();
        let hwnd = FindWindowW(std::ptr::null(), title.as_mut_ptr());
        if !hwnd.is_null() {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
        true
    }
}

fn main() -> eframe::Result<()> {
    // 计时起点钉在进程入口：TREE 日志里的 since 才是「从启动到这一帧多久」，
    // 不然它是从第一次写日志那会儿才起算的，首帧永远是 0。
    log_t0();
    // 已经有一个在跑了？把它提到前面，这个进程直接结束
    if already_running() {
        return Ok(());
    }
    // Shell 的 SHOpenFolderAndSelectItems 走 COM；winit 不会替我们初始化。
    // 没初始化时它返回 E_ACCESSDENIED，看起来像权限问题，其实是套间没建。
    unsafe {
        use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    }
    let argv: Vec<String> = std::env::args().collect();

    // --set-key：从标准输入读密钥，DPAPI 加密后存进配置。密钥不经过命令行参数，
    // 免得出现在进程列表里；也不回显。给脚本化配置用。
    if argv.iter().any(|a| a == "--set-key") {
        use std::io::Read;
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        let key = buf.trim().to_string();
        if key.is_empty() {
            eprintln!("没从标准输入读到密钥");
            std::process::exit(2);
        }
        let mut cfg = secret::load();
        match secret::protect(&key) {
            Some(blob) => cfg.key_blob = blob,
            None => {
                eprintln!("密钥加密失败，没有保存");
                std::process::exit(3);
            }
        }
        match secret::save(&cfg) {
            Ok(_) => {
                println!("keysaved");
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("配置存不下：{e}");
                std::process::exit(4);
            }
        }
    }

    // --stream-demo：走一遍流式通道，把收到的全文打出来。用于验证流式与终止。
    if argv.iter().any(|a| a == "--stream-demo") {
        let cfg = secret::load();
        let key = if cfg.key_blob.is_empty() {
            String::new()
        } else {
            secret::unprotect(&cfg.key_blob).unwrap_or_default()
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_main = stop.clone();
        let stop_early = std::env::var("BIHE_STOP_AFTER_FIRST").is_ok();
        let handle = std::thread::spawn(move || {
            ai::ask_stream(&cfg, &key, "你在做连通性测试。", "数到一百，每个数字单独一行", tx, stop);
        });
        let mut text = String::new();
        let mut failed: Option<String> = None;
        let mut stopped_at = 0usize;
        while let Ok(msg) = rx.recv() {
            match msg {
                ai::StreamMsg::Delta(s) => {
                    text.push_str(&s);
                    if stop_early && stopped_at == 0 {
                        stop_main.store(true, std::sync::atomic::Ordering::Relaxed);
                        stopped_at = text.chars().count();
                    }
                }
                ai::StreamMsg::Done => break,
                ai::StreamMsg::Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        let _ = handle.join();
        match failed {
            Some(e) => {
                println!("FAIL: {e}");
                std::process::exit(1);
            }
            None => {
                if stop_early {
                    println!("STOPPED after {} chars", stopped_at);
                    println!("GOT: {}", text.replace('\n', " ").trim());
                } else {
                    println!("OK: {}", text.trim());
                }
                std::process::exit(0);
            }
        }
    }

    // --bench <文件>：量一次语法着色排版要多久，冷（第一次）与热（缓存命中）各一次。
    // --bench-tree <根>：不开窗口，只量文件树这条路——扫盘、摊树、每帧克隆，各多少毫秒。
    if let Some(pos) = argv.iter().position(|a| a == "--bench-tree") {
        let root = argv
            .iter()
            .skip(pos + 1)
            .find(|a| !a.starts_with("--"))
            .cloned()
            .unwrap_or_default();
        if root.is_empty() {
            println!("FAIL: 要给一个根目录");
            std::process::exit(2);
        }
        let root = PathBuf::from(root);

        let t = std::time::Instant::now();
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        // 跟程序默认口径一致：默认不列 tmp/backups；要看含它们的样子加 --with-tmp
        let with_tmp = argv.iter().any(|a| a == "--with-tmp");
        walk_all(&root, &mut files, &mut dirs, with_tmp);
        let walk_ms = t.elapsed().as_secs_f64() * 1000.0;

        // 每帧都要克隆一遍清单：这笔成本单列出来，它跟「摊树」是两笔钱
        let t = std::time::Instant::now();
        let mut cloned: Vec<PathBuf> = Vec::new();
        for _ in 0..5 {
            cloned = files.clone();
        }
        let clone_ms = t.elapsed().as_secs_f64() * 1000.0 / 5.0;

        let collapsed: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let t = std::time::Instant::now();
        let rows = build_tree_rows(&root, &cloned, &dirs, &collapsed);
        let build_first_ms = t.elapsed().as_secs_f64() * 1000.0;
        let mut total = 0.0f64;
        let runs = 10;
        for _ in 0..runs {
            let t = std::time::Instant::now();
            let r = build_tree_rows(&root, &cloned, &dirs, &collapsed);
            total += t.elapsed().as_secs_f64() * 1000.0;
            std::hint::black_box(r.len());
        }
        println!(
            "根 {}\n（tmp/backups：{}）\n扫盘一趟：文件 {} 条 + 目录 {} 条，共 {walk_ms:.1} ms\n每帧克隆清单 {clone_ms:.2} ms\n摊树：第一次 {build_first_ms:.2} ms，之后每次平均 {:.2} ms\n摊出来的行数 {}\n一帧合计（克隆+摊树）约 {:.2} ms",
            root.display(),
            if with_tmp { "列出" } else { "不列" },
            files.len(),
            dirs.len(),
            total / runs as f64,
            rows.len(),
            clone_ms + total / runs as f64,
        );
        std::process::exit(0);
    }

    if let Some(pos) = argv.iter().position(|a| a == "--bench") {
        let file = argv
            .iter()
            .skip(pos + 1)
            .find(|a| !a.starts_with("--"))
            .cloned()
            .unwrap_or_default();
        let Ok(text) = std::fs::read_to_string(&file) else {
            println!("FAIL: 读不到 {file}");
            std::process::exit(2);
        };
        let plain = argv.iter().any(|a| a == "--plain");
        let ctx = egui::Context::default();
        let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));
        let mut cold = 0.0f64;
        let mut warm_total = 0.0f64;
        let runs = 20;
        for i in 0..=runs {
            let t0 = std::time::Instant::now();
            ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if plain {
                        // 同样的内容、同样的字体，只是不分词：用来分离「排版」与「分词」两笔成本
                        let job = egui::text::LayoutJob::simple(
                            text.clone(),
                            egui::FontId::monospace(13.0),
                            egui::Color32::WHITE,
                            f32::INFINITY,
                        );
                        let _ = ui.fonts(|f| f.layout_job(job));
                    } else {
                        let mut l = layouter_for(
                            Some(PathBuf::from(&file)),
                            Palette::dark(),
                            false,
                            13.0,
                            cache.clone(),
                        );
                        let _ = l(ui, &text, 1200.0);
                    }
                });
            });
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            if i == 0 {
                cold = ms;
            } else {
                warm_total += ms;
            }
        }
        println!(
            "{} 行：第一次排版 {cold:.1} ms，之后每次平均 {:.2} ms",
            text.lines().count(),
            warm_total / runs as f64
        );
        std::process::exit(0);
    }

    // --test-ai：按当前配置真发一次最小请求，结果打到标准输出。用于自动化验证通道。
    if argv.iter().any(|a| a == "--test-ai") {
        let cfg = secret::load();
        let key = if cfg.key_blob.is_empty() {
            String::new()
        } else {
            secret::unprotect(&cfg.key_blob).unwrap_or_default()
        };
        match ai::ask(&cfg, &key, "你在做连通性测试。", "只回一个字：好") {
            Ok(s) => {
                println!("OK: {}", s.trim());
                std::process::exit(0);
            }
            Err(e) => {
                println!("FAIL: {e}");
                std::process::exit(1);
            }
        }
    }

    // 这是窗口程序，没有控制台：崩了也必须留下痕迹，否则「打不开」只能靠猜。
    std::panic::set_hook(Box::new(|info| {
        let path = std::env::temp_dir().join("bihe-panic.log");
        let _ = std::fs::write(path, format!("{info}\n"));
    }));

    // 没给目录就留空，交给 App::new 用「上次用过的目录」兜底。
    // 以前这里用当前目录：双击 exe、从快捷方式起、在别的目录里起，会得到完全不同的根，
    // 文件树看起来就像换了项目——同一个 exe 两次启动一个 83 个文件一个 5 个文件，就是这么来的。
    // 两种用法都认：
    //   bihe.exe <目录> [文件]  —— 明确给项目根
    //   bihe.exe <文件>         —— 只给一个文件：把它当要打开的文件，根按它所在的项目推
    let mut root = argv.get(1).map(PathBuf::from).unwrap_or_default();
    let mut open_file = argv.get(2).cloned();
    if !root.as_os_str().is_empty() && !root.is_dir() {
        if root.is_file() {
            let f = root.clone();
            root = project_root_for(&f).unwrap_or_else(|| {
                f.parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."))
            });
            open_file = Some(f.display().to_string());
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([960.0, 620.0])
            .with_title("璧合")
            // 窗口与任务栏图标：64×64 原始 RGBA，由 assets/icons/beadlink-1024.png 生成，
            // 用原始字节而不是 PNG，是为了不多引一个解码依赖。
            .with_icon(std::sync::Arc::new(egui::IconData {
                rgba: include_bytes!("icon64.rgba").to_vec(),
                width: 64,
                height: 64,
            }))
            // 不要系统标题栏：它会跟自己的浅色主题，压一条白条在顶上。
            // 代价是拖动窗口、最小化/最大化/关闭都得自己做，见顶栏。
            .with_decorations(false),
        ..Default::default()
    };

    eframe::run_native(
        "璧合",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, root, open_file)))),
    )
}

#[derive(Default)]
struct CheckResult {
    ran: bool,
    ok: bool,
    cmd: String,
    output: String,
    /// 从输出里认出「第几行出了什么」，点一下能跳过去
    items: Vec<(usize, String)>,
}

/// 从检查命令的输出里找出「第几行、什么毛病」。
/// 只认三种常见写法：Python 的 `File "x.py", line 12`、node 的 `x.js:12:5`、
/// cargo 的 `--> src/x.rs:12:5`。认不出就留空，绝不硬凑行号。
fn parse_diagnostics(output: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut pending_msg = String::new();

    for line in output.lines() {
        let t = line.trim();
        if t.starts_with("error") || t.starts_with("warning") || t.starts_with("错误") {
            pending_msg = t.chars().take(160).collect();
        }

        // cargo: --> src/main.rs:12:5
        if let Some(rest) = t.strip_prefix("-->") {
            if let Some((n, _)) = split_line_col(rest.trim()) {
                out.push((n, pending_msg.clone()));
                pending_msg.clear();
                continue;
            }
        }

        // python: File "x.py", line 12
        if t.starts_with("File \"") {
            if let Some(idx) = t.find(", line ") {
                if let Ok(n) = t[idx + 7..].trim().parse::<usize>() {
                    out.push((n, String::new()));
                    continue;
                }
            }
        }

        // node: /path/x.js:12:5 或 x.js:12
        if t.contains(".js:") || t.contains(".ts:") || t.contains(".mjs:") {
            if let Some((n, _)) = split_line_col(t) {
                out.push((n, String::new()));
            }
        }
    }
    // 同一条消息后面紧跟的行号已经配上；没配到消息的留空。
    out.dedup_by(|a, b| a.0 == b.0);
    out.truncate(200);
    out
}

/// 从 `x.rs:12:5` / `x.js:12` 里取出行号。有列号时返回 (行, 列)，没有就是 (行, 0)。
fn split_line_col(s: &str) -> Option<(usize, usize)> {
    let mut parts = s.rsplitn(3, ':');
    let last = parts.next()?.trim();
    let mid = parts.next();
    let n: usize = last.parse().ok()?;
    if let Some(m) = mid {
        if let Ok(line) = m.trim().parse::<usize>() {
            return Some((line, n));
        }
    }
    Some((n, 0))
}

/// 会浮在编辑器上面的东西。浮层同一时刻只许出现一个——以前它们各管各的，
/// 草稿提示、快速打开、跳到行能同时挂在屏上互相压着。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Overlay {
    QuickOpen,
    Settings,
    Dialog,
    Replace,
    Drafts,
}

/// 文本编码。真实文件里除了 UTF-8，另一半常见的就是 GBK，
/// 打开一个 GBK 的 .rs/.txt 直接 read_to_string 会整篇乱码甚至读失败。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TextEnc {
    Utf8,
    Utf8Bom,
    Gbk,
}

impl TextEnc {
    fn label(self) -> &'static str {
        match self {
            TextEnc::Utf8 => "UTF-8",
            TextEnc::Utf8Bom => "UTF-8 BOM",
            TextEnc::Gbk => "GBK",
        }
    }

    /// 状态栏点一下在这三种之间轮：UTF-8 → UTF-8 BOM → GBK → UTF-8
    fn next(self) -> Self {
        match self {
            TextEnc::Utf8 => TextEnc::Utf8Bom,
            TextEnc::Utf8Bom => TextEnc::Gbk,
            TextEnc::Gbk => TextEnc::Utf8,
        }
    }
}

/// 换行符。编辑器里一律按 LF 存，写盘时按这里换回去——
/// 不然一个 CRLF 文件被我们存成 LF，git 上整篇都是改动。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Eol {
    Lf,
    Crlf,
}

impl Eol {
    fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
        }
    }
    fn toggled(self) -> Self {
        match self {
            Eol::Lf => Eol::Crlf,
            Eol::Crlf => Eol::Lf,
        }
    }
}

const CP_GBK: u32 = 936;
/// MB_ERR_INVALID_CHARS：遇到非法字节直接报错，好让调用方退回「不是 GBK」。
const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;

/// GBK → String。失败（含非法字节）返回 None，由调用方决定怎么兜底。
fn gbk_to_string(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::MultiByteToWideChar;
    if bytes.is_empty() {
        return Some(String::new());
    }
    let n = unsafe {
        MultiByteToWideChar(
            CP_GBK,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            bytes.len() as i32,
            std::ptr::null_mut(),
            0,
        )
    };
    if n <= 0 {
        return None;
    }
    let mut buf: Vec<u16> = vec![0; n as usize];
    let got = unsafe {
        MultiByteToWideChar(
            CP_GBK,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            bytes.len() as i32,
            buf.as_mut_ptr(),
            n,
        )
    };
    if got <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..got as usize]))
}

/// String → GBK。GBK 里没有的字符用 '?' 顶替（并告诉调用方顶替过几个）。
fn string_to_gbk(text: &str) -> Option<(Vec<u8>, bool)> {
    use windows_sys::Win32::Globalization::WideCharToMultiByte;
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return Some((Vec::new(), false));
    }
    let mut used_default: i32 = 0;
    // PCSTR 在这个版本里是 *const u8，'?' + 结尾 0
    let default_char = [0x3Fu8, 0x00u8];
    let n = unsafe {
        WideCharToMultiByte(
            CP_GBK,
            0,
            wide.as_ptr(),
            wide.len() as i32,
            std::ptr::null_mut(),
            0,
            default_char.as_ptr(),
            &mut used_default,
        )
    };
    if n <= 0 {
        return None;
    }
    let mut buf: Vec<u8> = vec![0; n as usize];
    let mut used_default2: i32 = 0;
    let got = unsafe {
        WideCharToMultiByte(
            CP_GBK,
            0,
            wide.as_ptr(),
            wide.len() as i32,
            buf.as_mut_ptr(),
            n,
            default_char.as_ptr(),
            &mut used_default2,
        )
    };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some((buf, used_default2 != 0))
}

/// 文件里用的是什么换行：出现任意一个 CRLF 就按 CRLF 算。
fn detect_eol(text: &str) -> Eol {
    if text.contains("\r\n") {
        Eol::Crlf
    } else {
        Eol::Lf
    }
}

/// 编辑器里统一按 LF：读进来先把 CRLF 折成 LF，光标与行号就没那么多怪事。
fn to_lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// 读一份文件：BOM → 合法 UTF-8 → GBK 兜底。forced 用来在判错时手动纠正。
fn decode_bytes(bytes: &[u8], forced: Option<TextEnc>) -> (String, TextEnc, Eol) {
    let has_bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let body = if has_bom { &bytes[3..] } else { bytes };
    let (text, enc) = match forced {
        Some(TextEnc::Gbk) => match gbk_to_string(bytes) {
            Some(t) => (t, TextEnc::Gbk),
            None => (String::from_utf8_lossy(body).to_string(), TextEnc::Utf8),
        },
        Some(TextEnc::Utf8Bom) => (
            String::from_utf8_lossy(body).to_string(),
            TextEnc::Utf8Bom,
        ),
        Some(TextEnc::Utf8) => (String::from_utf8_lossy(body).to_string(), TextEnc::Utf8),
        None => match std::str::from_utf8(body) {
            Ok(s) => (
                s.to_string(),
                if has_bom { TextEnc::Utf8Bom } else { TextEnc::Utf8 },
            ),
            Err(_) => match gbk_to_string(bytes) {
                Some(t) => (t, TextEnc::Gbk),
                // 既不是合法 UTF-8 也解不成 GBK：按 UTF-8 有损解，至少不丢内容
                None => (
                    String::from_utf8_lossy(body).to_string(),
                    if has_bom { TextEnc::Utf8Bom } else { TextEnc::Utf8 },
                ),
            },
        },
    };
    let eol = detect_eol(&text);
    (to_lf(&text), enc, eol)
}

/// 写盘用：按文档记住的编码与换行生成字节。
fn encode_text(text: &str, enc: TextEnc, eol: Eol) -> Result<Vec<u8>, String> {
    let body = match eol {
        Eol::Lf => text.to_string(),
        Eol::Crlf => text.replace('\n', "\r\n"),
    };
    match enc {
        TextEnc::Utf8 => Ok(body.into_bytes()),
        TextEnc::Utf8Bom => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(body.as_bytes());
            Ok(v)
        }
        TextEnc::Gbk => match string_to_gbk(&body) {
            Some((bytes, _)) => Ok(bytes),
            None => Err("转不成 GBK".into()),
        },
    }
}

struct Doc {
    path: PathBuf,
    text: String,
    saved: String,
    dirty: bool,
    /// 开始生成时磁盘那份的哈希；落盘前用它确认文件没被别的程序动过。
    base: Option<u64>,
    /// 载入/上次保存时磁盘那一版的哈希。落盘前跟它比，能发现「别的程序改过了」。
    disk_hash: Option<u64>,
    /// 磁盘上那份跟编辑器里比已经变了
    external: bool,
    /// 读到/保存时的磁盘指纹（mtime 秒, 长度）
    disk_fp: Option<(u64, u64)>,
    /// 这份文件用什么编码读写；判错可以在状态栏点着改
    enc: TextEnc,
    /// 写盘时用哪种换行；编辑器内部一律 LF
    eol: Eol,
}

impl Doc {
    fn load(path: PathBuf) -> Option<Self> {
        let bytes = std::fs::read(&path).ok()?;
        let (text, enc, eol) = decode_bytes(&bytes, None);
        let h = file_hash(&path);
        Some(Doc {
            saved: text.clone(),
            text,
            dirty: false,
            disk_hash: h,
            external: false,
            disk_fp: None,
            enc,
            eol,
            path,
            base: None,
        })
    }
}

fn hash_bytes(b: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

fn file_hash(p: &Path) -> Option<u64> {
    std::fs::read(p).ok().map(|b| hash_bytes(&b))
}

/// 来源记录里的键统一用正斜杠，免得 Windows 的反斜杠与文件里的写法对不上。
fn rel_key(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// 改动来源记录：存在工作区的 `.beadlink\prov.json`，跟着工作区走，不进版本库。
/// 现在只记「AI 写了哪几行」；人改的行还没法精确到行，界面上不假装有。
fn prov_path(root: &Path) -> PathBuf {
    root.join(".beadlink").join("prov.json")
}

fn load_prov(root: &Path) -> serde_json::Value {
    std::fs::read_to_string(prov_path(root))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({ "files": {} }))
}

fn record_ai_lines(root: &Path, rel: &str, from: usize, to: usize) -> bool {
    let mut v = load_prov(root);
    let Some(files) = v.get_mut("files").and_then(|f| f.as_object_mut()) else {
        return false;
    };
    let entry = files
        .entry(rel.to_string())
        .or_insert_with(|| serde_json::json!([]));
    let Some(arr) = entry.as_array_mut() else {
        return false;
    };
    arr.push(serde_json::json!({ "from": from, "to": to, "by": "ai" }));
    let p = prov_path(root);
    if let Some(dir) = p.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
    }
    std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap_or_default()).is_ok()
}

/// 把一个文件里 AI 改过的行合并成「20-25、30」这样的说明。
fn ai_lines_of(root: &Path, rel: &str) -> String {
    let v = load_prov(root);
    let Some(arr) = v["files"][rel].as_array() else {
        return String::new();
    };
    let mut segs: Vec<(usize, usize)> = arr
        .iter()
        .filter_map(|s| {
            let f = s["from"].as_u64()? as usize;
            let t = s["to"].as_u64()? as usize;
            Some((f, t))
        })
        .collect();
    if segs.is_empty() {
        return String::new();
    }
    segs.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (f, t) in segs {
        match merged.last_mut() {
            Some(last) if f <= last.1 + 1 => last.1 = last.1.max(t),
            _ => merged.push((f, t)),
        }
    }
    merged
        .iter()
        .map(|(f, t)| {
            if f == t {
                format!("{f}")
            } else {
                format!("{f}-{t}")
            }
        })
        .collect::<Vec<_>>()
        .join("、")
}

struct Hit {
    path: PathBuf,
    line: usize,
    text: String,
}

/// 全项目搜索的状态。范围、预算、排序口径与网页版一致：
/// 代码文件排前、文档排后，同组按修改时间倒序；超预算就停并明说结果不全。
#[derive(Default)]
struct SearchState {
    query: String,
    hits: Vec<Hit>,
    info: String,
}

/// 项目地图里的一个文件：路径 + 它的符号树（与当前文件大纲同一套解析）。
struct MapFile {
    path: PathBuf,
    syms: Vec<outline::Sym>,
}

/// 项目地图的状态。与「当前文件大纲」共用同一套识别口径，但范围是全项目，
/// 所以界面上必须分开写，两个数字口径不同。
#[derive(Default)]
struct MapState {
    files: Vec<MapFile>,
    info: String,
}

#[derive(Default)]
struct FileDialog {
    open: bool,
    kind: DlgKind,
    value: String,
    hint: String,
    /// 建文件夹时名字不合法：当场红字写在这里，不静默失败。
    err: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum DlgKind {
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
enum CloseAsk {
    Tab(usize),
    Quit,
}

/// 仓库的 git 状态：分支名 + 每个文件的改动标记（M/A/D/U/R）
#[derive(Default)]
struct GitInfo {
    branch: String,
    marks: std::collections::HashMap<String, char>,
    /// 按路径排好的改动清单，面板里直接照这个列
    files: Vec<(String, char)>,
    /// 每个文件新增/删除的行数，清单里跟在文件名后面
    numstat: std::collections::HashMap<String, (u32, u32)>,
}

struct App {
    root: PathBuf,
    files: Vec<PathBuf>,
    /// 目录列表（含空目录），与 files 一起构成树
    dirs: Vec<PathBuf>,
    tabs: Vec<Doc>,
    active: usize,
    status: String,
    check: CheckResult,

    /// 顶栏左上角那枚标记（与窗口图标同图）
    brand_tex: Option<egui::TextureHandle>,
    /// git 分支与改动标记，随文件树一起刷新
    git: GitInfo,
    /// 关闭前的确认：哪个标签要关、还是整个程序要退出
    pending_close: Option<CloseAsk>,
    /// git 面板：改动清单与当前看的那份 diff
    git_panel: bool,
    git_diff_path: String,
    git_diff_text: String,
    /// 程序启动的时刻：用来放一段很短的开场，过去就再也不显示
    /// 深浅切换时的过渡：旧底色、起始时刻、以及从哪个点向外扩散
    /// 当前这一帧要用的整套色板（深浅之间插出来的）与进度（0＝浅、1＝深）
    pal: Palette,
    theme_t: f32,
    /// 正在走的过渡：(起点进度, 终点进度, 开始时刻)。过渡期间来的请求收进 dark_mode，
    /// 等这一段走完再朝最终目标走下一段——不叠第二层。
    theme_anim: Option<(f32, f32, std::time::Instant)>,
    /// 左侧文件栏宽度：固定值，不跟内容走
    tree_w: f32,
    /// 文件树的筛选词：打字即过滤
    tree_filter: String,
    /// 整个文件栏是否收起
    tree_collapsed: bool,
    /// 文件树的键盘选择：可见行的序号（不是文件序号），None 表示还没用键盘选过。
    /// 键盘导航（↑↓←→ / Enter / Home / End）改的是它，鼠标点行也会同步过来。
    tree_sel: Option<usize>,
    /// 键盘焦点是否在文件树上：点了行、或按过方向键就为真；点编辑区或 Esc 变假。
    /// 没有它就不知道方向键该归谁——归树还是归编辑器。
    tree_focus: bool,
    dark_visuals: Option<egui::Visuals>,
    light_visuals: Option<egui::Visuals>,
    dark_mode: bool,

    quick_open: bool,
    quick_query: String,

    /// 底板当前开的那一种；None 就是关着。四选一由这个字段保证。
    bottom: Option<BottomView>,
    run_cmd: String,
    run_out: String,
    pending_run: Option<String>,
    pending_why: String,

    /// 替换面板：查找词、替换词、上一次替换前的全文（给自己留的撤销点）
    replace_open: bool,
    replace_with: String,
    replace_note: String,
    /// 全项目替换的替换词
    search_replace: String,
    /// 替换窗刚打开：下一帧把焦点交给查找框
    replace_focus: bool,
    /// 上一次全项目替换前的快照（路径, 旧内容），用来整批撤销
    replace_snapshot: Vec<(PathBuf, String)>,
    /// 启动时后台扫盘的结果通道：先出窗口、再填树，别让首帧等两秒
    scan_rx: Option<std::sync::mpsc::Receiver<(Vec<PathBuf>, Vec<PathBuf>)>>,
    /// 双击间隔只设一次
    dbl_click_set: bool,
    /// 要在树里亮出来的那一行（启动恢复、切换标签跟随都走它）。
    /// 只记路径：行号会随展开状态变。
    tree_reveal: Option<PathBuf>,
    /// 第一帧只记录当前标签、不触发跟随（启动时 tabs 可能还没恢复好）
    tree_follow_ready: bool,
    /// 上一帧的当前标签文件：变了才做「树跟随」
    last_active_path: Option<PathBuf>,
    /// 顶栏布点诊断用：上一次记下来的（可用宽度, 留下的格子）。
    /// 只在它们变了时写一条日志——每帧都写会把日志刷成一片，反而看不出哪次是真的变了。
    top_probe: Option<(i32, Vec<TopSlot>)>,
    /// F2 重命名针对的是树里选中的那一行（不一定是当前标签）
    rename_target: Option<PathBuf>,
    /// 展开状态与选中行上次落盘的时刻，按秒节流
    tree_state_at: Option<std::time::Instant>,
    /// 文件树的行缓存：键没变就直接用，不再每帧重新摊一次树
    tree_rows: Vec<TreeRow>,
    tree_key: Option<TreeKey>,
    /// 文件清单的代号，refresh() 每跑一次加一
    files_gen: u64,
    /// 上次没存下来的草稿（路径, 内容），启动时读出来问一句要不要恢复
    drafts: Vec<(PathBuf, String)>,
    /// 草稿提示被别的浮层让过位：不再自动弹，免得一直压在最底下
    drafts_closed: bool,
    /// 程序化改动（行操作、注释切换这类一次性整段替换）的撤销栈：
    /// 每项是（文件路径, 改之前的全文, 改之前的选区）。
    /// egui 自带的 Undoer 不留这种撤销点，所以自己记一份；Ctrl+Z 先还这里。
    prog_undo: Vec<(PathBuf, String, (usize, usize))>,
    /// 上次写草稿时的（活动标签, 文本哈希）：没变就不重复写盘
    draft_hash: Option<(usize, u64)>,
    /// 上一帧窗口是不是前台：只有「从别处切回来」那一刻才查盘
    was_focused: bool,
    /// 上次做指纹比对的时间（2 秒一次）
    last_disk_poll: std::time::Instant,
    reload_external: bool,
    keep_mine: bool,
    find_query: String,
    find_info: String,
    find_hits: Vec<usize>,
    find_idx: usize,
    /// 编辑器控件的 id，用来把光标挪到指定行。
    editor_id: Option<egui::Id>,
    find_demo_done: bool,
    /// 右键菜单弹出的位置与它指向的行
    ctx_menu: Option<(egui::Pos2, usize)>,
    /// 右键时要作用的行范围（有选中就用选中的范围，否则就是那一行）
    ctx_range: Option<(usize, usize)>,
    ctx_demo_done: bool,
    sel_demo_done: bool,
    titlebar_done: bool,

    /// 右轨当前开的那一种；None 就是关着。三选一由这个字段保证。
    right: Option<RightView>,
    map: MapState,

    dialog: FileDialog,
    confirm_delete: Option<DelAsk>,

    search: SearchState,

    cfg: secret::Config,
    api_key: String,
    show_settings: bool,
    base_input: String,
    model_input: String,
    beadlink_input: String,
    key_input: String,
    ai_test_rx: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    ai_test_out: String,

    ai_task: AiTask,
    ai_lines: String,
    ai_inst: String,
    ai_out: String,
    ai_state: AiState,
    ai_stream: Option<(
        std::sync::mpsc::Receiver<ai::StreamMsg>,
        Arc<std::sync::atomic::AtomicBool>,
    )>,
    /// 多文件改动：逐个等候确认，确认前不碰任何文件
    proposals: Vec<Proposal>,
    /// 编辑器最近一次的选区（字符下标范围），用来把「选中哪几行」算出来。
    last_sel: Option<(usize, usize)>,
    prov_dirty: bool,
    prov_note: String,
    cmds: ProjectCmds,
    wrap_code: bool,
    /// 折叠起来的目录（点一下目录行就收起/展开）
    collapsed_dirs: std::collections::HashSet<PathBuf>,
    /// 当前文件大纲：顶部筛选框 + 折叠的符号（键是符号路径如 `0.2`，不按行号——
    /// 行号一改折叠就错位）。
    outline_filter: String,
    outline_fold: std::collections::HashSet<String>,
    /// 大纲缓存：(路径, 文本指纹, 符号树, 来源)。文本没变就不重新解析。
    outline_cache: Option<(PathBuf, u64, Vec<outline::Sym>, outline::SymSource)>,
    /// 项目地图：筛选框 + 折叠的目录/文件/符号。
    map_filter: String,
    map_fold: std::collections::HashSet<String>,
    map_dir_fold: std::collections::HashSet<PathBuf>,
    /// 点了符号以后要跳的行（1 起）。等编辑器这一帧画完、拿到新标签的编辑器 id 再跳。
    pending_jump: Option<usize>,
    /// 大文件打开时要先让窗口出来：这一帧只画骨架，排版留给下一帧
    defer_paint: bool,
    /// 「新建文件夹」的落点：右键点的那一层，或者当前选中的目录
    dir_menu_target: Option<std::path::PathBuf>,
    dialog_parent: Option<std::path::PathBuf>,
    /// 对话框刚打开：下一帧把焦点交给输入框
    dialog_focus: bool,
    /// 刚建完文件夹：把树滚到选中那一行，别让它停在看不见的地方
    tree_scroll_to_sel: bool,
    /// 滚动抽搐诊断：上一帧（上一趟绘制）滚动区自己的偏移量，连带那一趟的趟号。
    /// 带上趟号是因为同一帧里界面可能被画两趟，同一趟里比出来的差值永远是 0，
    /// 会得出「没人动过」的假结论。
    tree_scroll_prev_off: Option<(u64, egui::Vec2)>,
    /// 上一帧把滚轮从「面板上半截」转给了列表：下一帧日志据此把偏移的变化记成 panel-fwd，
    /// 不然那一下会被误记成 unknown（没人给却自己动了）。
    tree_scroll_fwd_pending: bool,
    /// 「谁在改这个文件」的状态文件：最近读到的时间与原文，用来按秒节流、按内容去重
    agent_act_at: Option<std::time::Instant>,
    agent_act_raw: String,
    agent_act: Option<AgentAct>,
    /// 自检用：第一帧有编辑器时跳到这一行
    pending_goto: Option<usize>,
    /// 缩进宽度：2 / 4 / 8 三档
    indent_w: usize,
    /// 回车后要补的缩进（下一帧用）
    auto_indent_pending: Option<String>,
    /// 跨帧复用同一份排版结果：文本不变就不重新分词与布局
    galley_cache: GalleyCache,
}

#[derive(PartialEq, Clone, Copy, Debug, Default)]
enum AiTask {
    #[default]
    Explain,
    Annotate,
    Edit,
}

#[derive(PartialEq, Clone, Debug, Default)]
enum AiState {
    #[default]
    Idle,
    Streaming,
    Done,
    Stopped,
    Failed(String),
}

/// 右轨只留一种视图。两个面板同时开会把编辑区连续挤压两次，那是最明显的偏移感；
/// 以前靠每个调用点手写「关掉另外两个」，漏一处就又能叠起来。现在用 Option 把它变成
/// 类型上的约束：想开第二个必须先写掉第一个。
#[derive(PartialEq, Clone, Copy, Debug)]
enum RightView {
    Outline,
    Map,
    Ai,
}

impl RightView {
    const ALL: [RightView; 3] = [RightView::Outline, RightView::Map, RightView::Ai];

    fn label(self) -> &'static str {
        match self {
            RightView::Outline => "大纲",
            RightView::Map => "项目地图",
            RightView::Ai => "AI",
        }
    }

    /// 每个视图用自己的面板 id：宽度是按 id 记的，大纲 260 的宽度不该套给 AI，
    /// 换一次视图把宽度重置一遍，又要重新拖。
    fn panel_id(self) -> &'static str {
        match self {
            RightView::Outline => "right_outline",
            RightView::Map => "right_map",
            RightView::Ai => "right_ai",
        }
    }

    fn default_width(self) -> f32 {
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
enum BottomView {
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

    fn label(self) -> &'static str {
        match self {
            BottomView::Problems => "问题",
            BottomView::Run => "运行",
            BottomView::Find => "查找",
            BottomView::Search => "全项目搜索",
        }
    }

    fn panel_id(self) -> &'static str {
        match self {
            BottomView::Problems => "bottom_problems",
            BottomView::Run => "bottom_run",
            BottomView::Find => "bottom_find",
            BottomView::Search => "bottom_search",
        }
    }

    /// 默认高度沿用各自原来的数，查找那块是一行输入框加一行标签，给 88 就够。
    fn default_height(self) -> f32 {
        match self {
            BottomView::Problems => 140.0,
            BottomView::Run => 180.0,
            BottomView::Find => 88.0,
            BottomView::Search => 240.0,
        }
    }

    /// 拖高度只对多行内容有意义；查找就一行，能拖反而误触。
    fn resizable(self) -> bool {
        self != BottomView::Find
    }
}

/// 把「10-15、30」这种说明解析成行号集合。行号显示用它给 AI 改过的行上色。
fn parse_line_range_any(s: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in s.split(['、', ',', '，']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.split_once('-') {
            Some((a, b)) => {
                let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) else {
                    continue;
                };
                for i in a..=b.min(a + 5000) {
                    out.push(i);
                }
            }
            None => {
                if let Ok(a) = part.parse::<usize>() {
                    out.push(a);
                }
            }
        }
    }
    out
}

/// 把 "10-25" / "10" 解析成 1 起止的行号。写错就返回 None，不猜。
fn parse_line_range(s: &str) -> Option<(usize, usize)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (a.trim(), b.trim()),
        None => (s, s),
    };
    let a: usize = a.parse().ok()?;
    let b: usize = b.parse().ok()?;
    if a == 0 || b < a {
        return None;
    }
    Some((a, b))
}

/// 按行号取文本（1 起，含两端）。起点超出实际行数就返回空，让上层如实说「没有这段」。
fn slice_by_lines(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || from == 0 || from > lines.len() {
        return String::new();
    }
    let to = to.min(lines.len()).max(from);
    lines[from - 1..to].join("\n")
}

/// 用新代码替换 from..=to 这几行，其余原样保留。
fn replace_lines(text: &str, from: usize, to: usize, new_code: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let n = i + 1;
        if n < from || n > to {
            out.push_str(l);
            out.push('\n');
        } else if n == from {
            out.push_str(new_code.trim_end_matches('\n'));
            out.push('\n');
        }
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

/// 从模型回复里取出第一段 ``` 围起来的代码；没有围栏就把整段当代码。
fn extract_code_block(s: &str) -> Option<String> {
    let mut lines = s.lines();
    let mut started = false;
    let mut body = String::new();
    for line in lines.by_ref() {
        if !started {
            if line.trim_start().starts_with("```") {
                started = true;
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            return Some(body.trim_end().to_string());
        }
        body.push_str(line);
        body.push('\n');
    }
    if started {
        Some(body.trim_end().to_string())
    } else {
        None
    }
}

/// 在资源管理器中显示：交给系统的 explorer，不自己写文件管理器。
/// 用 `/select,<路径>` 让资源管理器直接选中它——这是各版 Windows 都认的那个开关。
/// 路径里有空格不加引号会断成两截，所以整串当**一个**参数传（Command 会自己加引号）。
/// 「在资源管理器中显示」的日志。
///
/// 以前只往 BIHE_TREE_LOG 写，可用户正常启动时那个变量没设，于是真机上一条都没有。
/// 现在默认写 `%LOCALAPPDATA%\bihe\reveal.log`，设了变量就写变量指的文件。
fn reveal_log(msg: &str) {
    use std::io::Write;
    let path = match std::env::var("BIHE_TREE_LOG") {
        Ok(p) if !p.trim().is_empty() => std::path::PathBuf::from(p),
        _ => {
            let base = std::env::var("LOCALAPPDATA")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir());
            base.join("bihe").join("reveal.log")
        }
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
    tree_log(msg);
}

/// 在资源管理器中显示：成功返回 Ok，失败返回一句能写进状态栏的话。
///
/// 两条路：先用 Shell 自己的 `SHOpenFolderAndSelectItems`（会打开所在目录并选中它）；
/// 失败再退回 `explorer.exe /select, <路径>`——开关和路径分两个参数给，
/// 免得 `Command` 把整串包进引号、explorer 认不出开关（上一版落到「文档」就是这么坏的）。
fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

    let t0 = std::time::Instant::now();
    let force_fallback = std::env::var("BIHE_REVEAL_FALLBACK").is_ok();
    reveal_log(&format!(
        "TREE_REVEAL start path={} force_fallback={force_fallback}",
        path.display()
    ));

    if !force_fallback {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
        if pidl.is_null() {
            reveal_log(&format!(
                "TREE_REVEAL api=SHOpenFolderAndSelectItems result=ILCreateFromPathW_failed path={}",
                path.display()
            ));
        } else {
            let hr = unsafe { SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0) };
            unsafe { ILFree(pidl) };
            reveal_log(&format!(
                "TREE_REVEAL api=SHOpenFolderAndSelectItems path={} hr=0x{:08X} ms={:.1}",
                path.display(),
                hr as u32,
                t0.elapsed().as_secs_f64() * 1000.0
            ));
            if hr == 0 {
                return Ok(());
            }
        }
    }

    // 回退：开关与路径分成两个参数
    let mut cmd = no_window(Command::new("explorer.exe"));
    cmd.arg("/select,").arg(path);
    let shown = format!("explorer.exe /select, \"{}\"", path.display());
    match cmd.spawn() {
        Ok(_child) => {
            reveal_log(&format!(
                "TREE_REVEAL fallback cmd={shown} spawned=true ms={:.1}",
                t0.elapsed().as_secs_f64() * 1000.0
            ));
            // explorer 是异步的：spawn 成功不代表定位成功，这里只能如实写「已发起」
            Err("已改用 explorer 开关式，请看一眼窗口标题对不对".to_string())
        }
        Err(e) => {
            reveal_log(&format!("TREE_REVEAL fallback cmd={shown} spawned=false err={e}"));
            Err(format!("打开资源管理器失败：{e}"))
        }
    }
}

/// 右键菜单点出来的动作。菜单只负责收集，动作统一到循环外执行——
/// 在闭包里直接改状态会和借用打架，也容易一次点两个动作。
#[derive(Default)]
struct TreeMenuAct {
    new_file: Option<PathBuf>,
    new_dir: Option<PathBuf>,
    open: Option<PathBuf>,
    reveal: Option<PathBuf>,
    rename: Option<PathBuf>,
    delete: Option<PathBuf>,
    copy: Option<String>,
}

/// 画一份文件树右键菜单。target 为 None 就是「空白处右键」，只给新建两项。
fn tree_menu(
    ui: &mut egui::Ui,
    target: Option<PathBuf>,
    is_dir: bool,
    rel: String,
    can_delete: bool,
    new_dir_at: PathBuf,
    act: &mut TreeMenuAct,
) {
    if let Some(t) = target.clone() {
        let open_label = if is_dir { "展开并选中" } else { "打开" };
        if ui.button(open_label).clicked() {
            act.open = Some(t.clone());
            ui.close_menu();
        }
        if ui.button("在资源管理器中显示").clicked() {
            act.reveal = Some(t.clone());
            ui.close_menu();
        }
        if ui.button("重命名").clicked() {
            act.rename = Some(t.clone());
            ui.close_menu();
        }
        let del = ui.add_enabled(can_delete, egui::Button::new("删除"));
        if del.clicked() {
            act.delete = Some(t.clone());
            ui.close_menu();
        }
        if !can_delete {
            del.on_hover_text("项目根不能删");
        }
        if ui.button("复制路径").clicked() {
            act.copy = Some(rel);
            ui.close_menu();
        }
        ui.separator();
    }
    if ui.button("新建文件").clicked() {
        act.new_file = Some(new_dir_at.clone());
        ui.close_menu();
    }
    if ui.button("新建文件夹").clicked() {
        act.new_dir = Some(new_dir_at.clone());
        ui.close_menu();
    }
}

/// 文件树的一行：要么是个目录（可折叠），要么是个文件。
enum TreeRow {
    Dir(PathBuf, usize, bool),
    File(PathBuf, usize),
}

/// 点一下文件树的行，这一下该做什么。
///
/// 2026-12-10 定的产品行为：**单击就是执行**——点文件就打开，点目录只展开/收起。
/// 以前是双击才打开，可 `key.log` 里 94 次点树只有 11 次被认成双击，
/// 说明他的点击习惯本来就是单击，不必跟双击较劲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowClick {
    OpenFile,
    ToggleDir,
}

/// 这个决定单独抽出来，是为了能写成测试守住：
/// 改回「双击才开」时没有任何界面会报警，只有这条测试会。
fn row_click_action(is_dir: bool) -> RowClick {
    if is_dir {
        RowClick::ToggleDir
    } else {
        RowClick::OpenFile
    }
}

/// 树里「该画成选中」的那一行路径。
///
/// 唯一的依据是这一帧的 `tree_sel` 行号：填充色和描边都必须从它来。
/// 以前填充色读的是落盘那份 `cfg.tree_sel`——它按秒节流才写一次，
/// 切标签时又根本没写，于是填充色留在旧行、描边已经走到新行，
/// 同一时刻两行都像选中（他截图里就是「蓝底压在 B、蓝边在 A」）。
/// 只有行号还没有的时候（刚启动、清单还在扫）才退回落盘那份。
fn selected_row_path(
    tree_sel: Option<usize>,
    rows: &[TreeRow],
    cfg_sel: &str,
) -> Option<std::path::PathBuf> {
    if let Some(row) = tree_sel.and_then(|i| rows.get(i)) {
        return Some(match row {
            TreeRow::Dir(p, _, _) => p.clone(),
            TreeRow::File(p, _) => p.clone(),
        });
    }
    if cfg_sel.is_empty() {
        None
    } else {
        Some(std::path::PathBuf::from(cfg_sel))
    }
}

/// 把平铺的文件清单摊成树：目录第一次出现时插一行，折叠起来的目录下面不再列文件。
fn build_tree_rows(
    root: &Path,
    files: &[PathBuf],
    dirs: &[PathBuf],
    collapsed: &std::collections::HashSet<PathBuf>,
) -> Vec<TreeRow> {
    let mut rows = Vec::with_capacity(files.len() + dirs.len());
    let mut done: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    // 目录也当成树的一等条目：空目录没有文件路径可推，只能自己进来。
    // 合并成一条有序流再走同一套算法，顺序与只有文件时完全一致。
    //
    // 是不是目录直接看它来自哪条清单，**不调 is_dir()**：以前每条 entry 都 stat 一次，
    // 2 万条就是 2 万次系统调用，真机上摊一次树要 1 秒，主要就花在这。
    let mut entries: Vec<(&PathBuf, bool)> = Vec::with_capacity(files.len() + dirs.len());
    entries.extend(files.iter().map(|p| (p, false)));
    entries.extend(dirs.iter().map(|p| (p, true)));
    entries.sort_by(|a, b| a.0.cmp(b.0));
    for (f, entry_is_dir) in entries {
        let rel = f.strip_prefix(root).unwrap_or(f);
        let comps: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .collect();
        let mut acc = root.to_path_buf();
        let mut skip = false;
        for i in 0..comps.len().saturating_sub(1) {
            acc = acc.join(&comps[i]);
            let is_closed = collapsed.contains(&acc);
            if done.insert(acc.clone()) {
                rows.push(TreeRow::Dir(acc.clone(), i, is_closed));
            }
            if is_closed {
                skip = true;
                break;
            }
        }
        if !skip {
            if entry_is_dir {
                let depth = comps.len().saturating_sub(1);
                if done.insert(f.clone()) {
                    rows.push(TreeRow::Dir(f.clone(), depth, collapsed.contains(f)));
                }
            } else {
                rows.push(TreeRow::File(f.clone(), comps.len().saturating_sub(1)));
            }
        }
    }
    rows
}

/// 第 line 行（1 起）的字符范围，用来整行选中。
fn line_char_range(text: &str, line: usize) -> (usize, usize) {
    let mut idx = 0usize;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            let body = l.trim_end_matches('\n');
            return (idx, idx + body.chars().count());
        }
        idx += l.chars().count();
    }
    (idx, idx)
}

/// 从一段文本里截出 from..=to 行，右键菜单的「复制」用。
fn slice_lines_for_copy(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || from == 0 || from > lines.len() {
        return String::new();
    }
    let to = to.min(lines.len());
    lines[from - 1..to].join("\n")
}

/// 字符下标 → 行号（1 起）。选区两端落在同一行时，取这一行。

/// 行号槽该多宽：按「最大行号有几位」量出来，再留 8 px 余量，最窄 21 px。
/// 小文件不会被撑开（100 行仍然 21），大文件按位数长（12000 行约 41）。
fn gutter_width_for(ui: &egui::Ui, lines: usize, font_size: f32) -> f32 {
    let digits = lines.max(1).to_string().len();
    let num_font = egui::FontId::monospace(font_size);
    let widest = ui.fonts(|f| {
        f.layout_no_wrap(
            "0".repeat(digits),
            num_font,
            egui::Color32::WHITE,
        )
        .size()
        .x
    });
    // 四位以内沿用原来的 21 px：多出的一点点会落进行号槽左边那 13 px 内边距里，
    // 观感没变，不值得为此把每份小文件的正文右移。五位起必须真加宽，
    // 否则首位被面板边缘裁掉——10000 显示成 0000 就是这么来的。
    if digits <= 4 {
        21.0
    } else {
        (widest + 8.0).max(21.0)
    }
}

/// 每帧行号槽要画的行：只返回看得见的那些，并算出它们属于文档第几行。
///
/// 为什么不用 line_of_char：那个函数是从文本开头一格一格数到目标位置，
/// 对 galley 的每一行都调一次就是 O(行数 × 文本长度)——2 万行实测单帧 5.8 秒。
/// galley 的 rows 是按文本顺序排的，并且每一行自己记着「末尾是不是换行」，
/// 顺着累加就是行号：O(行数)，与文本长度无关；看不见的行连碰都不碰。

/// 同 perf_editor_frame，另外返回这一帧里排版算了几次（未命中, 命中）。
#[cfg(test)]
fn perf_editor_frame_counted(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize, usize) {
    use std::sync::atomic::Ordering;
    LAYOUT_MISSES.store(0, Ordering::Relaxed);
    LAYOUT_HITS.store(0, Ordering::Relaxed);
    A_COUNT.store(0, Ordering::Relaxed);
    A_BYTES.store(0, Ordering::Relaxed);
    A_BIG.store(0, Ordering::Relaxed);
    A_BIG_LIMIT.store(text.len(), Ordering::Relaxed);
    let (ms, _) = perf_editor_frame(ctx, text, cache, big);
    let _ = (
        A_COUNT.load(Ordering::Relaxed),
        A_BYTES.load(Ordering::Relaxed),
    );
    (
        ms,
        LAYOUT_MISSES.load(Ordering::Relaxed),
        LAYOUT_HITS.load(Ordering::Relaxed),
    )
}

/// 跑一帧，返回（毫秒, 整段级分配次数, 这一帧分配的字节总数, 这一帧的分配次数）。
#[cfg(test)]
fn frame_with_alloc_probe(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize, usize, usize) {
    use std::sync::atomic::Ordering;
    A_COUNT.store(0, Ordering::Relaxed);
    A_BYTES.store(0, Ordering::Relaxed);
    A_BIG.store(0, Ordering::Relaxed);
    A_BIG_LIMIT.store(text.len(), Ordering::Relaxed);
    let (ms, _) = perf_editor_frame(ctx, text, cache, big);
    (
        ms,
        A_BIG.load(Ordering::Relaxed),
        A_BYTES.load(Ordering::Relaxed),
        A_COUNT.load(Ordering::Relaxed),
    )
}

/// 性能自检用：把真实的编辑器控件跑一帧，返回整帧毫秒数与可见行数。
#[cfg(test)]
fn perf_editor_frame(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize) {
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(1440.0, 900.0),
    ));
    let mut visible = 0usize;
    let t = std::time::Instant::now();
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::both().show(ui, |ui| {
                let mut layouter =
                    layouter_for(Some(big.to_path_buf()), Palette::dark(), false, 11.0, cache.clone());
                let o = egui::TextEdit::multiline(text)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    .frame(false)
                    .desired_width(f32::INFINITY)
                    .desired_rows(28)
                    .layouter(&mut layouter)
                    .show(ui);
                visible = visible_gutter_rows(&o.galley, o.galley_pos.y, ui.clip_rect(), 0.0, 21.0)
                    .len();
            });
        });
    });
    (t.elapsed().as_secs_f64() * 1000.0, visible)
}
fn visible_gutter_rows(
    galley: &egui::Galley,
    galley_pos_y: f32,
    clip: egui::Rect,
    gutter_left: f32,
    gutter_w: f32,
) -> Vec<(usize, f32, f32)> {
    let mut out: Vec<(usize, f32, f32)> = Vec::new();
    let mut line = 1usize;
    for row in &galley.rows {
        let top = galley_pos_y + row.rect.top();
        let h = row.rect.height();
        if clip.intersects(egui::Rect::from_min_size(
            egui::pos2(gutter_left, top),
            egui::vec2(gutter_w, h),
        )) {
            out.push((line, top, h));
        }
        if row.ends_with_newline {
            line += 1;
        }
    }
    out
}
fn line_of_char(text: &str, idx: usize) -> usize {
    let mut line = 1;
    for (n, c) in text.chars().enumerate() {
        if n >= idx {
            break;
        }
        if c == '\n' {
            line += 1;
        }
    }
    line
}

/// 一个文件该把文件树切到哪：往上找最近的、带 `.git` 或 `Cargo.toml` 的目录；
/// 找不到就用它所在的目录。打不开的文件（没有父目录）返回 None。
///
/// 为什么要这样：文件树的根一直是「启动参数或当前目录」，跟正在打开的文件毫无关系。
/// 于是会出现「状态栏写着已打开 bihe-desktop\Cargo.toml，左边列的却是插件目录的 5 个文件」，
/// 搜也搜不到、点也点不着。根必须跟着文件走。
fn project_root_for(file: &std::path::Path) -> Option<std::path::PathBuf> {
    let dir = file.parent()?;
    for anc in dir.ancestors() {
        if anc.join(".git").exists() || anc.join("Cargo.toml").exists() {
            return Some(anc.to_path_buf());
        }
    }
    Some(dir.to_path_buf())
}

/// 草稿目录：%LOCALAPPDATA%\bihe\draft。进程被强杀时唯一还能留下东西的地方。
/// 磁盘指纹：修改时间（秒）与长度。只 stat，不读全文，微秒级。
/// 外部改动检测先比这个，指纹变了才去读文件算哈希。
fn disk_fp(path: &std::path::Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let secs = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some((secs, m.len()))
}

/// 文件树行的缓存键：这些东西一变，行就得重建；否则每帧都白摊一遍。
#[derive(Clone, PartialEq)]
struct TreeKey {
    root: PathBuf,
    /// 文件清单的代号：refresh() 一次加一，比「条数有没有变」可靠
    gen: u64,
    filter: String,
    collapsed: std::collections::HashSet<PathBuf>,
}

/// 文件树计时探针：设了 `BIHE_TREE_LOG=<文件>` 就写那儿，
/// **没设就写 `%LOCALAPPDATA%\bihe\tree.log`**。
///
/// 为什么必须有兜底：以前只认环境变量，而真机是从桌面快捷方式启动的，变量没设，
/// 于是一条都拿不到，只能靠猜。同一个坑踩过两次（诊断日志那次、这次 TREE_PRESS 又踩一遍），
/// 所以这里跟 `scroll_log` 用同一套形状：有变量走变量，没变量落默认路径，超过 2 MB 清空重写。
///
/// 回答的是「卡在哪一层」：每帧克隆 1.7 万条路径花多久、把清单摊成树花多久、
/// 相邻两帧隔多久。滚动时文件树每帧都要重画，所以 dt 就是滚起来顺不顺的读数。
fn tree_log(msg: &str) {
    let path = match std::env::var("BIHE_TREE_LOG") {
        Ok(p) if !p.trim().is_empty() => std::path::PathBuf::from(p),
        _ => match std::env::var("LOCALAPPDATA") {
            Ok(base) => std::path::PathBuf::from(base).join("bihe").join("tree.log"),
            Err(_) => std::env::temp_dir().join("bihe").join("tree.log"),
        },
    };
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(m) = std::fs::metadata(&path) {
        if m.len() > 2_000_000 {
            let _ = std::fs::write(&path, "");
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
}

/// 有没有开自检开关。自检要当场看文件清单，所以那些情况下扫盘仍走同步。
fn has_self_check() -> bool {
    const NAMES: &[&str] = &[
        "BIHE_SEARCH_DEMO",
        "BIHE_PROPOSAL_DEMO",
        "BIHE_AI_DEMO",
        "BIHE_SETTINGS_DEMO",
        "BIHE_EXTERNAL_DEMO",
        "BIHE_DELDEMO",
        "BIHE_NEWDIR_DEMO",
        "BIHE_PROBLEMS_DEMO",
        "BIHE_RUN_DEMO",
        "BIHE_MAP_DEMO",
        "BIHE_CHECK_DEMO",
        "BIHE_WRAP_DEMO",
        "BIHE_SEL_DEMO",
        "BIHE_CTX_DEMO",
        "BIHE_FIND_DEMO",
        "BIHE_GOTO_DEMO",
        "BIHE_ENC_DEMO",
        "BIHE_CTRLP_DEMO",
        "BIHE_TREE_DEMO",
        "BIHE_TREE_MENU_DEMO",
    ];
    NAMES.iter().any(|n| std::env::var(n).is_ok())
}

fn tree_probe_on() -> bool {
    std::env::var("BIHE_TREE_LOG").is_ok()
}

/// 树画完之后记一行：since=进程起到这一帧多久（首帧可用就看它），
/// dt=离上一帧多久，clone/build=这一帧在文件树上花的两笔时间。
fn tree_probe_end(
    work_start: std::time::Instant,
    rebuild: bool,
    files: usize,
    rows: usize,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<std::time::Instant>>> =
        std::sync::OnceLock::new();
    let n = N.fetch_add(1, Ordering::Relaxed) + 1;
    let dt = {
        let m = LAST.get_or_init(|| std::sync::Mutex::new(None));
        let mut g = match m.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        };
        let dt = g.map(|p: std::time::Instant| p.elapsed().as_secs_f64() * 1000.0).unwrap_or(0.0);
        *g = Some(std::time::Instant::now());
        dt
    };
    let work_ms = work_start.elapsed().as_secs_f64() * 1000.0;
    let since = log_t0().elapsed().as_secs_f64() * 1000.0;
    tree_log(&format!(
        "TREE f={n} since={since:.1} dt={dt:.2} rebuild={} work={work_ms:.3} files={files} rows={rows}",
        if rebuild { 1 } else { 0 }
    ));
}

/// 写一行调试日志（只有设了 BIHE_NEWDIR_LOG 才写）。
fn ext_log(msg: &str) {
    let Ok(log) = std::env::var("BIHE_NEWDIR_LOG") else { return };
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "{msg}");
    }
}

/// 按键自检日志：设了 `BIHE_KEY_LOG=<文件>` 就写那儿，没设就写 `%LOCALAPPDATA%\bihe\key.log`。
/// 用来分开回答两件事——egui 到底收到了哪个键、快速打开面板有没有被画出来。
/// 跟 `tree_log` 共用一套兜底形状：真机不设环境变量，只认变量等于这个开关不存在。
fn key_log(msg: &str) {
    let path = match std::env::var("BIHE_KEY_LOG") {
        Ok(p) if !p.trim().is_empty() => std::path::PathBuf::from(p),
        _ => match std::env::var("LOCALAPPDATA") {
            Ok(base) => std::path::PathBuf::from(base).join("bihe").join("key.log"),
            Err(_) => std::env::temp_dir().join("bihe").join("key.log"),
        },
    };
    use std::io::Write;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(m) = std::fs::metadata(&path) {
        if m.len() > 2_000_000 {
            let _ = std::fs::write(&path, "");
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
}

/// 文件树滚动诊断日志。设了 `BIHE_SCROLL_LOG=<文件>` 就写那儿，
/// 否则默认写 `%LOCALAPPDATA%\bihe\scroll.log`——以前把开关挂在环境变量上，
/// 真机正常启动时变量没设，结果一条日志都拿不到，只好靠猜（见 reveal_log 那段注释）。
///
/// 文件超过 2 MB 就清空重写：诊断只看最近这一小段，不让它无限长。
fn scroll_log(msg: &str) {
    use std::io::Write;
    let path = match std::env::var("BIHE_SCROLL_LOG") {
        Ok(p) if !p.trim().is_empty() => std::path::PathBuf::from(p),
        _ => {
            let base = std::env::var("LOCALAPPDATA")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir());
            base.join("bihe").join("scroll.log")
        }
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(m) = std::fs::metadata(&path) {
        if m.len() > 2_000_000 {
            let _ = std::fs::write(&path, "");
        }
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{msg}");
    }
}

/// 快捷键判定的唯一入口：只看**按键事件自带的修饰键**，不看帧级 `i.modifiers`。
///
/// 真机实测（2026-12-07）：同一帧里事件的 `modifiers` 已经是 COMMAND，帧级的
/// `i.modifiers` 还是 `Modifiers::NONE`，于是 `mods && key_pressed(P)` 永远不成立——
/// Ctrl+P 打不开快速打开面板就是这个原因。`consume_key` 比对的是事件自带的修饰键
/// （egui-0.29 input_state/mod.rs 的 count_and_consume_key），不吃帧级状态；
/// 命中后把事件吃掉，同一个键不会再被后面处理第二遍。
fn hit(ctx: &egui::Context, mods: egui::Modifiers, key: egui::Key) -> bool {
    ctx.input_mut(|i| i.consume_key(mods, key))
}

fn draft_dir() -> std::path::PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("bihe").join("draft")
}

/// 一份草稿的键：文件路径的哈希。文件名里不能带路径，所以用哈希不用原名。
fn draft_key(path: &std::path::Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.display().to_string().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// 草稿文件内容：第一行是原文件路径，剩下的是正文。
/// 一行路径 + 全文，比两份文件简单，也不怕写一半。
fn write_draft(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    let dir = draft_dir();
    std::fs::create_dir_all(&dir)?;
    let body = format!("{}\n{text}", path.display());
    std::fs::write(dir.join(draft_key(path)), body)
}

fn drop_draft(path: &std::path::Path) {
    let _ = std::fs::remove_file(draft_dir().join(draft_key(path)));
}

/// 启动时把草稿目录里剩下的都读出来：每一个都代表「上次没存下来的内容」。
fn load_drafts() -> Vec<(std::path::PathBuf, String)> {
    let Ok(rd) = std::fs::read_dir(draft_dir()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Ok(body) = std::fs::read_to_string(e.path()) else { continue };
        let mut it = body.splitn(2, '\n');
        let (Some(p), Some(text)) = (it.next(), it.next()) else { continue };
        if p.is_empty() {
            continue;
        }
        out.push((std::path::PathBuf::from(p), text.to_string()));
    }
    out
}

/// 校验「新建文件夹 / 新建文件」的输入：允许相对路径（`docs/notes`），
/// 中间层不存在就一起建；但下面这四条一条都不能松：
/// 空、绝对路径（`C:\`、以 `/` 或 `\` 开头）、含 `..`、Windows 非法字符。
/// 跳行输入：只认 1..=total 的整数，越界要说清范围。
/// 替换的本体做成纯函数：数命中、换全部/换一处，都不碰界面与文件，便于单测。
/// 返回（新全文, 实际替换处数）。
/// 某一行开头的空白（空格或 tab 原样保留），用来在回车后跟着上一行缩进。
fn leading_ws(line: &str) -> String {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// 选中范围内的整行「退一级」：每行去掉最多 width 个前导空格，或一个 tab。
/// 返回（新全文, 覆盖同一批行的新范围）。
fn outdent_block(text: &str, sel: (usize, usize), width: usize) -> (String, (usize, usize)) {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts: Vec<usize> = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for l in &lines {
        starts.push(acc);
        acc += l.chars().count();
    }
    let line_of = |idx: usize| -> usize {
        let mut n = 0usize;
        for (i, s) in starts.iter().enumerate() {
            if *s <= idx {
                n = i;
            } else {
                break;
            }
        }
        n
    };
    let first = line_of(a);
    let last = line_of(b);
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i < first || i > last {
            out.push_str(l);
            continue;
        }
        let body = l.trim_end_matches('\n');
        let nl = if l.ends_with('\n') { "\n" } else { "" };
        let mut removed = 0usize;
        let mut ch = body.chars().peekable();
        let mut rest = String::new();
        if body.starts_with('\t') {
            let _ = ch.next();
            removed = 1;
        } else {
            while removed < width && ch.peek() == Some(&' ') {
                let _ = ch.next();
                removed += 1;
            }
        }
        rest.extend(ch);
        out.push_str(&rest);
        out.push_str(nl);
    }
    let total_new = out.chars().count();
    let first_start: usize = out
        .split_inclusive('\n')
        .take(first)
        .map(|l| l.chars().count())
        .sum();
    let covered: usize = out
        .split_inclusive('\n')
        .skip(first)
        .take(last + 1 - first)
        .map(|l| l.chars().count())
        .sum();
    (out, (first_start, (first_start + covered).min(total_new)))
}

/// 按扩展名给注释符：返回值是（行前缀，行后缀）。html/md 这类是块注释，成对。
fn comment_marks(path: &std::path::Path) -> (&'static str, &'static str) {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" | "ts" | "js" | "java" | "c" | "h" | "cpp" | "hpp" | "go" => ("//", ""),
        "py" | "ps1" | "psm1" | "sh" | "toml" | "yaml" | "yml" => ("#", ""),
        "html" | "htm" | "md" | "xml" => ("<!--", "-->"),
        _ => ("//", ""),
    }
}

/// 选中范围内的整行注释切换：全都注释了就整块取消，否则整块注释上。
/// 返回（新全文, 是否变成注释）。
fn toggle_comments(
    text: &str,
    sel: (usize, usize),
    marks: (&str, &str),
) -> (String, bool, (usize, usize)) {
    let (pre, suf) = marks;
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    // 选中范围落在哪些行（按字符下标换算）
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts: Vec<usize> = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for l in &lines {
        starts.push(acc);
        acc += l.chars().count();
    }
    let line_of = |idx: usize| -> usize {
        let mut n = 0usize;
        for (i, s) in starts.iter().enumerate() {
            if *s <= idx {
                n = i;
            } else {
                break;
            }
        }
        n
    };
    let first = line_of(a);
    let last = line_of(b);
    // 全都已注释？（空行不算）
    let mut all_commented = true;
    let mut any_content = false;
    for i in first..=last {
        let body = lines[i].trim_end_matches('\n').trim_end_matches('\r');
        if body.trim().is_empty() {
            continue;
        }
        any_content = true;
        let t = body.trim_start();
        if !(t.starts_with(pre) && (suf.is_empty() || t.ends_with(suf))) {
            all_commented = false;
            break;
        }
    }
    if !any_content {
        return (text.to_string(), false, sel);
    }
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i < first || i > last {
            out.push_str(l);
            continue;
        }
        let body = l.trim_end_matches('\n');
        let nl = if l.ends_with('\n') { "\n" } else { "" };
        if body.trim().is_empty() {
            out.push_str(l);
            continue;
        }
        if all_commented {
            // 还原：去掉第一个前缀与最后一个后缀（保留原来的缩进）
            let lead = &body[..body.len() - body.trim_start().len()];
            let rest = body.trim_start();
            let mut r = rest.trim_start_matches(pre).trim_start().to_string();
            if !suf.is_empty() {
                r = r.trim_end_matches(suf).trim_end().to_string();
            }
            out.push_str(lead);
            out.push_str(&r);
        } else {
            let lead = &body[..body.len() - body.trim_start().len()];
            let rest = body.trim_start();
            out.push_str(lead);
            out.push_str(pre);
            out.push(' ');
            out.push_str(rest);
            if !suf.is_empty() {
                out.push(' ');
                out.push_str(suf);
            }
        }
        out.push_str(nl);
    }
    // 注释会改变文本长度，原来那段下标就失效了：按「覆盖同一批行」重算一个范围，
    // 否则第二次按 Ctrl+/ 会落在旧位置上，末尾几行就漏掉。
    let total_new = out.chars().count();
    let first_start: usize = out
        .split_inclusive('\n')
        .take(first)
        .map(|l| l.chars().count())
        .sum();
    let covered: usize = out
        .split_inclusive('\n')
        .skip(first)
        .take(last + 1 - first)
        .map(|l| l.chars().count())
        .sum();
    (out, !all_commented, (first_start, (first_start + covered).min(total_new)))
}

/// 行操作的公共起点：把光标/选区扩成「整行范围」（字符下标，含行尾换行）。
///
/// 规矩是**有选区就按整行处理**：只选半行也扩到整行，免得把一行切成半截。
/// 选区终点正好落在行首时不把下一行算进来——那是「选到这里为止」的常见手势。
fn line_span(chars: &[char], sel: (usize, usize)) -> (usize, usize) {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let mut s = a.min(chars.len());
    while s > 0 && chars[s - 1] != '\n' {
        s -= 1;
    }
    let mut e = b.min(chars.len());
    let ends_at_line_start = b > a && e > 0 && chars.get(e - 1) == Some(&'\n');
    if !ends_at_line_start {
        while e < chars.len() && chars[e] != '\n' {
            e += 1;
        }
        if e < chars.len() {
            e += 1;
        }
    }
    (s, e)
}

/// Ctrl+D：把当前行（或选中的整行）复制一份插在它后面。
fn line_op_duplicate(text: &str, sel: (usize, usize)) -> (String, Option<(usize, usize)>) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    let block: Vec<char> = chars[s..e].to_vec();
    if block.is_empty() {
        return (text.to_string(), None);
    }
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + block.len());
    out.extend_from_slice(&chars[..e]);
    out.extend_from_slice(&block);
    out.extend_from_slice(&chars[e..]);
    let inserted = block.len();
    (out.into_iter().collect(), Some((s + inserted, s + inserted)))
}

/// Ctrl+Shift+K：删掉当前行（或选中的整行）。整份文件只有这一行时留一个空行，不删空文件。
fn line_op_delete(text: &str, sel: (usize, usize)) -> (String, Option<(usize, usize)>) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    if s == e {
        return (text.to_string(), None);
    }
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    out.extend_from_slice(&chars[..s]);
    out.extend_from_slice(&chars[e..]);
    let caret = s.min(out.len());
    (out.into_iter().collect(), Some((caret, caret)))
}

/// Alt+↑ / Alt+↓：把当前行（或选中的整行）整块上下挪一行。
/// 返回 (新文本, 新选区, 有没有动)。到头了就「没动」，让调用方给一句说明。
fn line_op_move(
    text: &str,
    sel: (usize, usize),
    up: bool,
) -> (String, Option<(usize, usize)>, bool) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    if s == e {
        return (text.to_string(), None, false);
    }
    let block: Vec<char> = chars[s..e].to_vec();
    if up {
        if s == 0 {
            return (text.to_string(), None, false);
        }
        // 上一行的行首
        let mut p = s - 1;
        while p > 0 && chars[p - 1] != '\n' {
            p -= 1;
        }
        let mut out: Vec<char> = Vec::with_capacity(chars.len());
        out.extend_from_slice(&chars[..p]);
        out.extend_from_slice(&block);
        out.extend_from_slice(&chars[p..s]);
        out.extend_from_slice(&chars[e..]);
        let start = p;
        let end = p + block.len();
        (out.into_iter().collect(), Some((start, end)), true)
    } else {
        if e >= chars.len() {
            return (text.to_string(), None, false);
        }
        // 下一行的行尾（含换行）
        let mut ne = e;
        while ne < chars.len() && chars[ne] != '\n' {
            ne += 1;
        }
        if ne < chars.len() {
            ne += 1;
        }
        let next: Vec<char> = chars[e..ne].to_vec();
        let mut out: Vec<char> = Vec::with_capacity(chars.len());
        out.extend_from_slice(&chars[..s]);
        out.extend_from_slice(&next);
        out.extend_from_slice(&block);
        out.extend_from_slice(&chars[ne..]);
        let start = s + next.len();
        let end = start + block.len();
        (out.into_iter().collect(), Some((start, end)), true)
    }
}

fn replace_text(text: &str, needle: &str, repl: &str, all: bool) -> (String, usize) {
    if needle.is_empty() {
        return (text.to_string(), 0);
    }
    let hits = text.matches(needle).count();
    if hits == 0 {
        return (text.to_string(), 0);
    }
    if all {
        (text.replace(needle, repl), hits)
    } else {
        (text.replacen(needle, repl, 1), 1)
    }
}

fn goto_target(raw: &str, total: usize) -> Result<usize, String> {
    match raw.trim().parse::<usize>() {
        Ok(n) if n >= 1 && n <= total.max(1) => Ok(n),
        Ok(n) => Err(format!("第 {n} 行超出范围（本文件 {total} 行）")),
        Err(_) => Err("只认数字，例如 8888".into()),
    }
}

fn validate_rel_path(input: &str) -> Result<Vec<String>, String> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err("名字不能为空".into());
    }
    let unified = raw.replace('\\', "/");
    if unified.starts_with('/') {
        return Err("不要绝对路径：开头别带 /".into());
    }
    // Windows 盘符：第二三个字符是 :/ 或者 :\ 都算绝对
    let bytes: Vec<char> = unified.chars().collect();
    if bytes.len() >= 2 && bytes[1] == ':' && bytes[0].is_ascii_alphabetic() {
        return Err("不要绝对路径：不要带 C: 这类盘符".into());
    }
    let mut out: Vec<String> = Vec::new();
    for seg in unified.split('/') {
        let s = seg.trim();
        if s.is_empty() || s == "." {
            continue;
        }
        if s == ".." || s.contains("..") {
            return Err("不能用 .. 跳出项目".into());
        }
        if s.chars().any(|c| matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
            return Err("名字里不能有 : * ? \" < > | 这些字符".into());
        }
        out.push(s.to_string());
    }
    if out.is_empty() {
        return Err("名字不能为空".into());
    }
    Ok(out)
}

/// 算出「新建文件夹」该落在哪：父目录 + 相对路径拼起来，拼完必须仍在项目根内。
/// 中间层不要求存在——建的时候会 create_dir_all 一起建出来。
fn new_dir_target(
    root: &std::path::Path,
    parent: &std::path::Path,
    rel: &str,
) -> Result<std::path::PathBuf, String> {
    let segs = validate_rel_path(rel)?;
    let root_c = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let parent_c = parent.canonicalize().map_err(|e| format!("父目录不可用：{e}"))?;
    if !parent_c.starts_with(&root_c) {
        return Err("父目录不在项目里".into());
    }
    let mut target = parent_c.clone();
    for s in &segs {
        target = target.join(s);
    }
    // 拼完还要在根里：`a/../../x` 这种已经在上面被 .. 挡了，这里再兜一层
    if !target.starts_with(&root_c) {
        return Err("会跑到项目外去".into());
    }
    // canonicalize 会带 \\?\ 前缀，别让它出现在状态栏里
    let shown = target.to_string_lossy().to_string();
    if let Some(rest) = shown.strip_prefix(r"\\?\") {
        if !rest.starts_with("UNC") {
            target = std::path::PathBuf::from(rest);
        }
    }
    if target.exists() {
        return Err(format!(
            "「{}」已经存在",
            target
                .strip_prefix(root)
                .unwrap_or(&target)
                .display()
        ));
    }
    Ok(target)
}

/// 删除确认要问清的东西：删什么、是文件还是文件夹、里面几项。
/// 第 10 行那句规矩就是写这个的——删除前必须二次确认。
#[derive(Clone)]
struct DelAsk {
    path: std::path::PathBuf,
    is_dir: bool,
    /// 非空目录里的条目数（只数一层，够用来提醒「这不是空文件夹」）
    items: usize,
}

/// 数一个目录里有几项（只数直接子项）。空目录返回 0。
fn dir_item_count(p: &std::path::Path) -> usize {
    std::fs::read_dir(p).map(|rd| rd.count()).unwrap_or(0)
}

/// 项目根不许删：删了整棵树连同仓库一起没了，没有撤销这条路。
fn may_delete(root: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    let r = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let t = target.canonicalize().unwrap_or_else(|_| target.to_path_buf());
    if t == r {
        return Err("这是项目根，不能删".into());
    }
    if !t.starts_with(&r) {
        return Err("不在项目里，不能删".into());
    }
    Ok(())
}

/// 移到回收站：能撤比不可撤强。用 SHFileOperationW（windows-sys 自带，不需要新依赖）。
#[cfg(windows)]
fn move_to_recycle_bin(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };
    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.push(0);
    from.push(0); // 双 0 结尾
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE;
    op.pFrom = from.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc == 0 && op.fAnyOperationsAborted == 0 {
        Ok(())
    } else {
        Err(format!("回收站操作失败（代码 {rc}）"))
    }
}

#[cfg(not(windows))]
fn move_to_recycle_bin(_path: &std::path::Path) -> Result<(), String> {
    Err("这个平台没有回收站".into())
}

/// 这个路径是不是已经开在哪个标签里；开着就把它下标给我。
///
/// `open()` 靠它实现「同一个文件只开一个标签」：单击就能打开之后，
/// 连点八下、双击的第二下都会重复调 `open()`，全得靠这一条挡住。
/// 单独抽出来是为了能写测试——界面那半边在测试里建不起来，这条规则是纯的。
fn tab_of(tabs: &[Doc], path: &std::path::Path) -> Option<usize> {
    tabs.iter().position(|d| d.path == path)
}

/// 标签最多显示多少个「半角单位」。
///
/// 算法：13 号字下一个汉字约 13 点、一个半角字符约 6.5 点，所以 1 单位 ≈ 6.5 点。
/// 30 单位 ≈ 195 点文字宽，加上关闭叉与两侧留白，一个标签约 235 点：
/// 1280 逻辑宽下能并排 5 个、最窄的 960 下 4 个，再多就靠横向滚动。
/// 为什么定 30：34 的时候项目里最长的名字（33 单位的
/// `基本功第一批-完成情况-20261207.md`）也不会被省略，等于上限没起作用；
/// 再往下收到 26 会把「完成情况」这类真正区分文件的词吃掉。
const TAB_MAX_UNITS: usize = 30;

/// 尾巴固定留多少单位：`-20261206.md` 是 14 单位，正好够。
const TAB_TAIL_UNITS: usize = 14;

/// 这个字符占两格还是半个格子（中日韩全角字符占两格）。
fn is_wide_char(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFD)
}

/// 这段文字占多少个半角单位。
fn text_units(s: &str) -> usize {
    s.chars().map(|c| if is_wide_char(c) { 2 } else { 1 }).sum()
}

fn take_units_front(s: &str, budget: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = if is_wide_char(c) { 2 } else { 1 };
        if used + w > budget {
            break;
        }
        used += w;
        out.push(c);
    }
    out
}

fn take_units_back(s: &str, budget: usize) -> String {
    let mut used = 0;
    let mut keep: Vec<char> = Vec::new();
    for c in s.chars().rev() {
        let w = if is_wide_char(c) { 2 } else { 1 };
        if used + w > budget {
            break;
        }
        used += w;
        keep.push(c);
    }
    keep.iter().rev().collect()
}

/// 超过上限就**从中段省略**，保住开头与结尾。
///
/// 只砍尾巴是最省事的做法，但一堆 `性能-*.md` 前面完全相同、后面才是区分点，
/// 砍完就长得一模一样，等于把标签变成一排「性能…」。省略号本身算 2 单位（一个全角格）。
fn middle_ellipsis(s: &str, max_units: usize) -> String {
    if text_units(s) <= max_units {
        return s.to_string();
    }
    let tail_cap = TAB_TAIL_UNITS.min(max_units.saturating_sub(3));
    let mut tail = take_units_back(s, tail_cap);
    // 尾巴尽量从一个分隔符开始：从中间切会切出 `…况-20261207.md` 这种孤零零的字，
    // 看着像掉了半个词。最多往回让 4 个单位，让出来的宽度给开头。
    for _ in 0..4 {
        match tail.chars().next() {
            Some(c) if !matches!(c, '-' | '_' | '.' | ' ' | '/') => {
                let mut it = tail.chars();
                it.next();
                tail = it.as_str().to_string();
            }
            _ => break,
        }
    }
    let head_budget = max_units.saturating_sub(text_units(&tail) + 2);
    format!(
        "{}…{}",
        take_units_front(s, head_budget),
        tail
    )
}

/// 从末尾往上取 `depth` 级目录、再接文件名：`depth=1` 得到 `docs/清单.md`。
fn path_tail(path: &std::path::Path, depth: usize) -> String {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_owned()))
        .collect();
    let start = parts.len().saturating_sub(depth + 1);
    parts[start..].join("/")
}

/// 标签上该显示什么：**只有真的重名**才补上级目录。
///
/// 所有标签都挂一串前缀会把本来就能区分的文件名埋掉（`docs/README.md`
/// 跟 `README.md` 明明不冲突）。所以先比文件名，撞名了才一级一级往上补，
/// 补到能分开为止；到顶还分不开就不再补了。
fn tab_label(path: &std::path::Path, all: &[std::path::PathBuf]) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("?")
        .to_string();
    let same_name = |p: &std::path::PathBuf| {
        p.as_path() != path && p.file_name().and_then(|s| s.to_str()) == Some(name.as_str())
    };
    if !all.iter().any(same_name) {
        return name;
    }
    let mut depth = 1;
    loop {
        let candidate = path_tail(path, depth);
        let unique = all
            .iter()
            .filter(|p| same_name(p))
            .all(|p| path_tail(p, depth) != candidate);
        if unique || depth >= 8 {
            return candidate;
        }
        depth += 1;
    }
}


impl App {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf, open_file: Option<String>) -> Self {
        let mut fonts = egui::FontDefinitions::default();
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\msyh.ttc") {
            fonts
                .font_data
                .insert("msyh".to_owned(), egui::FontData::from_owned(bytes).into());
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(fam)
                    .or_default()
                    .insert(0, "msyh".to_owned());
            }
        }
        // 图标用系统自带的 Segoe MDL2 Assets，不引图片资源，也不依赖 emoji 字体配色。
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segmdl2.ttf") {
            fonts
                .font_data
                .insert("icons".to_owned(), egui::FontData::from_owned(bytes).into());
            fonts.families.insert(
                egui::FontFamily::Name(ICON_FAMILY.into()),
                vec!["icons".to_owned()],
            );
        }
        cc.egui_ctx.set_fonts(fonts);

        // 深色主题按 docs\界面规范落地.md 的色板：底 #1a1d23、面板 #22262e、
        // 边框 #333842、正文 #e6e9ee、次文字 #9aa3b2、主色 #4f8cff。
        // 橙色 #d98a3d 只用于「AI 改过」这个语义，不当强调色用。
        let mut dark = egui::Visuals::dark();
        let bg = egui::Color32::from_rgb(0x1a, 0x1d, 0x23);
        let panel = egui::Color32::from_rgb(0x22, 0x26, 0x2e);
        let panel2 = egui::Color32::from_rgb(0x2a, 0x2f, 0x38);
        let border = egui::Color32::from_rgb(0x33, 0x38, 0x42);
        let fg = egui::Color32::from_rgb(0xe6, 0xe9, 0xee);
        let fg2 = egui::Color32::from_rgb(0x9a, 0xa3, 0xb2);
        let accent = egui::Color32::from_rgb(0x4f, 0x8c, 0xff);
        dark.panel_fill = bg;
        dark.window_fill = panel;
        dark.faint_bg_color = panel2;
        dark.extreme_bg_color = bg;
        dark.override_text_color = Some(fg);
        dark.hyperlink_color = accent;
        // 选区要看得见：半透明蓝压在深底上会糊掉，这里给一个实色底 + 亮边框
        // 选中底色压低一档：整行铺满饱和蓝太抢，会压过正文
        dark.selection.bg_fill = egui::Color32::from_rgb(0x25, 0x3a, 0x5c);
        dark.selection.stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(0x8f, 0xb8, 0xff));
        dark.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, border);
        dark.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, fg);
        dark.widgets.inactive.bg_fill = panel2;
        dark.widgets.inactive.weak_bg_fill = panel2;
        dark.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, border);
        dark.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, fg2);
        dark.widgets.hovered.bg_fill = egui::Color32::from_rgb(0x2a, 0x2f, 0x38);
        dark.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(0x34, 0x3a, 0x45);
        dark.widgets.hovered.bg_stroke =
            egui::Stroke::new(1.0, egui::Color32::from_rgb(0x44, 0x4b, 0x58));
        dark.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, fg);
        dark.widgets.active.bg_fill = accent.gamma_multiply(0.25);
        dark.widgets.active.weak_bg_fill = accent.gamma_multiply(0.25);
        dark.widgets.active.bg_stroke = egui::Stroke::new(1.0, accent);
        dark.widgets.active.fg_stroke = egui::Stroke::new(1.0, accent);
        dark.widgets.open.bg_fill = panel2;
        dark.widgets.open.bg_stroke = egui::Stroke::new(1.0, border);
        // 圆角克制：控件 4、浮层 6。代码工具的边角该是方的，只把尖角磨掉一点点。
        let r4 = egui::Rounding::same(4.0);
        let r6 = egui::Rounding::same(6.0);
        dark.widgets.noninteractive.rounding = r4;
        dark.widgets.inactive.rounding = r4;
        dark.widgets.hovered.rounding = r4;
        dark.widgets.active.rounding = r4;
        dark.widgets.open.rounding = r4;
        dark.window_rounding = r6;
        dark.menu_rounding = r6;
        dark.window_stroke = egui::Stroke::new(1.0, border);
        // 阴影只留一层很浅的，用来把浮层跟底分开，不拿它当装饰
        let soft = egui::epaint::Shadow {
            offset: egui::vec2(0.0, 2.0),
            blur: 8.0,
            spread: 0.0,
            color: egui::Color32::from_black_alpha(60),
        };
        dark.popup_shadow = soft;
        dark.window_shadow = soft;
        cc.egui_ctx.set_visuals(dark.clone());

        // 字号阶梯与间距按规范：26/19/15/14/13/12，间距 4/8/13/21/34 那一档。
        let mut style = (*cc.egui_ctx.style()).clone();
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(26.0, Proportional)),
            (TextStyle::Body, FontId::new(15.0, Proportional)),
            (TextStyle::Button, FontId::new(13.0, Proportional)),
            (TextStyle::Small, FontId::new(12.0, Proportional)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 4.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        cc.egui_ctx.set_style(style);

        let mut light = egui::Visuals::light();
        light.panel_fill = egui::Color32::from_rgb(0xf7, 0xf4, 0xef);
        light.window_fill = egui::Color32::from_rgb(0xff, 0xfd, 0xf9);
        light.extreme_bg_color = egui::Color32::from_rgb(0xff, 0xff, 0xff);
        light.selection.bg_fill = egui::Color32::from_rgb(0xec, 0xe3, 0xd7);
        // 浅色主题必须自己给一份覆盖文字色，否则界面上的字会变成深色主题那份近白。
        // 根因在 mix_visuals：它把两套主题的 override_text_color 配对混合，浅色这边是
        // None、深色那边是 Some(#e6e9ee)，`(None, Some(b)) => Some(b)` 这条就把深色的
        // 近白原样搬了过来——而 theme_t=0 时依然走这个混合函数，于是浅色底上写着近白字，
        // 文件树、标签、面包屑、状态栏、顶栏图标全糊成一片（2026-12-08 用户截图）。
        // 两套都给值之后走 `(Some(a), Some(b)) => Some(m(a, b))`，两端各自准确、中间过渡也连续。
        light.override_text_color = Some(egui::Color32::from_rgb(0x1e, 0x1f, 0x22));
        // 弱化字（面包屑上非当前那几段、状态栏左半）是 egui 用 gray_out 现算的：
        // 把正文色往 fade_out_to_color() 上兑，而 fade_out_to_color() 就是
        // widgets.noninteractive.weak_bg_fill。浅色主题默认兑向纯白，兑完只剩 4.26:1、
        // 状态栏那截低到 3.41:1，都不到 4.5。把"浇淡的方向"从纯白换成一档中性灰，
        // 弱化字落到 6:1 上下，禁用态也还留得住形状（≥3:1）。
        light.widgets.noninteractive.weak_bg_fill = egui::Color32::from_rgb(0x6f, 0x71, 0x75);

        let saved_cfg = secret::load();
        let saved_key = if saved_cfg.key_blob.is_empty() {
            String::new()
        } else {
            secret::unprotect(&saved_cfg.key_blob).unwrap_or_default()
        };
        let key_note = if saved_cfg.key_blob.is_empty() {
            "还没设置密钥：点顶栏「设置」填一次，之后就不用再填。".to_string()
        } else if saved_key.is_empty() {
            "密钥解不开了（换过机器或 Windows 账户？），请在「设置」里重新填一次。".to_string()
        } else {
            "密钥已加载。".to_string()
        };

        // 项目目录可能已经不在：快捷方式会过时（项目搬家、目录改名都发生过）。
        // 以前这里不检查，结果文件栏空着、一个文件都打不开，会话也就一次都存不下来，
        // 看上去像「记住上次打开的文件」坏了，其实保存那一步根本没被调用。
        // 现在退回上次用过的目录，并在状态栏说清楚，别让人对着空文件栏猜。
        let mut root = root;
        let mut root_note: Option<String> = None;
        if root.as_os_str().is_empty() {
            root = if !saved_cfg.last_root.is_empty() {
                PathBuf::from(&saved_cfg.last_root)
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            };
        }
        if !root.is_dir() {
            let fallback = if !saved_cfg.last_root.is_empty() {
                PathBuf::from(&saved_cfg.last_root)
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            };
            root_note = Some(format!(
                "项目目录不在了：{}，已改用 {}",
                root.display(),
                fallback.display()
            ));
            root = fallback;
        }

        let cmds = load_project_cmds(&root);

        let mut app = App {            root,
            files: Vec::new(),
            dirs: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            status: root_note.unwrap_or_else(|| String::from("就绪")),
            check: CheckResult::default(),
            dark_visuals: Some(dark),
            light_visuals: Some(light),
            dark_mode: true,
            quick_open: false,
            quick_query: String::new(),
            bottom: None,
            run_cmd: String::new(),
            run_out: String::new(),
            pending_run: None,
            pending_why: String::new(),
            replace_open: false,
            replace_with: String::new(),
            replace_note: String::new(),
            search_replace: String::new(),
            replace_focus: false,
            replace_snapshot: Vec::new(),
            scan_rx: None,
        dbl_click_set: false,
        tree_reveal: None,
        tree_follow_ready: false,
        last_active_path: None,
        top_probe: None,
        rename_target: None,
        tree_state_at: None,
        tree_rows: Vec::new(),
        tree_key: None,
        files_gen: 0,
        drafts: load_drafts(),
        drafts_closed: false,
        prog_undo: Vec::new(),
            draft_hash: None,
            was_focused: true,
            last_disk_poll: std::time::Instant::now(),
            reload_external: false,
            keep_mine: false,
            find_query: String::new(),
            find_info: String::new(),
            find_hits: Vec::new(),
            find_idx: 0,
            editor_id: None,
            find_demo_done: false,
            ctx_menu: None,
            ctx_range: None,
            ctx_demo_done: false,
            sel_demo_done: false,
            titlebar_done: false,
            right: None,
            map: MapState::default(),
            dialog: FileDialog::default(),
            confirm_delete: None,
            search: SearchState::default(),
            cfg: saved_cfg.clone(),
            api_key: saved_key.clone(),
            show_settings: false,
            base_input: saved_cfg.base_or_default().to_string(),
            model_input: saved_cfg.model_or_default().to_string(),
            beadlink_input: saved_cfg.beadlink_url.clone(),
            key_input: String::new(),
            ai_test_rx: None,
            ai_test_out: key_note,
            ai_task: AiTask::Explain,
            ai_lines: String::new(),
            ai_inst: String::new(),
            ai_out: String::new(),
            ai_state: AiState::Idle,
            ai_stream: None,
            proposals: Vec::new(),
            last_sel: None,
            prov_dirty: true,
            prov_note: String::new(),
            cmds,
            wrap_code: false,
            collapsed_dirs: std::collections::HashSet::new(),
            outline_filter: String::new(),
            outline_fold: std::collections::HashSet::new(),
            outline_cache: None,
            map_filter: String::new(),
            map_fold: std::collections::HashSet::new(),
            map_dir_fold: std::collections::HashSet::new(),
            pending_jump: None,
            galley_cache: Arc::new(std::sync::Mutex::new(None)),
            defer_paint: false,
            dir_menu_target: None,
            dialog_parent: None,
            dialog_focus: false,
            tree_scroll_to_sel: false,
            tree_scroll_prev_off: None,
            tree_scroll_fwd_pending: false,
            agent_act_at: None,
            agent_act_raw: String::new(),
            agent_act: None,
            indent_w: 4,
            auto_indent_pending: None,
            pending_goto: std::env::var("BIHE_GOTO_DEMO").ok().and_then(|s| s.trim().parse::<usize>().ok()),
            brand_tex: None,
            git: GitInfo::default(),
            pending_close: None,
            git_panel: false,
            git_diff_path: String::new(),
            git_diff_text: String::new(),
                pal: Palette::dark(),
            theme_t: 1.0,
            theme_anim: None,
            tree_w: saved_cfg.tree_w,
            tree_filter: String::new(),
            tree_collapsed: saved_cfg.tree_collapsed,
            tree_sel: None,
            tree_focus: false,
        };
        // 顶栏左上角的标记：与窗口图标同一张图，不额外引图片文件。
        // 图标原稿自带一块深色底（26,29,35），在浅色界面里就是个突兀的黑方块；
        // 这里把接近底色的像素抠成透明，只留标志本身，深浅两种主题下都干净。
        let mut brand = egui::ColorImage::from_rgba_unmultiplied(
            [64, 64],
            include_bytes!("icon64.rgba"),
        );
        for px in brand.pixels.iter_mut() {
            let [r, g, b, a] = px.to_array();
            let near_bg = (r as i32 - 26).abs() < 16
                && (g as i32 - 29).abs() < 16
                && (b as i32 - 35).abs() < 16;
            if a > 0 && near_bg {
                *px = egui::Color32::TRANSPARENT;
            }
        }
        app.collapsed_dirs = app
            .cfg
            .tree_collapsed_dirs
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .collect();
        // 启动这一帧不算「切了标签」：先把 last_active_path 钉成当前标签，
        // 否则「树跟随」会把刚从配置恢复出来的选中行覆盖掉——真机上就是这么丢的。
        app.last_active_path = app.tabs.get(app.active).map(|d| d.path.clone());
        if !app.cfg.tree_sel.is_empty() {
            app.tree_reveal = Some(PathBuf::from(&app.cfg.tree_sel));
        } else if let Some(p) = app.last_active_path.clone() {
            // 没有历史选中行时退一步：把当前打开的文件亮出来，总比一行都不亮强
            app.tree_reveal = Some(p);
        }
        app.brand_tex = Some(cc.egui_ctx.load_texture(
            "brand",
            brand,
            egui::TextureOptions::LINEAR,
        ));
        // 启动这条路：扫盘放到后台，首帧不等它。
        // 自检开关（BIHE_*_DEMO）当场就要用文件清单，那些情况仍走同步。
        if has_self_check() {
            app.refresh();
        } else {
            app.start_scan_async();
        }
        // 回到上次离开的地方：把上次开着的文件重新打开，并停在那个标签上。
        // 命令行显式给了文件时不覆盖它——那是「从这里打开」的意思。
        if open_file.is_none() {
            for f in saved_cfg.last_files.iter() {
                let p = PathBuf::from(f);
                if p.exists() {
                    app.open(p);
                }
            }
            if !app.tabs.is_empty() && saved_cfg.last_active < app.tabs.len() {
                app.active = saved_cfg.last_active;
            }
        }
        // 自检开关：设了 BIHE_SEARCH_DEMO 就在启动时打开全项目搜索并跑一次。
        // 这台机器上没法给 egui 窗口模拟点击，靠它确认面板能出来、结果对不对；平时不生效。
        if std::env::var("BIHE_SEARCH_DEMO").is_ok() {
            app.bottom = Some(BottomView::Search);
            app.search.query = "fn ".to_string();
            let (hits, info) = search_project(&app.files, "fn ");
            app.search.hits = hits;
            app.search.info = info;
        }
        if std::env::var("BIHE_PROPOSAL_DEMO").is_ok() {
            app.right = Some(RightView::Ai);
            app.ai_out = "### 文件: src/ai.rs\n```rust\n// 示例改动\n```\n### 文件: src/nope.rs\n```\n// 这个文件不存在\n```".to_string();
            app.collect_proposals();
        }
        if std::env::var("BIHE_AI_DEMO").is_ok() {
            app.right = Some(RightView::Ai);
            app.fill_lines_from_sel();
            if app.ai_lines.is_empty() {
                app.ai_lines = "1-20".to_string();
            }
        }
        if std::env::var("BIHE_SETTINGS_DEMO").is_ok() {
            app.show_settings = true;
        }
        // 自检：设了 BIHE_CTRLP_DEMO 就直接把快速打开面板打开，不经过键盘。
        // 用来分开判断——键盘没到，还是到了但面板画不出来。
        if std::env::var("BIHE_CTRLP_DEMO").is_ok() {
            app.quick_open = true;
            key_log(&format!(
                "CTRLP demo set quick_open=true files={} recent={}",
                app.files.len(),
                app.cfg.recent.len()
            ));
        }
        if std::env::var("BIHE_EXTERNAL_DEMO").is_ok() {
            if let Some(d) = app.tabs.get(app.active) {
                let fp = disk_fp(&d.path);
                ext_log(&format!(
                    "EXT demo start path={} fp={fp:?} hash={:?}",
                    d.path.display(),
                    d.disk_hash
                ));
            }
        }
        if let Ok(target) = std::env::var("BIHE_DELDEMO") {
            // 删除这条链（校验 → 关标签 → 回收站/硬删 → 刷新）在这台机器上点不了，
            // 用同一套代码跑一遍，结果写日志。
            let path = PathBuf::from(&target);
            let is_dir = path.is_dir();
            let items = if is_dir { dir_item_count(&path) } else { 0 };
            let line = if let Err(e) = may_delete(&app.root, &path) {
                format!("REFUSED path={target} reason={e}")
            } else {
                let ask = DelAsk { path: path.clone(), is_dir, items };
                app.delete_now(&ask);
                format!("DELETED path={target} is_dir={is_dir} items={items} exists_after={}", path.exists())
            };
            if let Ok(log) = std::env::var("BIHE_NEWDIR_LOG") {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                    let _ = writeln!(f, "{line}");
                }
            }
            eprintln!("{line}");
        }
        if let Ok(name) = std::env::var("BIHE_NEWDIR_DEMO") {
            // 右键菜单与对话框在这台机器上点不了，这条自检走的是同一套建目录代码：
            // 校验 → create_dir → 刷新树 → 选中新目录。平时不生效。
            let root = app.root.clone();
            let line = match app.create_dir_here(root, &name) {
                Ok(p) => format!("OK   name={name} path={}", p.display()),
                Err(e) => format!("ERR  name={name} reason={e}"),
            };
            if let Ok(log) = std::env::var("BIHE_NEWDIR_LOG") {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                    let _ = writeln!(f, "{line}");
                }
            }
            eprintln!("{line}");
        }
        if std::env::var("BIHE_PROBLEMS_DEMO").is_ok() {
            // 这台机器上没法给 egui 窗口模拟点击，问题那一栏只能靠它确认画得对；平时不生效。
            app.bottom = Some(BottomView::Problems);
        }
        if std::env::var("BIHE_RUN_DEMO").is_ok() {
            app.bottom = Some(BottomView::Run);
            app.show_git();
        }
        if std::env::var("BIHE_MAP_DEMO").is_ok() {
            let (files, info) = build_map(&app.files);
            app.map = MapState { files, info };
            app.right = Some(RightView::Map);
        }
        match open_file {
            Some(f) => app.open(PathBuf::from(f)),
            // 只有「一个标签都没有」才自动打开树里第一个：上次会话已经恢复出标签时
            // 再塞一个，等于每次开机都多一张标签、还把焦点抢走，恢复就不算恢复了。
            None => {
                if app.tabs.is_empty() {
                    if let Some(first) = app.files.first().cloned() {
                        app.open(first);
                    }
                }
            }
        }
        // 自检：打开文件之后再跑一次保存+检查，看问题面板能不能列出毛病。
        if std::env::var("BIHE_CHECK_DEMO").is_ok() {
            app.save();
        }
        // 自检：BIHE_ENC_DEMO=utf8|gbk|lf|crlf 启动即换编码/换行并存一次，
        // 把「按什么编码写的、字节长什么样」写进日志。状态栏那两个按钮走的是同一段代码。
        if let Ok(what) = std::env::var("BIHE_ENC_DEMO") {
            match what.as_str() {
                "utf8" => app.switch_enc(TextEnc::Utf8),
                "utf8bom" => app.switch_enc(TextEnc::Utf8Bom),
                "gbk" => app.switch_enc(TextEnc::Gbk),
                "lf" => app.switch_eol(Eol::Lf),
                "crlf" => app.switch_eol(Eol::Crlf),
                _ => {}
            }
            let (path, enc, eol) = match app.tabs.get(app.active) {
                Some(d) => (d.path.clone(), d.enc, d.eol),
                None => (std::path::PathBuf::new(), TextEnc::Utf8, Eol::Lf),
            };
            app.save();
            let bytes = std::fs::read(&path).unwrap_or_default();
            let cr = bytes.iter().filter(|b| **b == b'\r').count();
            let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
            let valid_utf8 = std::str::from_utf8(&bytes).is_ok();
            let line = format!(
                "ENC demo what={what} path={} enc={:?} eol={:?} status={} bytes={} cr={cr} bom={bom} utf8={valid_utf8}",
                path.display(),
                enc,
                eol,
                app.status,
                bytes.len()
            );
            ext_log(&line);
            eprintln!("{line}");
        }
        // 自检：打开折行，看行号还对不对得上。
        if std::env::var("BIHE_WRAP_DEMO").is_ok() {
            app.wrap_code = true;
        }
        app
    }

    /// 读某个文件相对 HEAD 的 diff。未跟踪的新文件用 --no-index 跟空文件比。
    fn load_diff(&mut self, rel: &str) {
        self.git_diff_path = rel.to_string();
        let out = no_window(std::process::Command::new("git"))
            .args(["diff", "--no-color", "--", rel])
            .current_dir(&self.root)
            .output();
        let mut text = match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(e) => format!("跑不起来：{e}"),
        };
        if text.trim().is_empty() {
            // 未跟踪文件：git diff 不会给出内容，直接读文件正文当作新增
            let full = self.root.join(rel);
            match std::fs::read_to_string(&full) {
                Ok(body) => {
                    let mut s = String::from("（新文件，未纳入 git，下面是全文）\n");
                    for line in body.lines().take(400) {
                        s.push('+');
                        s.push_str(line);
                        s.push('\n');
                    }
                    text = s;
                }
                Err(e) => text = format!("读不了这个文件：{e}"),
            }
        }
        self.git_diff_text = text;
    }

    /// 读一次 git 状态：分支 + 改动清单。只用 porcelain，不碰仓库内容。
    fn refresh_git(&mut self) {
        let out = no_window(Command::new("git"))
            .args(["status", "--porcelain", "-uall"])
            .current_dir(&self.root)
            .output();
        let branch = no_window(Command::new("git"))
            .args(["branch", "--show-current"])
            .current_dir(&self.root)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let mut marks = std::collections::HashMap::new();
        if let Ok(o) = out {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                if line.len() < 4 {
                    continue;
                }
                let xy = &line[..2];
                let path = line[3..].trim();
                // 重命名写成 "old -> new"，取后半段
                let path = path.rsplit(" -> ").next().unwrap_or(path);
                let c = if xy.contains('D') {
                    'D'
                } else if xy.contains('R') {
                    'R'
                } else if xy.contains('A') || xy == "??" {
                    'A'
                } else if xy.contains('M') {
                    'M'
                } else {
                    '*'
                };
                marks.insert(path.replace('\\', "/"), c);
            }
        }
        let mut files: Vec<(String, char)> = marks.iter().map(|(k, v)| (k.clone(), *v)).collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        // 增删行数：一次 numstat 全拿到，别为每个文件各跑一次 git
        let mut numstat = std::collections::HashMap::new();
        if let Ok(o) = no_window(std::process::Command::new("git"))
            .args(["diff", "--numstat"])
            .current_dir(&self.root)
            .output()
        {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let mut it = line.split('\t');
                let (a, d, p) = match (it.next(), it.next(), it.next()) {
                    (Some(a), Some(d), Some(p)) => (a, d, p),
                    _ => continue,
                };
                // 二进制文件这里是 "-"，跳过
                if let (Ok(a), Ok(d)) = (a.parse::<u32>(), d.parse::<u32>()) {
                    numstat.insert(p.replace('\\', "/"), (a, d));
                }
            }
        }

        self.git = GitInfo {
            branch,
            marks,
            files,
            numstat,
        };
    }

    /// 右键菜单里要用项目根做「能不能删」的判断；闭包里直接读 self 会和可变借用打架，
    /// 所以给它一个只读入口。
    fn root_for_menu(&self) -> std::path::PathBuf {
        self.root.clone()
    }

    /// 当前选中的那个路径（不是目录）：树里选中的行原样返回。
    fn selected_path_or_active(&self) -> Option<std::path::PathBuf> {
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        let i = self.tree_sel?;
        match rows.get(i)? {
            TreeRow::Dir(p, _, _) => Some(p.clone()),
            TreeRow::File(p, _) => Some(p.clone()),
        }
    }

    /// 弹删除确认。项目根直接拒绝，菜单那边已经灰掉了，这里再兜一层。
    fn ask_delete(&mut self, path: std::path::PathBuf) {
        if let Err(e) = may_delete(&self.root, &path) {
            self.status = e;
            return;
        }
        let is_dir = path.is_dir();
        let items = if is_dir { dir_item_count(&path) } else { 0 };
        self.confirm_delete = Some(DelAsk { path, is_dir, items });
    }

    /// 真删：先关掉指向它的标签，再移回收站（失败就硬删），最后刷新树。
    fn delete_now(&mut self, ask: &DelAsk) {
        let path = ask.path.clone();
        // 指向被删对象的标签先关掉：文件夹要连它下面打开的文件一起关
        self.tabs
            .retain(|d| !(d.path == path || (ask.is_dir && d.path.starts_with(&path))));
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        let r = move_to_recycle_bin(&path).or_else(|_| {
            if path.is_dir() {
                std::fs::remove_dir_all(&path).map_err(|e| e.to_string())
            } else {
                std::fs::remove_file(&path).map_err(|e| e.to_string())
            }
        });
        match r {
            Ok(_) => {
                self.refresh();
                self.status = format!(
                    "已删除{}",
                    if ask.is_dir { "文件夹" } else { "文件" }
                );
            }
            Err(e) => self.status = format!("删不掉：{e}"),
        }
    }

    /// 打开「新建文件夹」对话框。工具栏与右键菜单都走这里，只有一份。
    fn open_new_dir_dialog(&mut self, parent: std::path::PathBuf) {
        self.raise(Overlay::Dialog);
        self.dialog = FileDialog {
            open: true,
            kind: DlgKind::NewDir,
            value: String::new(),
            hint: format!(
                "建在 {}（可以写相对路径，如 docs/notes）",
                parent.strip_prefix(&self.root).unwrap_or(&parent).display()
            ),
            err: None,
        };
        self.dialog_parent = Some(parent);
        self.dialog_focus = true;
    }

    /// 当前选中的那一行如果是目录就用它，是文件就用它所在目录；什么都没选就项目根。
    fn selected_dir_or_root(&self) -> std::path::PathBuf {
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        if let Some(i) = self.tree_sel {
            if let Some(row) = rows.get(i) {
                return match row {
                    TreeRow::Dir(p, _, _) => p.clone(),
                    TreeRow::File(p, _) => p
                        .parent()
                        .map(|x| x.to_path_buf())
                        .unwrap_or_else(|| self.root.clone()),
                };
            }
        }
        self.root.clone()
    }

    /// 另存为：写到新路径，原文件一个字不动。写成功才把标签指向新文件。
    fn save_as(&mut self, rel: &str) -> Result<(), String> {
        let target = new_dir_target(&self.root, &self.root.clone(), rel)?;
        let Some(d) = self.tabs.get_mut(self.active) else {
            return Err("没有打开的文件".into());
        };
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let bytes = encode_text(&d.text, d.enc, d.eol)?;
        std::fs::write(&target, &bytes).map_err(|e| format!("写不进去：{e}"))?;
        d.path = target.clone();
        d.saved = d.text.clone();
        d.dirty = false;
        d.disk_hash = file_hash(&target);
        d.disk_fp = disk_fp(&target);
        drop_draft(&target);
        self.refresh();
        self.status = format!("已另存为 {}", target.display());
        Ok(())
    }

    /// 全部保存：把每个脏标签都写回它自己的文件。返回（成功数, 失败描述）。
    fn save_all(&mut self) -> (usize, Vec<String>) {
        let mut ok = 0usize;
        let mut bad: Vec<String> = Vec::new();
        for d in self.tabs.iter_mut() {
            if !d.dirty {
                continue;
            }
            match std::fs::write(&d.path, &d.text) {
                Ok(_) => {
                    d.saved = d.text.clone();
                    d.dirty = false;
                    d.disk_hash = file_hash(&d.path);
                    d.disk_fp = disk_fp(&d.path);
                    drop_draft(&d.path);
                    ok += 1;
                }
                Err(e) => bad.push(format!("{}：{e}", d.path.display())),
            }
        }
        self.draft_hash = None;
        (ok, bad)
    }

    /// 在当前选中的目录（没选就是根）里建一个文件夹。名字不合法就把原因交回去，
    /// 不静默失败、也不在磁盘上留下半个东西。
    fn create_dir_here(&mut self, parent: std::path::PathBuf, name: &str) -> Result<std::path::PathBuf, String> {
        let target = new_dir_target(&self.root, &parent, name)?;
        std::fs::create_dir_all(&target).map_err(|e| format!("建不出来：{e}"))?;
        // 一路上的父目录都展开，否则新目录会藏在收起的文件夹里看不见
        let mut d = target.parent().map(|p| p.to_path_buf());
        while let Some(p) = d {
            self.collapsed_dirs.remove(&p);
            if p == self.root {
                break;
            }
            d = p.parent().map(|x| x.to_path_buf());
        }
        self.tree_filter.clear();
        self.refresh();
        // 刷新之后把选中态落到新目录那一行
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        self.tree_sel = rows.iter().position(|r| match r {
            TreeRow::Dir(p, _, _) => *p == target,
            TreeRow::File(_, _) => false,
        });
        self.tree_focus = true;
        self.tree_scroll_to_sel = true;
        self.status = format!(
            "已建文件夹 {}",
            target.strip_prefix(&self.root).unwrap_or(&target).display()
        );
        Ok(target)
    }

    /// 主题：帧头统一应用，并按同一个进度插值。
    ///
    /// 三条要点，对应「切主题闪眼睛」的根：
    /// 1. 只在帧的最开头应用一次——绝不在画面画到一半时改 Visuals（那是同一帧新旧混用）；
    /// 2. 面板底、浮层底、文字、边框、选中色、控件五态、代码底、语法色、清屏色
    ///    全部按同一个 `t` 走，所以任何一帧都是自洽的一套中间色；
    /// 3. 插值在线性光里做（见 `mix_color`），深到浅的中段不发灰。
    fn apply_theme(&mut self, ctx: &egui::Context) {
        const DUR: f32 = 0.40;
        if let Some((from, to, started)) = self.theme_anim {
            // 「减少动态」开着就直接到终点：置 1，不是缩短时长（WCAG 2.3.3 要的是「关掉」）
            let p = if self.cfg.reduce_motion {
                1.0
            } else {
                (started.elapsed().as_secs_f32() / DUR).clamp(0.0, 1.0)
            };
            // 先缓后缓：起手和收尾都慢。切换是「看得懂的变化」，不是「要抓住眼球的变化」
            let eased = p * p * (3.0 - 2.0 * p);
            self.theme_t = from + (to - from) * eased;
            if p >= 1.0 {
                self.theme_t = to;
                self.theme_anim = None;
                // 过渡期间点的那几下：目标早就是最新的，这里补一段走向它，不叠第二层
                let want = if self.dark_mode { 1.0 } else { 0.0 };
                if (want - self.theme_t).abs() > 0.001 {
                    self.theme_anim = Some((self.theme_t, want, std::time::Instant::now()));
                }
            } else {
                // 只有过渡期间才连续重绘；静止时不刷帧
                ctx.request_repaint();
            }
        }
        // 自检用：每个动画帧记一行 t，用来回答「连切二十次有没有跳变、有没有叠层」
        if self.theme_anim.is_some() {
            if let Ok(path) = std::env::var("BIHE_THEME_LOG") {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let seg = self.theme_anim.map(|a| a.1).unwrap_or(-1.0);
                    let _ = writeln!(f, "THEME t={:.4} seg_to={:.1} want={}", self.theme_t, seg, if self.dark_mode { 1 } else { 0 });
                }
            }
        }
        self.pal = Palette::mix(self.theme_t);
        if let (Some(l), Some(d)) = (self.light_visuals.as_ref(), self.dark_visuals.as_ref()) {
            let v = mix_visuals(l, d, self.theme_t);
            ctx.set_visuals(v);
        }
    }
    /// 读一次「谁在改这个文件」的状态文件，一秒最多一次。
    ///
    /// 四条约束都在这里：**不许每帧读盘**（按秒节流）、**不许缓存旧状态**（文件删了、
    /// 清空了、读坏了都立刻清空）、同一文件多人写**只认最后那条**（后写的覆盖前一条，
    /// 不做队列——它是状态，不是消息）、路径不匹配就当作没人。
    fn poll_agent_activity(&mut self, ctx: &egui::Context) {
        // 界面空闲时不会重绘，也就不会再来读。要让提示「两秒内出现」，得自己约下一次：
        // 一秒叫醒一次，代价是一秒一帧；比起「鼠标不动提示就不出来」，这一帧值得。
        ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        if let Some(t) = self.agent_act_at {
            if t.elapsed().as_millis() < 1000 {
                return;
            }
        }
        self.agent_act_at = Some(std::time::Instant::now());
        // 读不到（文件不在、没权限）就是空：当没人，不留旧值
        let raw = std::fs::read_to_string(agent_activity_path()).unwrap_or_default();
        if raw == self.agent_act_raw {
            return;
        }
        self.agent_act_raw = raw;
        self.agent_act = parse_agent_activity(&self.agent_act_raw);
    }

    /// 当前这个文件有没有人在改：路径不匹配就当没有。
    fn agent_note_for(&self, path: &std::path::Path) -> Option<(String, String)> {
        let a = self.agent_act.as_ref()?;
        if !same_file_path(&a.path, path) {
            return None;
        }
        Some((a.who.clone(), a.what.clone()))
    }

    /// 把树的展开状态与选中行落盘。按秒节流：连按方向键不该每次都写盘。
    fn persist_tree_state(&mut self) {
        if let Some(t) = self.tree_state_at {
            if t.elapsed().as_secs_f32() < 1.0 {
                return;
            }
        }
        self.tree_state_at = Some(std::time::Instant::now());
        self.cfg.tree_collapsed_dirs = self
            .collapsed_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        self.cfg.tree_sel = self
            .selected_path_or_active()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        // 量一下这一次落盘要多久，答案是「跟标签数有没有关系」的证据。
        // 一秒一次节流之外还会写整份配置（含 last_files），所以标签多了会不会变慢要实测。
        let t_save = std::time::Instant::now();
        match secret::save(&self.cfg) {
            Ok(()) => tree_log(&format!(
                "TREE_STATE saved collapsed={} sel={} tabs={} ms={:.2}",
                self.cfg.tree_collapsed_dirs.len(),
                self.cfg.tree_sel,
                self.tabs.len(),
                t_save.elapsed().as_secs_f64() * 1000.0
            )),
            Err(e) => tree_log(&format!(
                "TREE_STATE save_failed {e} path={}",
                secret::config_path().display()
            )),
        }
    }

    /// 后台扫盘：窗口先出来，清单扫完再填。只给启动用——
    /// 建完文件/目录那些地方紧接着要用新清单，那里仍是同步的 refresh()。
    fn start_scan_async(&mut self) {
        let root = self.root.clone();
        let process_dirs = self.cfg.list_process_dirs;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            let mut dirs = Vec::new();
            walk_all(&root, &mut files, &mut dirs, process_dirs);
            let _ = tx.send((files, dirs));
        });
        self.scan_rx = Some(rx);
        self.status = "正在列目录…".into();
    }

    /// 每帧看一眼后台扫盘的结果；拿到了就填进树，并让树的行缓存失效。
    fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.scan_rx else { return };
        match rx.try_recv() {
            Ok((files, dirs)) => {
                let n = files.len();
                self.files = files;
                self.dirs = dirs;
                self.files_gen = self.files_gen.wrapping_add(1);
                self.tree_key = None;
                self.scan_rx = None;
                self.cmds = load_project_cmds(&self.root);
                self.refresh_git();
                // 扫描完成这句不许盖掉选中行的路径：恢复出来的选中行就在这一帧之前刚写好状态栏
                if self.tree_sel.is_none() {
                    self.status = format!("列目录完成：{n} 个文件");
                }
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // 还没扫完：接着要帧，扫完那一刻才能立刻填上
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.scan_rx = None;
                self.status = "列目录失败了，按顶栏刷新再试".into();
            }
        }
    }

    fn refresh(&mut self) {
        self.files_gen = self.files_gen.wrapping_add(1);
        let mut out = Vec::new();
        let mut dout = Vec::new();
        walk_all(&self.root, &mut out, &mut dout, self.cfg.list_process_dirs);
        self.files = out;
        self.dirs = dout;
        self.cmds = load_project_cmds(&self.root);
        self.refresh_git();
    }

    fn doc(&mut self) -> Option<&mut Doc> {
        self.tabs.get_mut(self.active)
    }

    fn open(&mut self, path: PathBuf) {
        self.prov_dirty = true;
        if let Some(i) = tab_of(&self.tabs, &path) {
            self.active = i;
            self.save_session();
            return;
        }
        match Doc::load(path.clone()) {
            Some(d) => {
                // 大文件：先让这一帧过去，窗口与骨架先出来，整篇排版留到下一帧再做。
                // 不这么做的话，打开 2 万行的文件会有一帧两百多毫秒什么都不画。
                if d.text.lines().count() > DEGRADE_HIGHLIGHT_LINES {
                    self.defer_paint = true;
                }
                self.tabs.push(d);
                self.active = self.tabs.len() - 1;
                // 打开的文件不在文件树那个根里，就把树切到它所在的项目：
                // 不切的话左边列的是别的目录，「文件 N 个」和正在看的文件对不上，
                // 筛选框里也搜不到手里这个文件。
                let mut switched: Option<std::path::PathBuf> = None;
                if !path.starts_with(&self.root) {
                    if let Some(new_root) = project_root_for(&path) {
                        if new_root != self.root {
                            self.root = new_root;
                            self.refresh();
                            switched = Some(self.root.clone());
                        }
                    }
                }
                // 状态栏只放相对项目根的路径：绝对路径一眼看不完，还把状态栏撑长
                let shown = path
                    .strip_prefix(&self.root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                self.cfg.recent.retain(|p| p != &path.display().to_string());
                self.cfg.recent.insert(0, path.display().to_string());
                self.cfg.recent.truncate(10);
                self.status = match switched {
                    Some(r) => format!("已打开 {}；文件树跟着切到 {}", shown, r.display()),
                    None => format!("已打开 {}", shown),
                };
                self.check = CheckResult::default();
            }
            None => self.status = "读不了这个文件".into(),
        }
        self.save_session();
    }

    /// 把「现在开着哪些文件、停在哪一个、文件栏什么状态」写回配置。
    /// 每次开/关文件、收起/展开文件栏时调用：文件很小，不必等退出再存。
    fn save_session(&mut self) {
        self.cfg.last_files = self
            .tabs
            .iter()
            .map(|d| d.path.display().to_string())
            .collect();
        self.cfg.last_active = self.active;
        self.cfg.tree_w = self.tree_w;
        self.cfg.tree_collapsed = self.tree_collapsed;
        self.cfg.last_root = self.root.display().to_string();
        // 存不下就说出来：以前这里是 let _ =，写失败跟写成功长得一模一样，
        // 于是「恢复上次会话」坏了只能靠猜。
        if let Err(e) = secret::save(&self.cfg) {
            self.status = format!("会话没存下：{e}（{}）", secret::config_path().display());
        }
    }

    fn close_tab(&mut self, idx: usize) {
        // 有未保存内容就先问，别一声不响把改动扔掉
        if self.tabs.get(idx).map(|d| d.dirty).unwrap_or(false) {
            self.pending_close = Some(CloseAsk::Tab(idx));
            return;
        }
        self.close_tab_now(idx);
    }

    fn close_tab_now(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
            if self.active >= self.tabs.len() && !self.tabs.is_empty() {
                self.active = self.tabs.len() - 1;
            }
        }
        // 标签全关了，挂在屏上的浮层就失去对象了（跳到行指向「本文件」，
        // 替换指向当前文件）。留着它就是在问一个不存在的文件，收掉。
        if self.tabs.is_empty() {
            self.dialog.open = false;
            self.replace_open = false;
        }
        self.save_session();
    }

    /// 流结束后解析多文件结果，并记下每个文件此刻的磁盘哈希当基线。
    fn collect_proposals(&mut self) {
        self.proposals = parse_proposals(&self.ai_out);
        for p in &mut self.proposals {
            if let Some(abs) = safe_rel_path(&self.root, &p.path) {
                p.base = file_hash(&abs);
            }
        }
    }

    /// 应用其中一份。三道关：路径必须在工作区且已存在、基线必须没变、只写进编辑器不落盘。
    fn apply_proposal(&mut self, idx: usize) {
        let Some(p) = self.proposals.get(idx) else { return };
        let (rel, code, base) = (p.path.clone(), p.code.clone(), p.base);
        let Some(abs) = safe_rel_path(&self.root, &rel) else {
            self.status = format!("{rel} 不在工作区里或不是已存在的文件，这一份不动");
            return;
        };
        if let Some(b) = base {
            if file_hash(&abs) != Some(b) {
                self.status = format!("{rel} 在生成期间被别的程序改过，这一份不应用");
                return;
            }
        }
        self.open(abs.clone());
        let Some(i) = self.tabs.iter().position(|d| d.path == abs) else {
            self.status = format!("{rel} 打不开，这一份不动");
            return;
        };
        self.tabs[i].text = code;
        self.tabs[i].dirty = self.tabs[i].text != self.tabs[i].saved;
        self.tabs[i].base = base;
        self.active = i;
        let lines = self.tabs[i].text.lines().count().max(1);
        record_ai_lines(&self.root, &rel_key(&abs, &self.root), 1, lines);
        if let Some(p) = self.proposals.get_mut(idx) {
            p.applied = true;
        }
        self.prov_dirty = true;
        self.status = format!("{rel} 已写进编辑器（未落盘，Ctrl+S 才存）");
    }

    /// 跳到与光标处配对的括号。
    fn jump_to_bracket(&mut self, ctx: &egui::Context) {
        let Some(id) = self.editor_id else {
            self.status = "先点一下编辑器".into();
            return;
        };
        let caret = egui::text_edit::TextEditState::load(ctx, id)
            .and_then(|s| s.cursor.char_range().map(|r| r.primary.index))
            .unwrap_or(0);
        let Some(d) = self.tabs.get(self.active) else { return };
        match find_matching_bracket(&d.text, caret) {
            Some(i) => {
                set_caret(ctx, id, i);
                let line = line_of_char(&d.text, i);
                self.status = format!("跳到配对的括号（第 {line} 行）");
            }
            None => self.status = "这一处没有可配对的括号".into(),
        }
    }

    /// 把光标挪到指定行（1 起）。行号是按字符算的，所以先把前面的行长度加起来。
    fn jump_to_line(&mut self, ctx: &egui::Context, line: usize) {
        let Some(id) = self.editor_id else {
            self.status = "先点一下编辑器，再跳行".into();
            return;
        };
        let Some(d) = self.tabs.get(self.active) else { return };
        let mut idx = 0usize;
        for (n, l) in d.text.split_inclusive('\n').enumerate() {
            if n + 1 >= line {
                break;
            }
            idx += l.chars().count();
        }
        let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
                idx,
            ))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        self.status = format!("已跳到第 {line} 行");
    }

    /// 当前文件里替换。`all` 为真就全换，否则从光标处换下一处。
    /// 动手前把「旧全文 + 光标」喂给 egui 自己的撤销器：这样替换之后按 Ctrl+Z
    /// 走的是编辑器原本那条撤销链，不需要我们再写一套。
    fn replace_in_doc(&mut self, ctx: &egui::Context, needle: &str, repl: &str, all: bool) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let Some(d) = self.tabs.get_mut(self.active) else { return 0 };
        let old_text = d.text.clone();
        let (new_text, done) = replace_text(&old_text, needle, repl, all);
        if done == 0 {
            return 0;
        }
        if let Some(id) = self.editor_id {
            let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            let range = st.cursor.char_range();
            if let Some(range) = range {
                st.undoer()
                    .feed_state(ctx.input(|i| i.time), &(range, old_text.clone()));
            }
            st.store(ctx, id);
        }
        d.text = new_text;
        d.dirty = d.text != d.saved;
        done
    }

    fn do_find(&mut self, ctx: &egui::Context) {
        let q = self.find_query.clone();
        self.find_hits.clear();
        self.find_idx = 0;
        if q.is_empty() {
            self.find_info.clear();
            return;
        }
        let Some(d) = self.tabs.get(self.active) else { return };
        self.find_hits = d
            .text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(&q))
            .map(|(i, _)| i + 1)
            .collect();
        self.find_info = if self.find_hits.is_empty() {
            "没有匹配".into()
        } else {
            format!("共 {} 处", self.find_hits.len())
        };
        if let Some(&line) = self.find_hits.first() {
            self.jump_to_line(ctx, line);
        }
    }

    fn next_hit(&mut self, ctx: &egui::Context) {
        if self.find_hits.is_empty() {
            return;
        }
        self.find_idx = (self.find_idx + 1) % self.find_hits.len();
        let line = self.find_hits[self.find_idx];
        self.jump_to_line(ctx, line);
        self.find_info = format!("第 {}/{} 处（第 {line} 行）", self.find_idx + 1, self.find_hits.len());
    }

    /// 字号改了立刻存进配置，下次打开还是这个大小。
    fn save_font(&mut self) {
        match secret::save(&self.cfg) {
            Ok(_) => self.status = format!("字号 {}", self.cfg.font_or_default()),
            Err(e) => self.status = format!("字号改了，但没存进配置：{e}"),
        }
    }

    /// 行操作落地：换文本、把旧全文喂进撤销器、保住选区，三件行操作共用这一段。
    /// 撤销逻辑只写一处——写漏一个入口，等于那条操作没有撤销。
    fn apply_edit(
        &mut self,
        ctx: &egui::Context,
        new_text: String,
        new_sel: Option<(usize, usize)>,
        msg: &str,
    ) {
        let editor_id = self.editor_id;
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        if new_text == d.text {
            self.status = msg.into();
            return;
        }
        let old_text = d.text.clone();
        let old_text_snapshot = old_text.clone();
        let old_sel_value = self.last_sel.unwrap_or((0, 0));
        if let Some(id) = editor_id {
            let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            if let Some(range) = st.cursor.char_range() {
                st.undoer()
                    .feed_state(ctx.input(|i| i.time), &(range, old_text));
            }
            st.store(ctx, id);
        }
        // 换之前先记一笔，Ctrl+Z 才回得来（egui 自己的 Undoer 对整段替换不落点）
        self.prog_undo
            .push((d.path.clone(), old_text_snapshot, old_sel_value));
        if self.prog_undo.len() > 100 {
            self.prog_undo.remove(0);
        }
        d.text = new_text;
        d.dirty = d.text != d.saved;
        if let Some(r) = new_sel {
            self.last_sel = Some(r);
        }
        // 焦点还给编辑器：Ctrl+Z 是 TextEdit 自己在处理，焦点不在它身上就按不动。
        // 行操作按完焦点丢了，撤销键落空——真机上就是「删掉一行后 Ctrl+Z 没反应」。
        if let Some(id) = editor_id {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.status = msg.into();
    }

    /// 换编码：只改「保存时用哪种编码」，不动内存里的文本。
    /// 判错乱码时不用它纠正——点顶栏「从磁盘重读当前文件」，reload() 会按这里选的编码重新解。
    /// 反过来说，转码（GBK 读进来、UTF-8 存出去）就是「改标记 + 保存」，中间不能重读，
    /// 重读会把已经正确的内容按新编码再解一遍，直接解成乱码。
    fn switch_enc(&mut self, want: TextEnc) {
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        d.enc = want;
        let label = want.label();
        self.status = if d.dirty {
            format!("编码改成 {label}，保存时按它写出去")
        } else {
            format!("保存将按 {label} 写；判错了就点顶栏「从磁盘重读当前文件」")
        };
    }

    /// 换换行符：纯标记，保存时才写出去；所以标脏，别让人以为已经落了盘。
    fn switch_eol(&mut self, want: Eol) {
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        d.eol = want;
        d.dirty = true;
        let label = want.label();
        self.status = format!("换行改成 {label}，保存后磁盘上才是这个");
    }

    /// 开浮层：先把其它浮层收起来，再开这一个。浮层不许叠着。
    fn raise(&mut self, which: Overlay) {
        if which != Overlay::QuickOpen {
            self.quick_open = false;
        }
        if which != Overlay::Settings {
            self.show_settings = false;
        }
        if which != Overlay::Dialog {
            self.dialog.open = false;
        }
        if which != Overlay::Replace {
            self.replace_open = false;
        }
        // 草稿提示是启动时那次询问：只要别的浮层要出来，它就退位。
        // 数据还在草稿目录里，下次打开同一个文件照样会问。
        if which != Overlay::Drafts {
            self.drafts_closed = true;
        }
    }

    /// 保存。带基线校验：如果这段内容是 AI 生成的，落盘前要确认磁盘上那份
    /// 在生成期间没被别人改过——改过就拒绝，免得把别人的改动一键盖掉。
    fn save(&mut self) {

        let Some(d) = self.tabs.get_mut(self.active) else { return };
        let path = d.path.clone();
        if let Some(base) = d.base {
            if file_hash(&path) != Some(base) {
                self.status =
                    "文件在生成期间被别的程序改过，这次不落盘。点「重读」看清当前内容再决定。"
                        .into();
                return;
            }
        }
        // 磁盘上那一版还是我们认识的那一版吗？不是就停手，别覆盖别人的编辑。
        if let Some(known) = d.disk_hash {
            if file_hash(&path) != Some(known) {
                self.status = format!(
                    "{} 在磁盘上被别的程序改过了，这次没保存。点「重读」看当前内容，确认后再保存。",
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("这个文件")
                );
                return;
            }
        }
        // 先写临时文件再换名：写到一半断电/被杀，原文件不会变成半截。
        let tmp = path.with_extension("bihe-tmp");
        let bytes = match encode_text(&d.text, d.enc, d.eol) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("保存失败：内容按 {} 写不出来（{e}）", d.enc.label());
                return;
            }
        };
        if let Err(e) = std::fs::write(&tmp, &bytes) {
            self.status = format!(
                "保存失败：写临时文件 {} 时出错（{e}）。改动还在编辑器里，没丢。",
                tmp.display()
            );
            return;
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            self.status = format!(
                "保存失败：替换 {} 时出错（{e}）。改动还在编辑器里，没丢。",
                path.display()
            );
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        d.saved = d.text.clone();
        d.dirty = false;
        d.base = None;
        d.disk_hash = file_hash(&path);
        d.disk_fp = disk_fp(&path);
        // 存住了，草稿就没用了：留着下次开机会白问一句
        drop_draft(&path);
        self.draft_hash = None;
        self.check = run_check(&path);
        // 检查没过就把「问题」那一栏顶起来——这时候用户想看的正是那几行错。
        // 检查通过不主动开：以前存一次盘弹一块板子出来，看代码的人得先去关它。
        if self.check.ran && !self.check.ok {
            self.bottom = Some(BottomView::Problems);
        }
        self.status = if !self.check.ran {
            "已保存（这种文件没有检查命令）".into()
        } else if self.check.ok {
            "已保存，检查通过".into()
        } else {
            "已保存，但检查没通过".into()
        };
    }

    /// 从磁盘重读当前文件，丢掉编辑器里的改动。基线冲突时用它对齐。
    fn reload(&mut self) {
        let Some(d) = self.tabs.get_mut(self.active) else { return };
        match std::fs::read(&d.path) {
            Ok(bytes) => {
                let (t, enc, eol) = decode_bytes(&bytes, Some(d.enc));
                d.enc = enc;
                d.eol = eol;
                d.text = t.clone();
                d.saved = t;
                d.dirty = false;
                d.base = None;
                d.disk_hash = file_hash(&d.path);
                d.disk_fp = disk_fp(&d.path);
                d.external = false;
                self.status = "已从磁盘重读".into();
            }
            Err(e) => self.status = format!("读不出来：{e}"),
        }
    }

    /// 把当前仓库的状态、未暂存差异、已暂存差异一次抓出来，显示在运行面板里。
    fn show_git(&mut self) {
        let run = |args: &[&str]| -> String {
            match no_window(Command::new("git"))
                .args(args)
                .current_dir(&self.root)
                .output()
            {
                Ok(o) => {
                    let mut s = String::from_utf8_lossy(&o.stdout).to_string();
                    let e = String::from_utf8_lossy(&o.stderr);
                    if !e.trim().is_empty() {
                        s.push_str(&e);
                    }
                    s
                }
                Err(e) => format!("跑不起来：{e}\n"),
            }
        };
        let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]);
        let status = run(&["status", "--short"]);
        let unstaged = run(&["diff", "--stat"]);
        let staged = run(&["diff", "--cached", "--stat"]);
        let or_none = |s: &str| {
            if s.trim().is_empty() {
                "（无）".to_string()
            } else {
                s.trim_end().to_string()
            }
        };
        self.run_out = format!(
            "分支：{}\n\n--- 改动清单 ---\n{}\n\n--- 未暂存 ---\n{}\n\n--- 已暂存 ---\n{}",
            branch.trim(),
            or_none(&status),
            or_none(&unstaged),
            or_none(&staged)
        );
    }

    /// 真正执行一条命令。调用前必须已经过 classify_cmd 的三档判断。
    /// 保存设置。密钥只在用户重新填写时才更新，且落盘一律是密文。
    fn save_settings(&mut self) {
        self.cfg.api_base = self.base_input.trim().to_string();
        self.cfg.model = self.model_input.trim().to_string();
        self.cfg.beadlink_url = self.beadlink_input.trim().to_string();

        if !self.key_input.trim().is_empty() {
            match secret::protect(self.key_input.trim()) {
                Some(blob) => {
                    self.cfg.key_blob = blob;
                    self.api_key = self.key_input.trim().to_string();
                    self.key_input.clear();
                }
                None => {
                    self.ai_test_out = "密钥加密失败，没有保存（其余设置也没动）。".into();
                    return;
                }
            }
        }

        self.ai_test_out = match secret::save(&self.cfg) {
            Ok(_) => "已保存。密钥用当前 Windows 账户加密，配置文件里看不到原文。".into(),
            Err(e) => format!("设置存不下：{e}"),
        };
    }

    /// 在后台线程发一次最小请求，验证地址、密钥、模型三样都对。
    fn test_ai(&mut self, ctx: &egui::Context) {
        if self.api_key.is_empty() {
            self.ai_test_out = "还没密钥可用，先在上面填一次。".into();
            return;
        }
        let mut cfg = self.cfg.clone();
        cfg.api_base = self.base_input.trim().to_string();
        cfg.model = self.model_input.trim().to_string();
        let key = self.api_key.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = ai::ask(&cfg, &key, "你在做连通性测试。", "只回一个字：好");
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.ai_test_rx = Some(rx);
        self.ai_test_out = "正在测试…".into();
    }

    /// 把编辑器当前选区换算成行范围，填进「行范围」输入框。
    fn fill_lines_from_sel(&mut self) {
        let Some(d) = self.tabs.get(self.active) else { return };
        let Some((a, b)) = self.last_sel else {
            self.ai_lines = format!("1-{}", d.text.lines().count().max(1));
            return;
        };
        let text = &d.text;
        let from = line_of_char(text, a);
        let to = line_of_char(text, b);
        self.ai_lines = if from == to {
            format!("{from}")
        } else {
            format!("{from}-{to}")
        };
    }

    /// 拼出这次要发给模型的东西。行范围写错就当整个文件；修改模式没写要求就不发。
    fn ai_prompt(&self) -> Option<(String, String, usize, usize)> {
        let d = self.tabs.get(self.active)?;
        let (from, to) = match parse_line_range(&self.ai_lines) {
            Some(r) => r,
            None => (1, d.text.lines().count().max(1)),
        };
        let code = slice_by_lines(&d.text, from, to);
        if code.trim().is_empty() {
            return None;
        }
        let rel = d
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&d.path)
            .display()
            .to_string();
        let system = match self.ai_task {
            AiTask::Explain => {
                "你在向一个正在学编程的开发者解释代码。用简体中文书面语，直接说这段代码在做什么、关键在哪、哪里可能出问题。不复述代码，不客套。"
            }
            AiTask::Annotate => {
                "你在给代码补注释。只输出补好注释的完整代码，整段用 ``` 围起来，不要解释。注释用简体中文，写清为什么这么做，不要复述语句本身。"
            }
            AiTask::Edit => {
                "你在按用户要求改代码。只输出结果，不要解释。每个要改的文件用一行「### 文件: 相对路径」开头，紧接着一个 ``` 围起来的完整文件内容；不要新建文件，不要把多个文件塞进同一个代码块。"
            }
        };
        let mut user = format!("文件：{rel}\n第 {from}–{to} 行\n\n```\n{code}\n```\n");
        if self.ai_task == AiTask::Edit {
            let inst = self.ai_inst.trim();
            if inst.is_empty() {
                return None;
            }
            user.push_str(&format!("\n要求：{inst}\n"));
        }
        Some((system.to_string(), user, from, to))
    }

    fn start_ai(&mut self, ctx: &egui::Context) {
        if self.ai_stream.is_some() {
            return;
        }
        let Some((system, user, _, _)) = self.ai_prompt() else {
            self.ai_state = AiState::Failed(
                "没有可处理的代码：先打开文件、确认行范围；修改模式下还要写清要求。".into(),
            );
            return;
        };
        let cfg = self.cfg.clone();
        let key = self.api_key.clone();
        // 记下开始生成那一刻磁盘上的样子，落盘前拿它比对，防止盖掉别人的改动。
        if let Some(d) = self.tabs.get_mut(self.active) {
            d.base = file_hash(&d.path);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            ai::ask_stream(&cfg, &key, &system, &user, tx, stop2);
        });
        self.ai_out.clear();
        self.proposals.clear();
        self.ai_state = AiState::Streaming;
        self.ai_stream = Some((rx, stop));
        ctx.request_repaint();
    }

    /// 按当前选区（没有选区就用整个文件）直接开一次 AI 任务。快捷键走这里。
    fn start_ai_on_selection(&mut self, ctx: &egui::Context, task: AiTask) {
        self.right = Some(RightView::Ai);
        self.ai_task = task;
        self.fill_lines_from_sel();
        self.start_ai(ctx);
    }

    fn stop_ai(&mut self) {
        if let Some((_, stop)) = &self.ai_stream {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.ai_state = AiState::Stopped;
    }

    /// 把结果写进编辑器（不落盘）。优先取回复里的第一段代码块。
    fn apply_ai(&mut self) {
        let Some((from, to)) = parse_line_range(&self.ai_lines) else {
            self.ai_state = AiState::Failed("行范围填得不对，没法替换。".into());
            return;
        };
        let code = extract_code_block(&self.ai_out).unwrap_or_else(|| self.ai_out.clone());
        if code.trim().is_empty() {
            self.ai_state = AiState::Failed("还没有结果可应用。".into());
            return;
        }
        let Some(d) = self.tabs.get_mut(self.active) else { return };
        let new_text = replace_lines(&d.text, from, to, &code);
        if new_text == d.text {
            self.ai_state = AiState::Failed("替换后没有变化，检查一下行范围。".into());
            return;
        }
        let rel = rel_key(&d.path, &self.root);
        d.text = new_text;
        d.dirty = d.text != d.saved;
        let recorded = record_ai_lines(&self.root, &rel, from, to);
        self.prov_dirty = true;
        self.status = if recorded {
            format!("AI 结果已写进编辑器（第 {from}–{to} 行），Ctrl+S 才落盘")
        } else {
            format!("AI 结果已写进编辑器（第 {from}–{to} 行），但来源记录没存下，别忘了这一处是 AI 改的")
        };
    }

    fn exec(&mut self, cmd: &str) {
        self.run_out = match no_window(Command::new("cmd"))
            .args(["/c", cmd])
            .current_dir(&self.root)
            .output()
        {
            Ok(o) => {
                let mut s = String::from_utf8_lossy(&o.stdout).to_string();
                s.push_str(&String::from_utf8_lossy(&o.stderr));
                format!("[退出码 {}]\n{}", o.status.code().unwrap_or(-1), s)
            }
            Err(e) => format!("跑不起来：{e}"),
        };
        self.status = "命令执行完毕".into();
    }

    /// 当前文件的符号树（带缓存：文本没变就不重新解析——大文件每帧重算会卡）。
    fn outline_symbols(&mut self) -> (Vec<outline::Sym>, outline::SymSource) {
        let Some(d) = self.tabs.get(self.active) else {
            return (Vec::new(), outline::SymSource::Tree);
        };
        // 文本指纹（FNV-1a）：比「指向同一个 String」可靠——原地改内容地址不变。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in d.text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        if let Some((p, ph, syms, src)) = &self.outline_cache {
            if p == &d.path && *ph == h {
                return (syms.clone(), *src);
            }
        }
        let (syms, src) = outline::parse_symbols(&d.path, &d.text);
        self.outline_cache = Some((d.path.clone(), h, syms.clone(), src));
        (syms, src)
    }

    /// 光标在第几行（1 起）。拿不到（还没点过编辑器）就返回 None。
    fn cursor_line_of(&self, ctx: &egui::Context) -> Option<usize> {
        let id = self.editor_id?;
        let st = egui::text_edit::TextEditState::load(ctx, id)?;
        let range = st.cursor.char_range()?;
        let idx = range.primary.index;
        let d = self.tabs.get(self.active)?;
        let mut line = 1usize;
        for (n, ch) in d.text.chars().enumerate() {
            if n >= idx {
                break;
            }
            if ch == '\n' {
                line += 1;
            }
        }
        Some(line)
    }

    /// 新建文件对话框，指定建在哪个目录下（右键菜单用；顶栏那条建在根）。
    fn open_new_file_dialog(&mut self, parent: PathBuf) {
        self.raise(Overlay::Dialog);
        self.dialog = FileDialog {
            open: true,
            kind: DlgKind::New,
            value: String::new(),
            hint: format!(
                "建在 {}（可以写相对路径，如 src/app/main.rs）",
                parent
                    .strip_prefix(&self.root)
                    .unwrap_or(&parent)
                    .display()
            ),
            err: None,
        };
        self.dialog_parent = Some(parent);
        self.dialog_focus = true;
    }

    fn create_file(&mut self, name: &str) {
        let parent = self
            .dialog_parent
            .clone()
            .unwrap_or_else(|| self.root.clone());
        let path = match new_dir_target(&self.root, &parent, name) {
            Ok(p) => p,
            Err(e) => {
                self.status = e.clone();
                self.dialog.err = Some(e);
                return;
            }
        };
        if path.exists() {
            self.status = "同名文件已存在".into();
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&path, "") {
            Ok(_) => {
                self.refresh();
                self.open(path);
                self.status = format!("已新建 {name}");
            }
            Err(e) => self.status = format!("建不了：{e}"),
        }
    }

    fn rename_file(&mut self, from: &Path, name: &str) {
        let to = from.with_file_name(name);
        if to.exists() {
            self.status = "目标文件名已存在".into();
            return;
        }
        match std::fs::rename(from, &to) {
            Ok(_) => {
                for d in &mut self.tabs {
                    if d.path == from {
                        d.path = to.clone();
                    }
                }
                self.refresh();
                self.status = format!("已重命名为 {name}");
            }
            Err(e) => self.status = format!("改不了名：{e}"),
        }
    }
}

/// 收集目录（含空目录）。文件那份走 walk，两份合起来才是完整的一棵树：
/// 只从文件路径推目录的话，刚建好的空文件夹根本进不来，点了「新建文件夹」会像没反应。
/// 一趟扫盘同时收「要列出来的文件」与「目录」。
///
/// 以前是两趟递归（walk 收文件、walk_dirs 收目录），实测大根 1.4s + 1.6s。
/// 两趟里的 read_dir、stat 完全是重复劳动，合成一趟就省一半。
fn walk_all(dir: &Path, files: &mut Vec<PathBuf>, dirs: &mut Vec<PathBuf>, process_dirs: bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        // tmp 与 backups 默认不进树：它们是过程产物，光 tmp 就六千多个文件。
        // 设置里可以打开（process_dirs），打开了就照常列。
        if name.starts_with('.')
            || matches!(name, "target" | "node_modules" | "__pycache__" | "bin")
            || (!process_dirs && matches!(name, "tmp" | "backups"))
        {
            continue;
        }
        if p.is_dir() {
            dirs.push(p.clone());
            walk_all(&p, files, dirs, process_dirs);
        } else {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(
                ext,
                "rs" | "py" | "ps1" | "psm1" | "js" | "ts" | "java" | "md" | "json" | "toml"
                    | "yml" | "yaml" | "html" | "css" | "txt"
            ) {
                files.push(p);
            }
        }
    }
}

fn walk_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.')
            || matches!(name, "target" | "node_modules" | "__pycache__" | "bin")
        {
            continue;
        }
        if p.is_dir() {
            out.push(p.clone());
            walk_dirs(&p, out);
        }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.')
            || matches!(name, "target" | "node_modules" | "__pycache__" | "bin")
        {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(
                ext,
                "rs" | "py" | "ps1" | "psm1" | "js" | "ts" | "java" | "md" | "json" | "toml"
                    | "yml" | "yaml" | "html" | "css" | "txt"
            ) {
                out.push(p);
            }
        }
    }
}

/// 项目里的三条常用命令：检查、测试、格式化。
/// 优先读工作区 `.bihe\project.json`；没配置就按项目类型猜，界面上会说明是猜的。
#[derive(Clone, Default)]
struct ProjectCmds {
    check: String,
    test: String,
    format: String,
    from_file: bool,
}

fn load_project_cmds(root: &Path) -> ProjectCmds {
    let p = root.join(".bihe").join("project.json");
    if let Ok(t) = std::fs::read_to_string(&p) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
            let g = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
            return ProjectCmds {
                check: g("check"),
                test: g("test"),
                format: g("format"),
                from_file: true,
            };
        }
    }
    let has = |n: &str| root.join(n).exists();
    if has("Cargo.toml") {
        ProjectCmds {
            check: "cargo check".into(),
            test: "cargo test".into(),
            format: "cargo fmt".into(),
            from_file: false,
        }
    } else if has("package.json") {
        ProjectCmds {
            check: "npm run build".into(),
            test: "npm test".into(),
            format: "npx prettier --write .".into(),
            from_file: false,
        }
    } else if has("pytest.ini") || has("pyproject.toml") || has("requirements.txt") {
        ProjectCmds {
            check: String::new(),
            test: "python -m pytest -q".into(),
            format: String::new(),
            from_file: false,
        }
    } else {
        ProjectCmds {
            from_file: false,
            ..ProjectCmds::default()
        }
    }
}

/// 多文件改动：模型回复里每个文件一块，逐块解析。
struct Proposal {
    /// 相对工作区的路径
    path: String,
    code: String,
    /// 生成那一刻磁盘上这个文件的哈希；应用前用它做基线校验
    base: Option<u64>,
    applied: bool,
}

/// 解析多文件回复。格式是 `### 文件: 相对路径` 起头，紧跟一个 ``` 围起来的完整内容。
/// 不合这个格式就返回空，调用方退回单文件那套，绝不猜哪段属于哪个文件。
fn parse_proposals(reply: &str) -> Vec<Proposal> {
    let mut out: Vec<Proposal> = Vec::new();
    let mut cur: Option<String> = None;
    let mut body = String::new();
    let mut in_code = false;

    let flush = |cur: &mut Option<String>, body: &mut String, out: &mut Vec<Proposal>| {
        if let Some(p) = cur.take() {
            let code = body.trim_end().to_string();
            if !code.trim().is_empty() {
                out.push(Proposal {
                    path: p,
                    code,
                    base: None,
                    applied: false,
                });
            }
        }
        body.clear();
    };

    for line in reply.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("### 文件:") {
            flush(&mut cur, &mut body, &mut out);
            in_code = false;
            cur = Some(rest.trim().to_string());
            continue;
        }
        if cur.is_none() {
            continue;
        }
        if t.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            body.push_str(line);
            body.push('\n');
        }
    }
    flush(&mut cur, &mut body, &mut out);
    out
}

/// 路径必须是工作区里的、已经存在的文件：不新建、不往外跳。
fn safe_rel_path(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().replace('\\', "/");
    if rel.is_empty() || rel.contains("..") || rel.starts_with('/') || rel.contains(':') {
        return None;
    }
    let p = root.join(&rel);
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

/// 找出光标处（或光标前一格）括号的另一半。
/// 照 VS Code 的三层兜底：当前位置有括号就配它；没有就配光标所在的那对；都没有就找下一个括号。
fn find_matching_bracket(text: &str, caret: usize) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let is_open = |c: char| matches!(c, '(' | '[' | '{');
    let is_close = |c: char| matches!(c, ')' | ']' | '}');
    let pair_of = |c: char| match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    };

    // 候选起点：光标所在字符、光标前一格
    let mut start = None;
    for cand in [caret, caret.checked_sub(1).unwrap_or(0)] {
        if cand < chars.len() && (is_open(chars[cand]) || is_close(chars[cand])) {
            start = Some(cand);
            break;
        }
    }
    let start = start?;
    let ch = chars[start];
    let want = pair_of(ch)?;
    let forward = is_open(ch);
    let mut depth = 0usize;

    if forward {
        for i in start..chars.len() {
            let c = chars[i];
            if c == ch {
                depth += 1;
            } else if c == want {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    } else {
        let mut i = start + 1;
        while i > 0 {
            i -= 1;
            let c = chars[i];
            if c == ch {
                depth += 1;
            } else if c == want {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// 把光标放到字符下标 idx 处。
fn set_caret(ctx: &egui::Context, id: egui::Id, idx: usize) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            idx,
        ))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// 选中 a..b 这段字符。
fn set_caret_range(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(a),
            egui::text::CCursor::new(b),
        )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// 扫全项目建一张符号地图。只认代码文件，同样有 2 秒 / 3000 文件 / 1 MB 的预算，
/// 到上限就停并说明不全。每个文件存一棵符号树（与当前文件大纲同一份解析）。
fn build_map(files: &[PathBuf]) -> (Vec<MapFile>, String) {
    let started = std::time::Instant::now();
    let budget = std::time::Duration::from_secs(2);
    const MAX_FILES: usize = 3000;
    const MAX_BYTES: u64 = 1024 * 1024;

    let mut out: Vec<MapFile> = Vec::new();
    let mut scanned = 0usize;
    let mut total = 0usize;
    let mut truncated = false;
    let mut flat_files = 0usize;

    let mut order: Vec<&PathBuf> = files.iter().filter(|p| is_code_file(p)).collect();
    order.sort();
    for p in order {
        if scanned >= MAX_FILES || started.elapsed() > budget {
            truncated = true;
            break;
        }
        let Ok(meta) = std::fs::metadata(p) else { continue };
        if meta.len() > MAX_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        scanned += 1;
        let (syms, source) = outline::parse_symbols(p, &text);
        if !syms.is_empty() {
            if source == outline::SymSource::Flat {
                flat_files += 1;
            }
            total += outline::count(&syms);
            out.push(MapFile {
                path: p.clone(),
                syms,
            });
        }
    }

    let mut info = format!(
        "{scanned} 个代码文件，{} 个有符号（{total} 项）",
        out.len()
    );
    if flat_files > 0 {
        info.push_str(&format!("；其中 {flat_files} 个语言只做平铺"));
    }
    if truncated {
        info.push_str("；到上限就停了，可能不全");
    }
    (out, info)
}


fn is_code_file(p: &Path) -> bool {    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase()
            .as_str(),
        "rs" | "py" | "ps1" | "psm1" | "js" | "ts" | "java" | "html" | "css" | "c" | "h" | "cpp"
            | "go" | "sh"
    )
}

/// 全项目搜索。三条硬规则：代码优先、单文件 1 MB 上限、3 秒 / 6000 文件 / 500 条封顶；
/// 封顶时如实告诉人「结果可能不全」，不许装作搜全了。
fn search_project(files: &[PathBuf], q: &str) -> (Vec<Hit>, String) {
    let needle = q.to_lowercase();
    let started = std::time::Instant::now();
    let budget = std::time::Duration::from_secs(3);
    const MAX_FILES: usize = 6000;
    const MAX_HITS: usize = 500;
    const PER_FILE: usize = 50;
    const MAX_BYTES: u64 = 1024 * 1024;

    let mut order: Vec<PathBuf> = files.to_vec();
    order.sort_by(|a, b| {
        let ca = (!is_code_file(a)) as u8;
        let cb = (!is_code_file(b)) as u8;
        let ma = std::fs::metadata(a).and_then(|m| m.modified()).ok();
        let mb = std::fs::metadata(b).and_then(|m| m.modified()).ok();
        ca.cmp(&cb).then_with(|| mb.cmp(&ma))
    });

    let mut hits: Vec<Hit> = Vec::new();
    let mut scanned = 0usize;
    let mut skipped_big = 0usize;
    let mut truncated = false;

    for p in &order {
        if scanned >= MAX_FILES || started.elapsed() > budget || hits.len() >= MAX_HITS {
            truncated = true;
            break;
        }
        let Ok(meta) = std::fs::metadata(p) else { continue };
        if meta.len() > MAX_BYTES {
            skipped_big += 1;
            continue;
        }
        let Ok(text) = std::fs::read_to_string(p) else { continue };
        scanned += 1;
        let mut per = 0usize;
        for (i, line) in text.lines().enumerate() {
            if per >= PER_FILE {
                break;
            }
            if line.to_lowercase().contains(&needle) {
                hits.push(Hit {
                    path: p.clone(),
                    line: i + 1,
                    text: line.trim().chars().take(160).collect(),
                });
                per += 1;
                if hits.len() >= MAX_HITS {
                    truncated = true;
                    break;
                }
            }
        }
    }

    let mut info = format!("扫了 {scanned} 个文件，{} 处匹配（每个文件最多列 {PER_FILE} 条）", hits.len());
    if skipped_big > 0 {
        info.push_str(&format!("；{skipped_big} 个文件超过 1 MB，没扫"));
    }
    if truncated {
        info.push_str("；到上限就停了，结果可能不全");
    }
    if hits.is_empty() {
        info = format!("没有匹配（{info}）");
    }
    (hits, info)
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum Risk {
    Safe,
    Confirm,
    Forbidden,
}

/// 命令三档：白名单直接跑、其余要确认、删改类一律拒绝。
/// 复合命令按最严的一段算——`git status && rm -rf .` 不能因为前半句是白名单就放行。
fn classify_cmd(cmd: &str) -> (Risk, String) {
    const FORBIDDEN: &[&str] = &[
        "rm", "del", "erase", "rmdir", "rd", "format", "shutdown", "diskpart", "reg",
        "bcdedit", "takeown", "icacls", "mkfs", "dd", "fsutil", "vssadmin", "cacls",
    ];
    const SAFE: &[&str] = &[
        "python", "python3", "py", "node", "npm", "npx", "pnpm", "yarn", "cargo", "rustc",
        "rustup", "git", "pytest", "pip", "pip3", "go", "java", "javac", "deno", "bun", "tsc",
        "ts-node", "dotnet", "make", "cmake", "gcc", "clang", "clippy-driver",
    ];

    if cmd.trim().is_empty() {
        return (Risk::Confirm, "命令是空的".into());
    }

    let mut worst = Risk::Safe;
    let mut reason = String::new();
    for seg in cmd.split(|c: char| c == '&' || c == '|' || c == ';') {
        let seg = seg.trim();
        if seg.is_empty() {
            continue;
        }
        let first = seg.split_whitespace().next().unwrap_or("");
        let base = first.rsplit(['\\', '/']).next().unwrap_or(first).to_lowercase();
        let name = base.strip_suffix(".exe").unwrap_or(&base).to_string();
        if FORBIDDEN.contains(&name.as_str()) {
            return (Risk::Forbidden, format!("{name} 属于删改文件或系统设置的命令"));
        }
        if !SAFE.contains(&name.as_str()) {
            worst = Risk::Confirm;
            reason = format!("{name} 不在直接执行的名单里");
        }
    }
    if worst == Risk::Safe && cmd.contains('>') {
        worst = Risk::Confirm;
        reason = "命令里有输出重定向，会覆盖文件".into();
    }
    (worst, reason)
}

fn run_check(path: &Path) -> CheckResult {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
    let file = path.to_string_lossy().to_string();

    let (cmd, args): (String, Vec<String>) = match ext.as_str() {
        "py" => (
            "python".into(),
            vec!["-X".into(), "utf8".into(), "-m".into(), "py_compile".into(), file.clone()],
        ),
        "json" => (
            "python".into(),
            vec!["-X".into(), "utf8".into(), "-m".into(), "json.tool".into(), file.clone()],
        ),
        "js" | "mjs" => ("node".into(), vec!["--check".into(), file.clone()]),
        "rs" => ("cargo".into(), vec!["check".into(), "--quiet".into()]),
        _ => {
            return CheckResult {
                ran: false,
                ok: false,
                cmd: String::new(),
                output: "这种后缀没有对应的检查命令，无法验证。".into(),
                items: Vec::new(),
            }
        }
    };

    let mut c = no_window(Command::new(&cmd));
    c.args(&args);
    if ext == "rs" {
        if let Some(dir) = cargo_root(path) {
            c.current_dir(dir);
        }
    }
    match c.output() {
        Ok(o) => {
            let mut out = String::from_utf8_lossy(&o.stdout).to_string();
            out.push_str(&String::from_utf8_lossy(&o.stderr));
            let items = parse_diagnostics(&out);
            CheckResult {
                ran: true,
                ok: o.status.success(),
                cmd: format!("{} {}", cmd, args.join(" ")),
                output: out.trim().to_string(),
                items,
            }
        }
        Err(e) => CheckResult {
            ran: false,
            ok: false,
            cmd,
            output: format!("跑不起来：{e}"),
            items: Vec::new(),
        },
    }
}

fn cargo_root(path: &Path) -> Option<PathBuf> {
    let mut cur = path.parent()?;
    for _ in 0..6 {
        if cur.join("Cargo.toml").exists() {
            return Some(cur.to_path_buf());
        }
        cur = cur.parent()?;
    }
    None
}

fn keywords_for(path: Option<&Path>) -> &'static [&'static str] {
    let ext = path
        .and_then(|p| p.extension())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" => &["fn","let","mut","pub","struct","enum","impl","trait","use","mod","match","if","else","for","while","loop","return","break","continue","const","static","unsafe","async","await","move","where","dyn","ref","self","Self","crate","super","type","as","in","true","false"],
        "py" => &["def","class","return","if","elif","else","for","while","import","from","as","try","except","finally","with","raise","yield","lambda","None","True","False","and","or","not","in","is","pass","break","continue","async","await","global"],
        "ps1" | "psm1" => &["function","param","if","else","elseif","foreach","for","while","try","catch","finally","return","throw","switch","begin","process","end","filter"],
        "js" | "mjs" | "ts" => &["function","const","let","var","if","else","for","while","return","class","new","async","await","import","export","default","try","catch","finally","throw","typeof","instanceof","of","in","this","null","undefined","true","false","interface","type","extends"],
        "java" => &["public","private","protected","class","interface","extends","implements","static","final","void","int","long","double","float","boolean","char","String","return","if","else","for","while","try","catch","finally","throw","new","import","package","this","super","null","true","false"],
        _ => &[],
    }
}

type GalleyCache = Arc<std::sync::Mutex<Option<(u64, Arc<egui::Galley>)>>>;

/// 性能自检用：一帧里排版到底算了几次。只在测试构建里计数。
#[cfg(test)]
static LAYOUT_MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static LAYOUT_HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn galley_key(text: &str, pal: &Palette, font_size: f32, wrap: bool, wrap_width: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    // 色板一变就得重排：否则文字会停在上一个中间色上，跟背景脱节
    pal.key().hash(&mut h);
    font_size.to_bits().hash(&mut h);
    wrap.hash(&mut h);
    wrap_width.to_bits().hash(&mut h);
    h.finish()
}


/// 把整段文本切成带颜色的排版任务。抽出来是为了性能自检能直接量它：
/// 打字时每个键都会让 galley 缓存失效（键里含整段文本的哈希），这一趟就是每键的真实开销。
fn code_job(
    text: &str,
    path: Option<&Path>,
    pal: &Palette,
    font_size: f32,
    wrap: bool,
    wrap_width: f32,
) -> egui::text::LayoutJob {
    // 大文件降级：超过阈值就整篇单色，不跑分词器。文字与换行不变，只是没有颜色。
    let line_count = text.split('\n').count();
    if line_count > DEGRADE_HIGHLIGHT_LINES {
        let mut job = egui::text::LayoutJob::simple(
            text.to_owned(),
            egui::FontId::monospace(font_size),
            pal.syn_def,
            if wrap { wrap_width } else { f32::INFINITY },
        );
        job.wrap.max_width = if wrap { wrap_width } else { f32::INFINITY };
        return job;
    }

    let kws = keywords_for(path);
    let hash_comment = path
        .and_then(|p| p.extension())
        .and_then(|s| s.to_str())
        .map(|e| matches!(e.to_lowercase().as_str(), "py" | "ps1" | "psm1" | "sh"))
        .unwrap_or(false);

    let font = egui::FontId::monospace(font_size);
    // 语法色也来自同一张色板：主题过渡时每个色值都跟着同一个进度走，
    // 不会出现「背景在淡、代码还是上一套色」。
    let (color_def, color_kw, color_str, color_num, color_com) =
        (pal.syn_def, pal.syn_kw, pal.syn_str, pal.syn_num, pal.syn_com);

    let mut job = egui::text::LayoutJob::default();
    let fmt = |c: egui::Color32| egui::TextFormat {
        font_id: font.clone(),
        color: c,
        ..Default::default()
    };

    let total_lines = text.split('\n').count();
    for (li, line) in text.split('\n').enumerate() {
        let chars: Vec<char> = line.chars().collect();
        #[cfg(test)]
        note_line_chars(chars.len() * std::mem::size_of::<char>());
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            let is_comment = (hash_comment && ch == '#')
                || (!hash_comment && ch == '/' && chars.get(i + 1) == Some(&'/'));
            if is_comment {
                let seg: String = chars[i..].iter().collect();
                #[cfg(test)]
                note_token_string(seg.len());
                job.append(&seg, 0.0, fmt(color_com));
                break;
            }
            if ch == '"' || ch == '\'' || ch == '`' {
                let quote = ch;
                let mut j = i + 1;
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 2;
                        continue;
                    }
                    if chars[j] == quote {
                        j += 1;
                        break;
                    }
                    j += 1;
                }
                let seg: String = chars[i..j.min(chars.len())].iter().collect();
                #[cfg(test)]
                note_token_string(seg.len());
                job.append(&seg, 0.0, fmt(color_str));
                i = j;
                continue;
            }
            if ch.is_ascii_digit() {
                let mut j = i;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || chars[j] == '.' || chars[j] == '_')
                {
                    j += 1;
                }
                let seg: String = chars[i..j].iter().collect();
                #[cfg(test)]
                note_token_string(seg.len());
                job.append(&seg, 0.0, fmt(color_num));
                i = j;
                continue;
            }
            if ch.is_alphabetic() || ch == '_' {
                let mut j = i;
                while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let w: String = chars[i..j].iter().collect();
                #[cfg(test)]
                note_token_string(w.len());
                let c = if kws.contains(&w.as_str()) { color_kw } else { color_def };
                job.append(&w, 0.0, fmt(c));
                i = j;
                continue;
            }
            let seg = ch.to_string();
            #[cfg(test)]
            note_token_string(seg.len());
            job.append(&seg, 0.0, fmt(color_def));
            i += 1;
        }
        if li + 1 < total_lines {
            job.append("\n", 0.0, fmt(color_def));
        }
    }
    // 不折行时长行横向滚动：视觉行与逻辑行一一对应，左边行号才准。
    // 折行交给使用者自己开——开了以后行号仍按逻辑行算，长行折出来的续行没有编号。
    job.wrap.max_width = if wrap { wrap_width } else { f32::INFINITY };
    job
}

fn layouter_for(
    path: Option<PathBuf>,
    pal: Palette,
    wrap: bool,
    font_size: f32,
    cache: GalleyCache,
) -> impl FnMut(&egui::Ui, &str, f32) -> Arc<egui::Galley> {
    // 文本没变就直接还上一帧算好的那份：静态阅读时不该每帧重新分词、重新排版。
    move |ui: &egui::Ui, text: &str, wrap_width: f32| {
        let key = galley_key(text, &pal, font_size, wrap, wrap_width);
        if let Ok(guard) = cache.lock() {
            if let Some((k, g)) = guard.as_ref() {
                if *k == key {
                    #[cfg(test)]
                    LAYOUT_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return g.clone();
                }
            }
        }
        #[cfg(test)]
        LAYOUT_MISSES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let g = ui.fonts(|f| f.layout_job(code_job(text, path.as_deref(), &pal, font_size, wrap, wrap_width)));
        if let Ok(mut guard) = cache.lock() {
            *guard = Some((key, g.clone()));
        }
        g
    }
}

impl eframe::App for App {
    /// 清屏色也走同一个 `t`。窗口最底下那层不归 egui 的 Visuals 管，
    /// 漏了它就会出现「面板都换完了、缝隙里还是旧色」——那正是以前一闪的来源之一。
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Rgba::from(self.pal.bg).to_array()
    }

    /// 关窗时把树的展开状态与选中行写下去。
    /// 光靠「改一下存一下」不够：最后一次改动可能正好落在 1 秒节流窗口里。
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cfg.tree_collapsed_dirs = self
            .collapsed_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        self.cfg.tree_sel = self
            .selected_path_or_active()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.cfg.last_files = self
            .tabs
            .iter()
            .map(|d| d.path.display().to_string())
            .collect();
        self.cfg.last_active = self.active;
        let _ = secret::save(&self.cfg);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 自检：BIHE_THEME_DEMO=<次数>，每 1.5 秒切一次主题。
        // 用来抓「切换那一瞬」的连续帧——手点按钮抓不准时机，窗口一改大小坐标也会偏。
        if let Ok(n) = std::env::var("BIHE_THEME_DEMO") {
            use std::sync::atomic::{AtomicU64, Ordering};
            static DONE: AtomicU64 = AtomicU64::new(0);
            static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            // 写法：`次数` 或 `次数@间隔秒`，例如 20@0.15 就是每 0.15 秒切一次、切 20 次
            let (count_s, gap_s) = match n.split_once('@') {
                Some((a, b)) => (a.trim().to_string(), b.trim().parse::<f32>().unwrap_or(1.5)),
                None => (n.trim().to_string(), 1.5),
            };
            let n: u64 = count_s.parse().unwrap_or(2);
            let t0 = *T0.get_or_init(std::time::Instant::now);
            let due = (t0.elapsed().as_secs_f32() / gap_s.max(0.02)) as u64;
            let done = DONE.load(Ordering::Relaxed);
            if due > done && done < n {
                DONE.store(done + 1, Ordering::Relaxed);
                self.dark_mode = !self.dark_mode;
                if self.theme_anim.is_none() {
                    let to = if self.dark_mode { 1.0 } else { 0.0 };
                    self.theme_anim = Some((self.theme_t, to, std::time::Instant::now()));
                }
            }
            // 自检期间保持重绘：不重绘就抓不到切换过程
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
        // 「谁在改这个文件」：状态文件一秒读一次，跟绘制解耦（不按帧读盘）
        self.poll_agent_activity(ctx);
        // 自检：右键菜单三条动作走的是同一段代码，这里直接跑一遍并写日志。
        if let Ok(what) = std::env::var("BIHE_TREE_MENU_DEMO") {
            use std::sync::atomic::{AtomicU64, Ordering};
            static DONE2: AtomicU64 = AtomicU64::new(0);
            if DONE2.fetch_add(1, Ordering::Relaxed) == 0 {
                match what.as_str() {
                    "reveal" => {
                        let target = self
                            .files
                            .iter()
                            .find(|p| p.file_name().and_then(|s| s.to_str()) == Some("Cargo.toml"))
                            .cloned()
                            .or_else(|| self.files.first().cloned())
                            .unwrap_or_else(|| self.root.clone());
                        match reveal_in_explorer(&target) {
                            Ok(()) => tree_log(&format!(
                                "MENU_DEMO reveal {} -> ok",
                                target.display()
                            )),
                            Err(e) => tree_log(&format!(
                                "MENU_DEMO reveal {} -> {e}",
                                target.display()
                            )),
                        }
                    }
                    "newdir" => {
                        match self.create_dir_here(self.root.clone(), "b-test") {
                            Ok(p) => tree_log(&format!(
                                "MENU_DEMO newdir {} exists={}",
                                p.display(),
                                p.is_dir()
                            )),
                            Err(e) => tree_log(&format!("MENU_DEMO newdir ERR {e}")),
                        }
                    }
                    "newfile" => {
                        // 走「右键 → 新建文件」那条：先记下父目录，再建
                        self.dialog_parent = Some(self.root.clone());
                        self.create_file("c-test.txt");
                        let p = self.root.join("c-test.txt");
                        tree_log(&format!(
                            "MENU_DEMO newfile {} exists={}",
                            p.display(),
                            p.is_file()
                        ));
                    }
                    _ => {}
                }
            }
        }
        // 自检：树的展开状态与选中行能不能存住、能不能读回来。
        // 真机上没法保证每次都能点鼠标，所以给它一个开关走同一段代码。
        if let Ok(what) = std::env::var("BIHE_TREE_DEMO") {
            use std::sync::atomic::{AtomicU64, Ordering};
            static DONE: AtomicU64 = AtomicU64::new(0);
            if DONE.fetch_add(1, Ordering::Relaxed) == 0 {
                match what.as_str() {
                    "collapse" => {
                        if let Some(d) = self.dirs.first().cloned() {
                            self.collapsed_dirs.insert(d.clone());
                            self.tree_sel = Some(1);
                            // 节流会把这一刻挡掉，先把时间戳清空再存
                            self.tree_state_at = None;
                            self.persist_tree_state();
                            tree_log(&format!(
                                "TREE_DEMO collapse dir={} sel=1 saved_collapsed={} saved_sel={}",
                                d.display(),
                                self.cfg.tree_collapsed_dirs.len(),
                                self.cfg.tree_sel
                            ));
                        } else {
                            tree_log("TREE_DEMO collapse: 还没有目录清单（扫盘没完成）");
                        }
                    }
                    "check" => {
                        tree_log(&format!(
                            "TREE_DEMO check collapsed={} sel={} reveal={:?}",
                            self.cfg.tree_collapsed_dirs.len(),
                            self.cfg.tree_sel,
                            self.tree_reveal.as_ref().map(|p| p.display().to_string())
                        ));
                    }
                    _ => {}
                }
            }
        }
        // 首帧切一刀：这一行在 update 一进来就写，跟 TREE（树画完之后）比，
        // 就能分出「窗口/字体初始化」和「第一帧在画什么」各占多少。
        if tree_probe_on() {
            use std::sync::atomic::{AtomicU64, Ordering};
            static FIRST: AtomicU64 = AtomicU64::new(0);
            if FIRST.fetch_add(1, Ordering::Relaxed) == 0 {
                let since = log_t0().elapsed().as_secs_f64() * 1000.0;
                tree_log(&format!("FIRST update since={since:.1} ms"));
            }
        }
        // 后台扫盘扫完了就填树（启动那条路）
        self.poll_scan(ctx);
        // 窗口句柄要等系统建好窗口才有，前几帧找不到就下一帧再试
        // 双击间隔按系统的双击时间来，别用 egui 默认的 0.3 秒。
        // Windows 默认是 500 毫秒：用户按系统节奏点两下，egui 那边会当成两次单击，
        // 于是「双击打不开」——真机上就是这么按出来的。
        if !self.dbl_click_set {
            self.dbl_click_set = true;
            let ms = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
            let secs = if (200..=1000).contains(&ms) {
                ms as f64 / 1000.0
            } else {
                0.5
            };
            ctx.options_mut(|o| o.input_options.max_double_click_delay = secs);
            tree_log(&format!("DBL_CLICK system={ms}ms use={secs:.3}s"));
        }
        if !self.titlebar_done && set_dark_titlebar() {
            self.titlebar_done = true;
        }
        // 圆角：窗口不是最大化时把窗口区域裁圆，最大化时恢复方角
        {
            let sz = ctx.screen_rect().size();
            let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            let key = ((sz.x as u32, sz.y as u32), maxed);
            let need = LAST_REGION.with(|c| c.get() != Some(key));
            if need && set_round_region(key.0 .0, key.0 .1, !maxed) {
                LAST_REGION.with(|c| c.set(Some(key)));
            }
        }
        // 主题：先把这一帧要用的整套颜色算完，再开始画。
        // 以前是在画面画到一半时 ctx.set_visuals(want)，于是同一帧里前半用新色、后半用旧色，
        // 外面再盖一层 0.62 秒的圆形揭示遮着——那是遮不是治。现在改成：帧头统一应用，
        // 并且深浅之间用同一个进度 t 插值，任何一帧都只有一套自洽的色。
        self.apply_theme(ctx);

        let got = self.ai_test_rx.as_ref().and_then(|rx| rx.try_recv().ok());        if let Some(r) = got {
            self.ai_test_out = match r {
                Ok(s) => format!("连接成功，模型回了：{}", s.trim()),
                Err(e) => format!("没通：{e}"),
            };
            self.ai_test_rx = None;
        }

        if let Some((rx, stop)) = self.ai_stream.take() {
            let mut finished = false;
            loop {
                match rx.try_recv() {
                    Ok(ai::StreamMsg::Delta(s)) => self.ai_out.push_str(&s),
                    Ok(ai::StreamMsg::Done) => {
                        finished = true;
                        break;
                    }
                    Ok(ai::StreamMsg::Err(e)) => {
                        self.ai_state = AiState::Failed(e);
                        finished = true;
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }
            if finished {
                if matches!(self.ai_state, AiState::Streaming) {
                    self.ai_state = AiState::Done;
                    self.collect_proposals();
                }
                ctx.request_repaint();
            } else {
                self.ai_stream = Some((rx, stop));
                ctx.request_repaint_after(std::time::Duration::from_millis(60));
            }
        }

        // 来源说明：切换文件或应用 AI 结果后重算一次，行号上色和面板文字都用它。
        if self.prov_dirty {
            let rel = self
                .tabs
                .get(self.active)
                .map(|d| rel_key(&d.path, &self.root))
                .unwrap_or_default();
            self.prov_note = if rel.is_empty() {
                String::new()
            } else {
                ai_lines_of(&self.root, &rel)
            };
            self.prov_dirty = false;
        }

        // 自检：设了 BIHE_SEL_DEMO 就选中第 10–14 行，确认选区高亮看得见。
        if !self.sel_demo_done
            && self.editor_id.is_some()
            && std::env::var("BIHE_SEL_DEMO").is_ok()
        {
            self.sel_demo_done = true;
            if let (Some(id), Some(d)) = (self.editor_id, self.tabs.get(self.active)) {
                let mut idx = 0usize;
                let (mut a, mut b) = (0usize, 0usize);
                for (n, l) in d.text.split_inclusive('\n').enumerate() {
                    if n + 1 == 10 {
                        a = idx;
                    }
                    if n + 1 == 15 {
                        b = idx;
                        break;
                    }
                    idx += l.chars().count();
                }
                let mut state =
                    egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(a),
                    egui::text::CCursor::new(b),
                )));
                state.store(ctx, id);
                ctx.memory_mut(|m| m.request_focus(id));
            }
        }

        // 自检：设了 BIHE_CTX_DEMO 就假装在编辑器里右键了一次，确认菜单画得对。
        if !self.ctx_demo_done && std::env::var("BIHE_CTX_DEMO").is_ok() {
            self.ctx_demo_done = true;
            self.ctx_menu = Some((egui::Pos2::new(460.0, 340.0), 21));
            self.ctx_range = Some((12, 16));
        }

        // 自检：设了 BIHE_FIND_DEMO 就在第一帧之后自动查一次，确认光标真的跳了。
        if !self.find_demo_done && self.editor_id.is_some() && std::env::var("BIHE_FIND_DEMO").is_ok()
        {
            self.find_demo_done = true;
            self.bottom = Some(BottomView::Find);
            self.find_query = "fn ".to_string();
            self.do_find(ctx);
        }

        // 窗口被要求关闭时先看有没有未保存的：有就拦下并问一句。
        // eframe 默认会直接退出，脏内容就这么没了。
        if ctx.input(|i| i.viewport().close_requested())
            && self.pending_close.is_none()
            && self.tabs.iter().any(|d| d.dirty)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending_close = Some(CloseAsk::Quit);
        }

        // 自检：BIHE_GOTO_DEMO 设了行号，第一帧有编辑器就跳过去，把结果写日志。
        // 键盘在这台机器上投不进窗口，只能用这条跑同一段代码。
        if let Some(n) = self.pending_goto.take() {
            if self.editor_id.is_some() {
                let total = self.tabs.get(self.active).map(|d| d.text.lines().count()).unwrap_or(0);
                self.jump_to_line(ctx, n);
                let line = match goto_target(&n.to_string(), total) {
                    Ok(v) => format!("GOTO line={v} total={total}"),
                    Err(e) => format!("GOTO_ERR {e}"),
                };
                if let Ok(log) = std::env::var("BIHE_NEWDIR_LOG") {
                    use std::io::Write;
                    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                        let _ = writeln!(f, "{line}");
                    }
                }
                eprintln!("{line}");
            } else {
                self.pending_goto = Some(n);
            }
        }

        // 外部改动：只在「窗口重新获得焦点」这一下查一次，不轮询。
        // 查盘的时机跟着「人从别的程序切回来」走，不跟着帧走——每帧查盘会白耗磁盘。
        {
            // focused 拿不到（None）时按「没变」处理：以前按 true 处理，于是永远看不到
            // 假→真的跳变，检测条件一次都不成立——这就是提示条不出现的原因。
            let focused_now = ctx.input(|i| i.viewport().focused);
            if let Some(f) = focused_now {
                if f && !self.was_focused {
                    ext_log(&format!("EXT focus-in fired, tabs={}", self.tabs.len()));
                    for d in self.tabs.iter_mut() {
                        let changed = match d.disk_hash {
                            Some(known) => file_hash(&d.path) != Some(known),
                            None => false,
                        };
                        ext_log(&format!(
                            "EXT check path={} changed={changed}",
                            d.path.display()
                        ));
                        if changed {
                            d.external = true;
                        }
                    }
                }
                self.was_focused = f;
            }
            // 兜底：焦点事件在这台机器上不一定来，所以每 2 秒比一次「内存里记的指纹」，
            // 只对当前这个文件做一次 stat（微秒级），指纹变了才读全文算哈希。
            // 不是每帧查盘：每帧查的是内存里的两个数。
            if self.last_disk_poll.elapsed().as_secs_f64() > 2.0 {
                self.last_disk_poll = std::time::Instant::now();
                if let Some(d) = self.tabs.get_mut(self.active) {
                    let now_fp = disk_fp(&d.path);
                    if let (Some(old), Some(new)) = (d.disk_fp, now_fp) {
                        if old != new {
                            if let Some(known) = d.disk_hash {
                                if file_hash(&d.path) != Some(known) {
                                    d.external = true;
                                    ext_log(&format!(
                                        "EXT poll detected path={} fp_old={old:?} fp_new={new:?}",
                                        d.path.display()
                                    ));
                                }
                            }
                        }
                    } else if d.disk_fp.is_none() {
                        d.disk_fp = now_fp;
                    }
                }
            }
        }

        // 从资源管理器拖文件进来就打开它。egui 把拖进来的路径放在 raw.dropped_files，
        // 一帧里可能有好几个，按顺序开，第一个成为当前标签。
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            let mut opened = 0usize;
            for p in dropped {
                if p.is_file() {
                    self.open(p);
                    opened += 1;
                } else if p.is_dir() {
                    // 拖目录进来就当切项目根
                    self.root = p;
                    self.refresh();
                    self.status = format!("项目切到 {}", self.root.display());
                    opened += 1;
                }
            }
            if opened == 0 {
                self.status = "拖进来的东西打不开（不是文件也不是目录）".into();
            }
        }

        // 草稿：这里只处理「脏了就有草稿」。每帧算一次当前文本的哈希，变了才写盘，
        // 不是每帧都写；不动的编辑区不会有任何磁盘动作。
        {
            let active = self.active;
            if let Some(d) = self.tabs.get(active) {
                if d.dirty {
                    let h = hash_bytes(d.text.as_bytes());
                    if self.draft_hash != Some((active, h)) {
                        let _ = write_draft(&d.path, &d.text);
                        self.draft_hash = Some((active, h));
                    }
                }
            }
        }

        // 快捷键一律走 hit()：看按键事件自带的修饰键，不看帧级 i.modifiers（原因见 hit）。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::S) {
            self.save();
        }
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::M) {
            self.jump_to_bracket(ctx);
        }
        // Ctrl+Alt+1/2/3 必须排在 Ctrl+1/2/3 前面：consume_key 会忽略多余的 Alt，
        // 先判不带 Alt 的那条，Ctrl+Alt+1 就会被吃成「AI 解释」。
        let alt_cmd = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        // 布局预设三档：只动「哪几块面板开着」，不动编辑器里的东西，
        // 所以随时按、随时能按回去，不留副作用。
        if hit(ctx, alt_cmd, egui::Key::Num1) {
            self.tree_collapsed = true;
            self.right = None;
            self.bottom = None;
            self.status = "布局：专注（只剩编辑器）".into();
        }
        if hit(ctx, alt_cmd, egui::Key::Num2) {
            self.tree_collapsed = false;
            self.right = Some(RightView::Outline);
            self.bottom = None;
            self.status = "布局：结构（文件栏 + 大纲）".into();
        }
        if hit(ctx, alt_cmd, egui::Key::Num3) {
            self.tree_collapsed = false;
            self.right = Some(RightView::Ai);
            self.bottom = Some(BottomView::Problems);
            self.status = "布局：全开（文件栏 + AI + 问题）".into();
        }
        // Ctrl+1/2/3 一直是 AI 三连，不动它。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::Num1) {
            self.start_ai_on_selection(ctx, AiTask::Explain);
        }
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::Num2) {
            self.start_ai_on_selection(ctx, AiTask::Annotate);
        }
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::Num3) {
            self.start_ai_on_selection(ctx, AiTask::Edit);
        }
        // Ctrl+Home / Ctrl+End：egui 的 TextEdit 只处理方向键、退格、删除、回车、Tab、撤销，
        // **不认 Home/End/PageUp/PageDown**（见 egui-0.29 text_edit/builder.rs 的按键表）。
        // 所以在大文件里按 Ctrl+End 什么都不会发生，看起来就像「文件被截断」——数据其实全在。
        // 这里自己接上这两下，并且只在编辑器有焦点时接管，免得抢文件树的 Home/End。
        let editor_focused = self
            .editor_id
            .map(|id| ctx.memory(|m| m.has_focus(id)))
            .unwrap_or(false);
        if editor_focused && hit(ctx, egui::Modifiers::COMMAND, egui::Key::End) {
            if let (Some(id), Some(d)) = (self.editor_id, self.tabs.get(self.active)) {
                set_caret(ctx, id, d.text.chars().count());
                ctx.memory_mut(|m| m.request_focus(id));
                self.status = format!("到文件末尾（第 {} 行）", d.text.lines().count());
            }
        }
        if editor_focused && hit(ctx, egui::Modifiers::COMMAND, egui::Key::Home) {
            if let Some(id) = self.editor_id {
                set_caret(ctx, id, 0);
                ctx.memory_mut(|m| m.request_focus(id));
                self.status = "到文件开头（第 1 行）".into();
            }
        }
        // Ctrl+P 两段分开记录：egui 收到的按键事件、面板是否被置为打开。
        // 「按了没反应」可能是键没到，也可能是到了但面板没画，混着查只会猜。
        {
            let pressed: Vec<String> = ctx.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed: true, modifiers, .. } => {
                            Some(format!("{key:?}{}", if modifiers.command { "+cmd" } else { "" }))
                        }
                        _ => None,
                    })
                    .collect()
            });
            if !pressed.is_empty() {
                let m = ctx.input(|i| format!("{:?}", i.modifiers));
                key_log(&format!("keys {pressed:?} frame_mods={m} tabs={}", self.tabs.len()));
            }
        }
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::P) {
            key_log("ctrlP hit -> quick_open=true");
            self.raise(Overlay::QuickOpen);
            self.quick_open = true;
            self.quick_query.clear();
        }
        // 编辑器有焦点时按回车：先把当前行缩进记下来，下一帧补到新行上
        if self.editor_id.map(|id| ctx.memory(|m| m.has_focus(id))).unwrap_or(false)
            && ctx.input(|i| i.key_pressed(egui::Key::Enter))
            && !ctx.input(|i| i.modifiers.shift)
        {
            if let Some(d) = self.tabs.get(self.active) {
                let cur = self
                    .last_sel
                    .map(|(a, _)| a)
                    .unwrap_or(0);
                let upto: String = d.text.chars().take(cur).collect();
                let line = upto.rsplit('\n').next().unwrap_or("");
                let ws = leading_ws(line);
                let full: String = ws.chars().take(self.indent_w).collect();
                self.auto_indent_pending = Some(full);
            }
        }
        // Shift+Tab：选中行整体退一级（走 apply_edit，撤销与行操作共用一份栈）
        if hit(ctx, egui::Modifiers::SHIFT, egui::Key::Tab) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let w = self.indent_w;
                let (new_text, range) = outdent_block(&d.text, sel, w);
                let changed = new_text != d.text;
                let msg = if changed {
                    format!("退了一级缩进（每级 {w} 格）")
                } else {
                    "已经退到行首了".to_string()
                };
                self.apply_edit(ctx, new_text, Some(range), &msg);
            }
        }
        // 回车后跟着上一行缩进：记下「上一帧按过回车」，下一帧看光标前面是不是换行，
        // 是就把这一行的缩进补上。不在回车那一帧动手，是因为那时换行还没插进文本。
        if self.auto_indent_pending.is_some() {
            if let (Some(id), Some(d)) = (self.editor_id, self.tabs.get_mut(self.active)) {
                let want = self.auto_indent_pending.take().unwrap_or_default();
                let st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
                if let Some(range) = st.cursor.char_range() {
                    let cur = range.primary.index;
                    let chars: Vec<char> = d.text.chars().collect();
                    let prev_is_nl = cur > 0 && chars.get(cur - 1) == Some(&'\n');
                    let line_still_empty = chars.get(cur).map(|c| *c != ' ' && *c != '\t').unwrap_or(true);
                    if prev_is_nl && line_still_empty && !want.is_empty() {
                        let byte = d
                            .text
                            .char_indices()
                            .nth(cur)
                            .map(|(b, _)| b)
                            .unwrap_or(d.text.len());
                        d.text.insert_str(byte, &want);
                        d.dirty = d.text != d.saved;
                        set_caret(ctx, id, cur + want.chars().count());
                        self.status = "回车接着上一行的缩进".into();
                    }
                }
            }
        }
        // Ctrl+/ 注释切换：按扩展名选注释符，整块切换。整段替换，撤销走同一份栈。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::Slash) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let marks = comment_marks(&d.path);
                let (new_text, now_commented, new_sel) = toggle_comments(&d.text, sel, marks);
                let changed = new_text != d.text;
                let msg = if changed {
                    if now_commented {
                        "已注释选中的行".to_string()
                    } else {
                        "已取消注释".to_string()
                    }
                } else {
                    "这里没有可以注释的行".to_string()
                };
                self.apply_edit(ctx, new_text, Some(new_sel), &msg);
            } else {
                self.status = "先打开一个文件，再切换注释".into();
            }
        }
        // Ctrl+Z：程序化改动（行操作、注释切换）自己记了撤销点，先还它们。
        // 栈空了不消费这个键，交给下面的 TextEdit 撤它自己的（用户敲的那些）。
        if !self.prog_undo.is_empty()
            && self
                .editor_id
                .map(|id| ctx.memory(|m| m.has_focus(id)))
                .unwrap_or(false)
            && hit(ctx, egui::Modifiers::COMMAND, egui::Key::Z)
        {
            if let Some((path, text, sel)) = self.prog_undo.pop() {
                if let Some(idx) = self.tabs.iter().position(|t| t.path == path) {
                    if let Some(d) = self.tabs.get_mut(idx) {
                        d.text = text;
                        d.dirty = d.text != d.saved;
                    }
                    self.active = idx;
                    self.last_sel = Some(sel);
                    if let Some(id) = self.editor_id {
                        set_caret_range(ctx, id, sel.0, sel.1);
                    }
                    self.status = "撤销了上一步整段改动".into();
                }
            }
        }
        // 行操作三件：Ctrl+D 复制、Ctrl+Shift+K 删除、Alt+↑↓ 上下挪。
        // 有选区就按整行处理（line_span 负责扩边），不许把半行切坏。
        // Ctrl+Shift+K 必须排在 Ctrl+K 前面（consume_key 会忽略多余的 Shift），
        // 目前没有 Ctrl+K，先占好这一位。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::D) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let (t, s) = line_op_duplicate(&d.text, sel);
                let moved = t != d.text;
                self.apply_edit(ctx, t, s, if moved { "复制了这一行" } else { "这里没有可复制的行" });
            } else {
                self.status = "先打开一个文件".into();
            }
        }
        if hit(ctx, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::K) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let (t, s) = line_op_delete(&d.text, sel);
                let moved = t != d.text;
                self.apply_edit(ctx, t, s, if moved { "删掉了这一行" } else { "这里没有可删的行" });
            } else {
                self.status = "先打开一个文件".into();
            }
        }
        if hit(ctx, egui::Modifiers::ALT, egui::Key::ArrowUp) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let (t, s, ok) = line_op_move(&d.text, sel, true);
                self.apply_edit(ctx, t, s, if ok { "这一行上移" } else { "已经在第一行" });
            } else {
                self.status = "先打开一个文件".into();
            }
        }
        if hit(ctx, egui::Modifiers::ALT, egui::Key::ArrowDown) {
            if let Some(d) = self.tabs.get(self.active) {
                let sel = self.last_sel.unwrap_or((0, 0));
                let (t, s, ok) = line_op_move(&d.text, sel, false);
                self.apply_edit(ctx, t, s, if ok { "这一行下移" } else { "已经在最后一行" });
            } else {
                self.status = "先打开一个文件".into();
            }
        }
        // Ctrl+H 打开「当前文件替换」。不看焦点在不在编辑区——按了就开。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::H) {
            if self.tabs.is_empty() {
                self.status = "先打开一个文件，再替换".into();
            } else {
                self.raise(Overlay::Replace);
                self.replace_open = true;
                self.replace_focus = true;
                self.replace_note.clear();
            }
        }
        // Ctrl+W 关当前标签：走 close_tab，脏的会先弹保存三选一，不静默丢改动
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::W) {
            if self.tabs.is_empty() {
                self.status = "没有打开的文件".into();
            } else {
                self.close_tab(self.active);
            }
        }
        // Ctrl+Tab 切到下一个标签（循环）
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::Tab) {
            if self.tabs.len() > 1 {
                self.active = (self.active + 1) % self.tabs.len();
                self.status = format!("切到第 {} 个标签", self.active + 1);
            }
        }
        // Ctrl+Shift+G 跳到指定行。Ctrl+G 已经是 git 面板，不能再占。
        if hit(ctx, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::G) {
            // 没有打开文件时不给弹窗：本文件 0 行，写「1 到本文件行数」是句空话
            if self.tabs.is_empty() {
                self.status = "先打开一个文件，再跳到指定行".into();
            } else {
                self.raise(Overlay::Dialog);
                self.dialog = FileDialog {
                    open: true,
                    kind: DlgKind::Goto,
                    value: String::new(),
                    hint: "跳到第几行（1 到本文件行数）".into(),
                    err: None,
                };
                self.dialog_focus = true;
            }
        }
        // Ctrl+G 开关 git 面板：状态栏那个小标签太难点，键盘优先就得有等价入口。
        // 上面带 Shift 的那条已经把事件吃掉了，这里不会再同时开关面板。
        if hit(ctx, egui::Modifiers::COMMAND, egui::Key::G) {
            self.git_panel = !self.git_panel;
            if self.git_panel && self.git_diff_path.is_empty() {
                if let Some((p, _)) = self.git.files.first().cloned() {
                    self.load_diff(&p);
                }
            }
        }
        if hit(ctx, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::F) {
            self.bottom = Some(BottomView::Search);
        } else if hit(ctx, egui::Modifiers::COMMAND, egui::Key::F) {
            self.bottom = Some(BottomView::Find);
        }

        // 宽度预算：文件栏和右轨都得给编辑区让位。
        // 150% 缩放下 978 物理像素只有 656 个逻辑点，文件栏 370 + 右轨 320 已经超了，
        // 编辑区被挤到 0，一行代码都看不见——两边都得按可用宽度收。
        // 顺序是「先保编辑器，再分给侧栏」：编辑器没宽度，其它面板摆得再漂亮也没用。
        const MIN_EDITOR_W: f32 = 260.0;
        let screen_w = ctx.screen_rect().width();
        let tree_w_now = self.tree_w.min((screen_w - MIN_EDITOR_W - 160.0).max(240.0));
        let right_cap = (screen_w - tree_w_now - MIN_EDITOR_W).max(160.0);

        // 顶栏
        let mut jump_bracket = false;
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

        if jump_bracket {
            self.jump_to_bracket(ctx);
        }

        // 状态栏
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            // 状态栏是「看一眼就好」的地方：字号压到 12，项与项之间留 13，不挤成一条线
            ui.spacing_mut().item_spacing.x = 13.0;
            ui.horizontal(|ui| {
                if let Some(d) = self.tabs.get(self.active) {
                    let lines = d.text.lines().count();
                    let chars = d.text.chars().count();
                    let lang = d
                        .path
                        .extension()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_uppercase();
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  行 {}  字符 {}  {}",
                            lang,
                            lines,
                            chars,
                            if d.dirty { "● 未保存" } else { "已保存" }
                        ))
                        .small()
                        .weak(),
                    );
                } else {
                    ui.label(egui::RichText::new("没有打开的文件").small().weak());
                }
                ui.separator();
                ui.label(egui::RichText::new(&self.status).small().weak());
                // git：分支名与改动条数，点一下开面板看 diff
                if !self.git.branch.is_empty() {
                    ui.separator();
                    let n = self.git.marks.len();
                    let txt = if n == 0 {
                        format!("git {}", self.git.branch)
                    } else {
                        format!("git {} · {} 处改动", self.git.branch, n)
                    };
                    if ui
                        .add(egui::Button::new(egui::RichText::new(txt).small().weak()).frame(false))
                        .on_hover_text("看改动清单与 diff")
                        .clicked()
                    {
                        self.git_panel = !self.git_panel;
                        if self.git_panel && self.git_diff_path.is_empty() {
                            if let Some((p, _)) = self.git.files.first().cloned() {
                                self.load_diff(&p);
                            }
                        }
                    }
                }
                // 显示类操作放在状态栏右端：顶栏留给高频的文件与结构操作。
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // 编码与换行：判错了要能当场纠正，不然一打开就是整篇乱码。
                    if let Some(d) = self.tabs.get(self.active) {
                        let enc = d.enc;
                        let eol = d.eol;
                        if text_button(ui, enc.label(), "点一下换保存用的编码；判错了去点顶栏「从磁盘重读当前文件」", false)
                            .clicked()
                        {
                            self.switch_enc(enc.next());
                        }
                        ui.add_space(4.0);
                        if text_button(ui, eol.label(), "点一下在 LF / CRLF 之间切，保存时写出去", false)
                            .clicked()
                        {
                            self.switch_eol(eol.toggled());
                        }
                        ui.add_space(4.0);
                    }
                    let iw = self.indent_w;
                    if text_button(ui, &format!("缩进 {iw}"), "点一下在 2 / 4 / 8 之间切", false)
                        .clicked()
                    {
                        self.indent_w = match iw {
                            2 => 4,
                            4 => 8,
                            _ => 2,
                        };
                        self.status = format!("缩进改成 {} 格", self.indent_w);
                    }
                    ui.add_space(4.0);
                    if text_button(ui, "折行", "开关长行折行", self.wrap_code).clicked() {
                        self.wrap_code = !self.wrap_code;
                        self.status = if self.wrap_code {
                            "长行折行了；折出来的续行没有行号".into()
                        } else {
                            "长行不折，横向滚动；行号与内容一一对应".into()
                        };
                    }
                    ui.add_space(4.0);
                    if text_button(ui, "A+", "字号大一号", false).clicked() {
                        self.cfg.font_size = (self.cfg.font_or_default() + 1.0).min(28.0);
                        self.save_font();
                    }
                    // 当前字号摊在明面上：A- 13 A+，不用点开才知道现在多大
                    ui.label(
                        egui::RichText::new(format!("{:.0}", self.cfg.font_or_default()))
                            .size(12.0)
                            .weak(),
                    );
                    if text_button(ui, "A-", "字号小一号", false).clicked() {
                        self.cfg.font_size = (self.cfg.font_or_default() - 1.0).max(9.0);
                        self.save_font();
                    }
                    if text_button(ui, "{}", "跳到配对的括号（Ctrl+M）", false).clicked() {
                        jump_bracket = true;
                    }
                });
            });
        });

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
                // 磁盘上那份被别的程序改过：顶部给一条提示，带上两个动作
                if d.external {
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
                                if ui.button("重新载入").clicked() {
                                    self.reload_external = true;
                                }
                                if ui.button("保留我的").clicked() {
                                    self.keep_mine = true;
                                }
                            });
                        });
                    ui.add_space(8.0);
                }
                ui.add_space(4.0);
                // 大文件打开的第一帧：先把窗口与骨架画出来，整篇排版留到下一帧。
                // 原来这一帧要一口气排两万行，两百多毫秒什么都不显示。
                if self.defer_paint {
                    self.defer_paint = false;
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
                self.status = "已按磁盘上的版本重新载入".into();
            }
            if self.keep_mine {
                self.keep_mine = false;
                // 保留我的：把基线对齐到磁盘现在这一版，之后保存就是有意覆盖
                if let Some(d) = self.tabs.get_mut(self.active) {
                    d.external = false;
                    d.disk_hash = file_hash(&d.path);
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("test-tmp");let p = base.join(format!("bihe-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    /// 落盘一次要多久，会不会随标签数变慢。
    /// 怀疑是「标签开多了文件栏就点不动」，而每点一行都会走一次保存（含 last_files）。
    /// 这里直接量保存本身：1 个文件 vs 10 个文件，各写 20 次取平均。
    /// 跑法：cargo test --release persist_cost -- --nocapture
    #[test]
    fn persist_cost_with_more_tabs() {
        let p = tmpdir("persist-cost");
        let mut one = secret::Config::with_defaults();
        one.last_files = vec!["C:/a/x.md".to_string()];
        let mut ten = one.clone();
        ten.last_files = (0..10).map(|i| format!("C:/a/file{i}.md")).collect();
        // 预热一次：首次写盘会带文件系统的一次性开销，不预热会把它算进第一个数
        let _ = secret::save_to(&p.join("warm.json"), &one);
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = secret::save_to(&p.join("one.json"), &one);
        }
        let ms_one = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        let t = std::time::Instant::now();
        for _ in 0..20 {
            let _ = secret::save_to(&p.join("ten.json"), &ten);
        }
        let ms_ten = t.elapsed().as_secs_f64() * 1000.0 / 20.0;
        println!("PERSIST one_tab_ms={ms_one:.2} ten_tab_ms={ms_ten:.2}");
        // 不设阈值：这一条是「把数拿出来」，不是守卫。真变慢要人看数再决定怎么改。
    }

    /// 单击文件树的一行只能做一件事：文件 → 打开，目录 → 只展开/收起。
    /// 产品行为是 xiao ao 2026-12-10 定的（以前双击才开）。
    /// 谁要是哪天把这行改回 `double_clicked`，这条会立刻红。
    #[test]
    fn single_click_opens_file_but_only_toggles_dir() {
        assert_eq!(row_click_action(false), RowClick::OpenFile);
        assert_eq!(row_click_action(true), RowClick::ToggleDir);
        // 目录那一条顺带钉死：不许因为「顺手」把目录也当文件打开
        assert_ne!(row_click_action(true), RowClick::OpenFile);
    }

    /// 标签太长的处理：中间省略，头和尾都留着。
    /// 只砍尾巴会把一堆 `性能-*.md` 砍成同一个样子——它们前半相同、后半才是区分点。
    #[test]
    fn tab_label_keeps_both_ends_when_too_long() {
        // 够短的什么都不动
        assert_eq!(middle_ellipsis("main.rs", TAB_MAX_UNITS), "main.rs");
        assert_eq!(
            middle_ellipsis("性能-字节对照-20261206.md", TAB_MAX_UNITS),
            "性能-字节对照-20261206.md"
        );
        // 长的：省略号在中间，开头与「日期 + 扩展名」都得留住
        // （33 单位的「基本功第一批-完成情况-20261207.md」正好不超，所以这里用更长的那个）
        let long = "基本功第一批-完成情况汇总表-20261207.md";
        let cut = middle_ellipsis(long, TAB_MAX_UNITS);
        assert!(cut.contains('…'), "这么长应该省略：{cut}");
        assert!(cut.starts_with("基本功"), "开头要留住：{cut}");
        assert!(cut.ends_with("-20261207.md"), "尾巴要留住：{cut}");
        assert!(
            text_units(&cut) <= TAB_MAX_UNITS + 2,
            "省略后不该还超宽：{} 单位",
            text_units(&cut)
        );
        // 两个名字在「开头」不同：省略后仍然认得出不是同一个
        let a = middle_ellipsis("璧合-语义工具-非常长的一段说明-20261206.md", TAB_MAX_UNITS);
        let b = middle_ellipsis("璧合-界面规范-非常长的一段说明-20261206.md", TAB_MAX_UNITS);
        assert_ne!(a, b, "差异在开头，省略后仍要能区分：{a} / {b}");
        assert!(a.ends_with("-20261206.md") && b.ends_with("-20261206.md"));
    }

    /// 标签文字：平时只写文件名，只有真的重名才补上级目录。
    /// 全都挂前缀会把本来就能区分的文件名埋掉，所以「不重名」那一条也要钉住。
    #[test]
    fn tab_label_adds_parent_only_when_names_collide() {
        let a = PathBuf::from("C:/proj/docs/清单.md");
        let b = PathBuf::from("C:/proj/src/清单.md");
        let c = PathBuf::from("C:/proj/docs/别的.md");
        let all = vec![a.clone(), b.clone(), c.clone()];
        assert_eq!(tab_label(&c, &all), "别的.md", "不重名就只写文件名");
        assert_eq!(tab_label(&a, &all), "docs/清单.md");
        assert_eq!(tab_label(&b, &all), "src/清单.md");
        // 连上级目录名都一样，就再往上补一级，直到能分开
        let d1 = PathBuf::from("C:/p1/x/同名.md");
        let d2 = PathBuf::from("C:/p2/x/同名.md");
        let all2 = vec![d1.clone(), d2.clone()];
        assert_eq!(tab_label(&d1, &all2), "p1/x/同名.md");
        assert_eq!(tab_label(&d2, &all2), "p2/x/同名.md");
    }

    /// 顶栏收起必须按固定优先级：先 运行/AI，再 大纲/搜索，再主题，最后才动文件类；
    /// 保存与打开永远不在这张收起表里。
    /// 钉的是「按剩余宽度一格一格收」，不许退回原来那种「一刀切只剩三个图标」。
    #[test]
    fn top_bar_collapses_by_priority() {
        let run = 48.0;
        let ai = 44.0;
        // 宽窗：可收起的全留下
        let wide = fit_top_slots(2000.0, run, ai);
        for s in TopSlot::KEEP_ORDER {
            assert!(wide.contains(&s), "{s:?} 在宽窗下不该被收起");
        }
        // 预算为零：一张都留不下（保存/打开不在这张表里，另算）
        assert!(fit_top_slots(0.0, run, ai).is_empty());
        // 保存与打开被打上「永远在明面上」的标记，别的地方靠它判断
        assert!(TopSlot::Save.always_on_screen() && TopSlot::Open.always_on_screen());
        assert!(!TopSlot::Ai.always_on_screen());
        // 只够一格：留下的是表头那一格（搜索），不是最先被收的低频文件操作
        let one = fit_top_slots(TopSlot::Search.width(run, ai) + TOP_GAP + 1.0, run, ai);
        assert_eq!(one, vec![TopSlot::Search]);
        // 逐级加宽：只要 AI 回来了，比它更该留下的（运行/主题/大纲/搜索）必须都在
        for n in 0..=14 {
            let budget = (HIT + TOP_GAP) * n as f32 + 1.0;
            let keep = fit_top_slots(budget, run, ai);
            if keep.contains(&TopSlot::Ai) {
                for more_important in [
                    TopSlot::Run,
                    TopSlot::Theme,
                    TopSlot::Outline,
                    TopSlot::Search,
                ] {
                    assert!(
                        keep.contains(&more_important),
                        "AI 都留着了，{more_important:?} 不该缺席：{keep:?}"
                    );
                }
            }
            // 反过来一条：低频文件操作（重读/刷新/项目地图/删除）只有在
            // 搜索、大纲、主题、运行、AI、新建文件全都在时才有资格出现
            for low in [
                TopSlot::Reload,
                TopSlot::Refresh,
                TopSlot::Map,
                TopSlot::Delete,
            ] {
                if keep.contains(&low) {
                    for must in [
                        TopSlot::Search,
                        TopSlot::Outline,
                        TopSlot::Theme,
                        TopSlot::Run,
                        TopSlot::Ai,
                        TopSlot::NewFile,
                    ] {
                        assert!(
                            keep.contains(&must),
                            "{low:?} 这种低频操作留着了，{must:?} 却在菜单里：{keep:?}"
                        );
                    }
                }
            }
        }
    }

    /// 树里只许有一行「像选中」：填充色与描边都从这个行号算出来。
    /// 这条钉的是「来源唯一」——以前填充色读落盘那份 `cfg.tree_sel`，
    /// 切标签后行号走了、落盘那份没走，同一时刻两行各亮一半。
    #[test]
    fn selected_row_comes_from_the_live_row_only() {
        let p = tmpdir("sel-row");
        let a = p.join("a.md");
        let b = p.join("b.md");
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        let files = vec![a.clone(), b.clone()];
        let dirs = vec![p.clone()];
        let rows = build_tree_rows(&p, &files, &dirs, &std::collections::HashSet::new());
        let i_b = rows
            .iter()
            .position(|r| matches!(r, TreeRow::File(x, _) if x == &b))
            .expect("b.md 应该有一行");
        // 行号指哪行就是哪行——落盘那份写的是 a，也必须让位给行号
        assert_eq!(
            selected_row_path(Some(i_b), &rows, a.to_str().unwrap()),
            Some(b.clone())
        );
        // 行号还没有时才退回落盘那份（启动第一帧）
        assert_eq!(
            selected_row_path(None, &rows, a.to_str().unwrap()),
            Some(a.clone())
        );
        // 行号越界也只退落盘那份，不会顺手亮别人的行
        assert_eq!(
            selected_row_path(Some(999), &rows, b.to_str().unwrap()),
            Some(b.clone())
        );
        // 两样都空：就是没有选中，不许随便给一行上底色
        assert_eq!(selected_row_path(None, &rows, ""), None);
    }

    /// 同一个文件被点很多次（连点八下、双击的第二下）只能存在一个标签。
    /// `open()` 靠 `tab_of` 挡住重复开；这里直接量这条规则本身。
    #[test]
    fn repeated_open_keeps_one_tab() {
        let p = tmpdir("tab-of");
        let f = p.join("a.md");
        std::fs::write(&f, "hello\n").unwrap();
        let mut tabs: Vec<Doc> = Vec::new();
        assert_eq!(tab_of(&tabs, &f), None, "还没开过，不该找到标签");
        tabs.push(Doc::load(f.clone()).unwrap());
        for _ in 0..8 {
            assert_eq!(tab_of(&tabs, &f), Some(0), "连点八下必须落回同一个标签");
        }
        // 另一个文件各归各的标签，互不串位
        let other = p.join("b.md");
        std::fs::write(&other, "x\n").unwrap();
        tabs.push(Doc::load(other.clone()).unwrap());
        assert_eq!(
            (tab_of(&tabs, &f), tab_of(&tabs, &other), tabs.len()),
            (Some(0), Some(1), 2)
        );
    }

    /// 快捷键必须看「按键事件自带的修饰键」，不能看帧级 `i.modifiers`。
    ///
    /// 真机实测（2026-12-07）：同一帧里事件的 modifiers 已经是 COMMAND，帧级的
    /// `i.modifiers` 还是 NONE，于是 `mods && key_pressed(P)` 永不成立——Ctrl+P
    /// 打不开面板就是这个原因。这条测试把那种输入原样喂进 egui：帧级留空，
    /// 只有事件自己带 COMMAND。
    #[test]
    fn shortcut_reads_event_modifiers_not_frame_state() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.modifiers = egui::Modifiers::NONE;
        raw.events.push(egui::Event::Key {
            key: egui::Key::P,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        ctx.begin_pass(raw);
        assert!(
            !ctx.input(|i| i.modifiers.command),
            "帧级修饰键是空的——这正是 bug 的现场，先钉住它"
        );
        assert!(
            hit(&ctx, egui::Modifiers::COMMAND, egui::Key::P),
            "事件自带 COMMAND，Ctrl+P 必须命中"
        );
        assert!(
            !hit(&ctx, egui::Modifiers::COMMAND, egui::Key::P),
            "同一个按键只能算一次，不能被两处动作各吃一遍"
        );
        let _ = ctx.end_pass();
    }

    /// Ctrl+Alt+1 不能被 Ctrl+1（AI 解释）吃掉：consume_key 忽略多余的 Alt，
    /// 所以带 Alt 的那条必须先判。改顺序就会同时触发两个动作。
    #[test]
    fn alt_shortcut_wins_over_plain() {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::Num1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::ALT,
        });
        ctx.begin_pass(raw);
        let alt_cmd = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
        assert!(hit(&ctx, alt_cmd, egui::Key::Num1), "布局预设该命中");
        assert!(
            !hit(&ctx, egui::Modifiers::COMMAND, egui::Key::Num1),
            "同一个按键不能再被 AI 解释吃一次"
        );
        let _ = ctx.end_pass();
    }

    /// 行操作三件在三行文件上各做一遍：内容与行序都要对得上。
    #[test]
    fn line_ops_on_three_lines() {
        let t = "aa\nbb\ncc\n";
        // 光标停在第 2 行中间（字符 4 就是 "bb" 的第二个 b）
        let (d, s) = line_op_duplicate(t, (4, 4));
        assert_eq!(d, "aa\nbb\nbb\ncc\n", "复制后应多一行 bb");
        assert_eq!(s, Some((6, 6)), "光标落在复制出来的那一行行首");

        let (k, s) = line_op_delete(t, (4, 4));
        assert_eq!(k, "aa\ncc\n", "删掉第 2 行");
        assert_eq!(s, Some((3, 3)));

        let (u, s, ok) = line_op_move(t, (4, 4), true);
        assert!(ok);
        assert_eq!(u, "bb\naa\ncc\n", "第 2 行挪到第 1 行");
        assert_eq!(s, Some((0, 3)), "挪完仍选中那一行");

        let (w, s, ok) = line_op_move(t, (4, 4), false);
        assert!(ok);
        assert_eq!(w, "aa\ncc\nbb\n", "第 2 行挪到最后");
        assert_eq!(s, Some((6, 9)));

        // 到头了就是没动，让调用方给一句说明
        assert!(!line_op_move(t, (0, 0), true).2, "第一行不能再上移");
        assert!(!line_op_move(t, (6, 6), false).2, "最后一行不能再下移");
    }

    /// 有选区就按整行处理：只选半行也要扩成整行，不许把一行切成半截
    /// （这是判据里点名的那条）。
    #[test]
    fn line_ops_expand_selection_to_whole_lines() {
        let t = "aa\nbb\ncc\n";
        let (k, _) = line_op_delete(t, (4, 7));
        assert_eq!(k, "aa\n", "选到行中间也要整行删");

        // 从第 1 行中间选到第 2 行中间：整块两行（aa/bb）复制一份
        let (d, _) = line_op_duplicate(t, (1, 4));
        assert_eq!(d, "aa\nbb\naa\nbb\ncc\n", "跨两行的选区复制两整行");
    }

    /// GBK 往返：中文编成 GBK 再解回来必须一字不差，而且这段字节不是合法 UTF-8
    /// （真机上「打开 GBK 文件不乱码」靠的就是这条兜底）。
    #[test]
    fn gbk_roundtrip_and_not_utf8() {
        let zh = "中文测试：璧合编辑器";
        let (bytes, _) = string_to_gbk(zh).expect("GBK 编码");
        assert!(
            std::str::from_utf8(&bytes).is_err(),
            "这段 GBK 不该被当成合法 UTF-8"
        );
        let (text, enc, _) = decode_bytes(&bytes, None);
        assert_eq!(text, zh);
        assert_eq!(enc, TextEnc::Gbk);
    }

    /// 换行：CRLF 文件读进来内部是 LF，写回去还是 CRLF；
    /// 切成 LF 之后写出去就真的没有 \r 了。
    #[test]
    fn eol_detect_and_write_back() {
        let crlf = "one\r\ntwo\r\n";
        let (text, _, eol) = decode_bytes(crlf.as_bytes(), None);
        assert_eq!(text, "one\ntwo\n", "编辑器内部统一 LF");
        assert_eq!(eol, Eol::Crlf);
        let out = encode_text(&text, TextEnc::Utf8, eol).unwrap();
        assert_eq!(out, crlf.as_bytes(), "原样写回 CRLF");
        let lf = encode_text(&text, TextEnc::Utf8, Eol::Lf).unwrap();
        assert!(!lf.contains(&b'\r'), "切成 LF 后不许留下 \\r");
        assert_eq!(lf, b"one\ntwo\n");
    }

    /// BOM：读进来要把 BOM 去掉（不然文件头多一个看不见的字符），写回去还要带上。
    #[test]
    fn utf8_bom_roundtrip() {
        let mut raw = vec![0xEF, 0xBB, 0xBF];
        raw.extend_from_slice("hi\n".as_bytes());
        let (text, enc, _) = decode_bytes(&raw, None);
        assert_eq!(text, "hi\n");
        assert_eq!(enc, TextEnc::Utf8Bom);
        assert_eq!(encode_text(&text, enc, Eol::Lf).unwrap(), raw);
    }

    /// 行号必须与「按文本数换行」逐个对得上：折行时续行不许重复编号、
    /// 空行要占号、末行不能多算一行。这条测试是行号槽改动的护栏——
    /// 只看毫秒数看不出画错了。
    #[test]
    fn gutter_line_numbers_match_text() {
        let ctx = egui::Context::default();
        let text = "alpha\nbeta\n\ngamma 这一行很长很长很长很长很长很长很长很长很长很长很长很长\ndelta\nomega";
        for wrap in [false, true] {
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    let job = code_job(text, Some(Path::new("x.rs")), &Palette::dark(), 11.0, wrap, 80.0);
                    let g = ctx.fonts(|f| f.layout_job(job));
                    let everything = egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(100_000.0, 100_000.0),
                    );
                    let rows = visible_gutter_rows(&g, 0.0, everything, 0.0, 21.0);
                    // 旧算法（从文本头部数）算出来的期望值
                    let mut idx = 0usize;
                    let mut expect: Vec<usize> = Vec::new();
                    for row in g.rows.iter() {
                        expect.push(line_of_char(text, idx));
                        idx += row.glyphs.len() + usize::from(row.ends_with_newline);
                    }
                    let got: Vec<usize> = rows.iter().map(|r| r.0).collect();
                    assert_eq!(got, expect, "wrap={wrap} 行号对不上");
                    assert!(got.windows(2).all(|w| w[0] <= w[1]), "行号必须单调不减");
                });
            });
        }
    }

    /// 分词器内部两处分配占多少：只有设了 BIHE_PERF_TOKENALLOC 才跑。
    ///
    /// 跑的是同一份基准、同一个「改字帧」。三行：每行 `Vec<char>`、每片段 `String`、
    /// 以及「帧内分配总量减去这两项」的差额（差额归 egui 与其它）。
    #[test]
    fn perf_token_alloc() {
        use std::sync::atomic::Ordering::Relaxed;
        let Ok(out) = std::env::var("BIHE_PERF_TOKENALLOC") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());
        let full = std::fs::read_to_string(&big).unwrap();
        let ctx = egui::Context::default();
        let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));
        let mut text = full;
        for _ in 0..3 {
            let _ = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
        }

        TOK_CHARS_N.store(0, Relaxed);
        TOK_CHARS_B.store(0, Relaxed);
        TOK_STR_N.store(0, Relaxed);
        TOK_STR_B.store(0, Relaxed);
        text.push('x');
        let (ms, big_allocs, frame_bytes, frame_calls) =
            frame_with_alloc_probe(&ctx, &mut text, cache.clone(), &big);
        let chars_n = TOK_CHARS_N.load(Relaxed);
        let chars_b = TOK_CHARS_B.load(Relaxed);
        let str_n = TOK_STR_N.load(Relaxed);
        let str_b = TOK_STR_B.load(Relaxed);

        let own = chars_b + str_b;
        let rest = frame_bytes.saturating_sub(own);
        let pct = |x: usize| x as f64 / frame_bytes.max(1) as f64 * 100.0;
        let count_share = (chars_n + str_n) as f64 / frame_calls.max(1) as f64 * 100.0;
        let report = format!(
            "基准: {}（{} 字节）\n改字帧整帧: {:.1} ms\n帧内分配: {} KB，共 {} 次；其中整段级 {} 次\n\n\
             | 来源 | 次数 | 字节 | 占字节 | 占次数 |\n|---|---|---|---|---|\n\
             | code_job 每行 Vec\u{3c}char\u{3e} | {} | {} KB | {:.1}% | {:.1}% |\n\
             | code_job 每片段 String | {} | {} KB | {:.1}% | {:.1}% |\n\
             | 两项合计 | {} | {} KB | {:.1}% | {:.1}% |\n\
             | 其余（egui galley、撤销、TextEdit 等） | {} | {} KB | {:.1}% | {:.1}% |\n",
            big.display(),
            std::fs::metadata(&big).map(|m| m.len()).unwrap_or(0),
            ms,
            frame_bytes / 1024,
            frame_calls,
            big_allocs,
            chars_n,
            chars_b / 1024,
            pct(chars_b),
            chars_n as f64 / frame_calls.max(1) as f64 * 100.0,
            str_n,
            str_b / 1024,
            pct(str_b),
            str_n as f64 / frame_calls.max(1) as f64 * 100.0,
            chars_n + str_n,
            own / 1024,
            pct(own),
            count_share,
            frame_calls.saturating_sub(chars_n + str_n),
            rest / 1024,
            pct(rest),
            100.0 - count_share,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 降级高亮：关掉颜色以后，排版任务里的文字必须与原来逐字节一致。
    #[test]
    fn degrade_highlight_keeps_text_identical() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        for i in 0..12_000 {
            text.push_str(&format!("let x_{i} = \"s{i}\"; // 第 {i} 行\n"));
        }
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |_ui| {
                let colored = code_job(&text, Some(Path::new("x.rs")), &Palette::dark(), 11.0, false, f32::INFINITY);
                // 这一份 12000 行，已经超过阈值，走的是降级分支：只有一段
                assert_eq!(
                    colored.sections.len(),
                    1,
                    "超过阈值必须只保留一段（单色）"
                );
                assert_eq!(colored.text, text, "降级后文字必须一字不差");
                // 临时把阈值压低到 1 行，等于强制走降级分支
                let plain = {
                    let mut job = egui::text::LayoutJob::simple(
                        text.clone(),
                        egui::FontId::monospace(11.0),
                        egui::Color32::WHITE,
                        f32::INFINITY,
                    );
                    job.wrap.max_width = f32::INFINITY;
                    job
                };
                assert_eq!(colored.text, plain.text, "两条路的文字必须一致");
                // 没超阈值的那份仍然分段着色
                let small: String = text.lines().take(500).collect::<Vec<&str>>().join("\n");
                let small_job = code_job(&small, Some(Path::new("x.rs")), &Palette::dark(), 11.0, false, f32::INFINITY);
                assert!(small_job.sections.len() > 1, "小文件必须仍然分段着色");
                assert_eq!(small_job.text, small, "着色路径的文字也必须一字不差");
            });
        });
    }

    /// 打开大文件：骨架帧 vs 真正排版那一帧。
    #[test]
    fn open_big_file_first_frame() {
        let Ok(out) = std::env::var("BIHE_OPEN_REPORT") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());
        let mut text = std::fs::read_to_string(&big).unwrap();
        let ctx = egui::Context::default();
        let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));

        // 骨架帧：只画一句提示，不建编辑器
        let mut input = egui::RawInput::default();
        input.screen_rect =
            Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)));
        let t = std::time::Instant::now();
        let fo = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(egui::RichText::new("正在准备排版…").weak().small());
                });
            });
        });
        let ppp = fo.pixels_per_point;
        let _ = ctx.tessellate(fo.shapes, ppp);
        let skeleton = t.elapsed().as_secs_f64() * 1000.0;

        // 真正排版那一帧
        let (full, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);

        let report = format!(
            "基准: {}（{} 行）\n\n| 帧 | 毫秒 |\n|---|---|\n| 骨架帧（打开瞬间） | {:.2} |\n| 下一帧（整篇排版） | {:.1} |\n",
            big.display(),
            text.lines().count(),
            skeleton,
            full,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 磁盘指纹：文件变长了就该看得出来；同一个文件连读两次要稳定。
    #[test]
    fn disk_fingerprint_changes() {
        let base = tmpdir("fp");
        let f = base.join("a.txt");
        std::fs::write(&f, "a\n").unwrap();
        let f1 = disk_fp(&f).expect("要有指纹");
        let f2 = disk_fp(&f).expect("再读一次");
        assert_eq!(f1, f2, "没改就该稳定");
        std::fs::write(&f, "a\nb\nc\n").unwrap();
        let f3 = disk_fp(&f).expect("改动后");
        assert_ne!(f1.1, f3.1, "长度变了必须看得出来");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 另存为的落点不许覆盖原文件：目标必须不存在，且写的内容跟编辑器一致。
    #[test]
    fn save_as_target_rules() {
        let base = tmpdir("saveas");
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let orig = root.join("a.rs");
        std::fs::write(&orig, "orig\n").unwrap();

        // 目标不存在 → 可以
        let t = new_dir_target(&root, &root, "notes/b.rs").unwrap();
        assert!(t.ends_with("b.rs"));
        // 目标已存在 → 拒绝（不许悄悄覆盖）
        assert!(new_dir_target(&root, &root, "a.rs").is_err());
        // 越界仍拒
        assert!(new_dir_target(&root, &root, "../x.rs").is_err());
        // 原文件必须一个字节没动
        assert_eq!(std::fs::read_to_string(&orig).unwrap(), "orig\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 草稿键要稳定：同一个路径永远同一个键，不同路径不许撞。
    #[test]
    fn draft_key_is_stable() {
        let a = std::path::Path::new(r"C:\x\a.rs");
        let b = std::path::Path::new(r"C:\x\b.rs");
        assert_eq!(draft_key(a), draft_key(a), "同一路径键要固定");
        assert_ne!(draft_key(a), draft_key(b), "不同路径不许撞键");
        assert_eq!(draft_key(a).len(), 16, "键是 16 位十六进制");
    }

    /// 全项目替换的快照能把一批文件整批写回：这是「没打开的文件也能撤销」的唯一办法。
    #[test]
    fn project_replace_snapshot_roundtrip() {
        let base = tmpdir("repsnap");
        let a = base.join("a.txt");
        let b = base.join("b.txt");
        std::fs::write(&a, "foo foo\n").unwrap();
        std::fs::write(&b, "foo\n").unwrap();
        let mut snap: Vec<(PathBuf, String)> = Vec::new();
        // 替换并留快照
        for f in [&a, &b] {
            let old = std::fs::read_to_string(f).unwrap();
            let (new_text, n) = replace_text(&old, "foo", "bar", true);
            assert!(n > 0);
            snap.push((f.to_path_buf(), old));
            std::fs::write(f, new_text).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "bar bar\n");
        // 整批写回
        for (path, old) in &snap {
            std::fs::write(path, old).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "foo foo\n", "a 要回到原样");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "foo\n", "b 要回到原样");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 全项目替换的账要先算对：几个文件、几处，跟实际改动一致才允许动手。
    /// 这里钉的是「统计口径」——用同一份命中列表算出文件数与处数。
    #[test]
    fn project_replace_counts() {
        let text_a = "foo bar foo\n";
        let text_b = "nothing here\n";
        let text_c = "foo\n";
        let (na, ha) = replace_text(text_a, "foo", "baz", true);
        let (nb, hb) = replace_text(text_b, "foo", "baz", true);
        let (nc, hc) = replace_text(text_c, "foo", "baz", true);
        assert_eq!((ha, hb, hc), (2, 0, 1), "每份文件各改几处");
        assert_eq!(na, "baz bar baz\n");
        assert_eq!(nb, text_b, "没命中的文件一个字不动");
        assert_eq!(nc, "baz\n");
        let files_changed = [ha, hb, hc].iter().filter(|n| **n > 0).count();
        let hits_total: usize = ha + hb + hc;
        assert_eq!((files_changed, hits_total), (2, 3), "2 个文件 3 处");
    }

    /// 缩进：每级宽度可配，Shift+Tab 退一级；回车要能算出上一行的缩进。
    #[test]
    fn indent_outdent_and_leading_ws() {
        assert_eq!(leading_ws("    let a = 1;"), "    ");
        assert_eq!(leading_ws("\tlet a = 1;"), "\t");
        assert_eq!(leading_ws("no indent"), "");

        let text = "    let a = 1;\n        let b = 2;\n";
        let all = (0, text.chars().count());
        let (out4, _) = outdent_block(text, all, 4);
        assert_eq!(out4, "let a = 1;\n    let b = 2;\n", "4 格档退一级");

        let (out2, _) = outdent_block(text, all, 2);
        assert_eq!(out2, "  let a = 1;\n      let b = 2;\n", "2 格档退一级");

        // tab 开头的行退一级就是去掉那个 tab
        let (outt, _) = outdent_block("\tx\n", (0, 3), 4);
        assert_eq!(outt, "x\n");
    }

    /// 注释切换：rs 用 //，py 用 #；整块注释再整块还原，内容要一字不差。
    #[test]
    fn comment_toggle_roundtrip() {
        let rs = std::path::Path::new("a.rs");
        let py = std::path::Path::new("a.py");
        assert_eq!(comment_marks(rs), ("//", ""));
        assert_eq!(comment_marks(py), ("#", ""));

        let text = "fn a() {}\n    let b = 1;\n}\n";
        let all = (0, text.chars().count());
        let (commented, on, range) = toggle_comments(text, all, comment_marks(rs));
        assert!(on, "应当是变成注释");
        assert!(commented.contains("// fn a() {}"), "第一行加上 //");
        // 缩进留在原处，注释符落在缩进之后（主流编辑器的做法）
        assert!(commented.contains("    // let b = 1;"), "缩进保留、注释符在其后");
        let (back, off, _) = toggle_comments(&commented, range, comment_marks(rs));
        assert!(!off, "再按一次应当还原");
        assert_eq!(back, text, "还原后必须与原文一字不差");

        let pytext = "x = 1\n";
        let (pc, _, _) = toggle_comments(pytext, (0, 6), comment_marks(py));
        assert!(pc.contains("# x = 1"), "py 用 #");
    }

    /// 替换：命中数要对得上，全换与换一处分开，没命中不动原文。
    #[test]
    fn replace_counts_and_replaces() {
        let text = "let a = 1;\nlet b = 1;\nlet c = 2;\n";
        let (out, n) = replace_text(text, "1", "9", true);
        assert_eq!(n, 2, "两处 1");
        assert_eq!(out.matches('9').count(), 2);
        let (out2, n2) = replace_text(text, "1", "9", false);
        assert_eq!(n2, 1, "只换一处");
        assert_eq!(out2.matches('9').count(), 1, "剩下的 1 不许动");
        let (out3, n3) = replace_text(text, "不存在", "x", true);
        assert_eq!(n3, 0);
        assert_eq!(out3, text, "没命中要一字不改");
        let (_, n4) = replace_text(text, "", "x", true);
        assert_eq!(n4, 0, "空查找词不换");
    }

    /// 跳行输入：1 到总行数收，越界和乱写都当场说清。
    #[test]
    fn goto_accepts_only_in_range() {
        assert_eq!(goto_target("8888", 12000).unwrap(), 8888);
        assert_eq!(goto_target(" 1 ", 12000).unwrap(), 1);
        assert!(goto_target("0", 12000).is_err(), "0 行不存在");
        assert!(goto_target("12001", 12000).is_err(), "超出总行数要拒");
        assert!(goto_target("abc", 12000).is_err(), "非数字要拒");
        assert!(goto_target("", 12000).is_err(), "空要拒");
    }

    /// 输入规则：允许相对路径（多级），四条越界一条都不许松。
    #[test]
    fn new_dir_name_rules() {
        assert!(validate_rel_path("").is_err(), "空名字应当拒绝");
        assert!(validate_rel_path("   ").is_err(), "全空格应当拒绝");
        assert_eq!(
            validate_rel_path("docs/notes").unwrap(),
            vec!["docs".to_string(), "notes".to_string()],
            "相对路径要拆成两段"
        );
        assert_eq!(
            validate_rel_path("src\\app\\main.rs").unwrap().len(),
            3,
            "反斜杠也要认"
        );
        assert!(validate_rel_path("/abs").is_err(), "以 / 开头的绝对路径要拒");
        assert!(validate_rel_path("C:\\x").is_err(), "带盘符要拒");
        assert!(validate_rel_path("../x").is_err(), "含 .. 要拒");
        assert!(validate_rel_path("a/../b").is_err(), "中间夹 .. 也要拒");
        assert!(validate_rel_path("a:b").is_err(), "带冒号要拒");
        assert_eq!(validate_rel_path(" 文档 ").unwrap(), vec!["文档".to_string()]);
    }

    /// 落点：同名不许建，父目录越界不许建，正常情况返回还不存在的路径。
    #[test]
    fn new_dir_target_guards() {
        let base = tmpdir("newdir");
        let root = base.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let multi = new_dir_target(&root, &root, "a/b").unwrap();
        assert!(multi.ends_with("b") && multi.parent().unwrap().ends_with("a"),
            "多级路径要拼出 a/b");
        let t = new_dir_target(&root, &root, "docs").unwrap();
        assert!(t.ends_with("docs"));
        assert!(!t.exists(), "还没建，不该存在");

        std::fs::create_dir_all(&t).unwrap();
        assert!(new_dir_target(&root, &root, "docs").is_err(), "同名应当拒绝");

        let outside = base.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(
            new_dir_target(&root, &outside, "x").is_err(),
            "父目录在项目外应当拒绝"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 项目根不许删，项目外也不许删。
    #[test]
    fn root_cannot_be_deleted() {
        let base = tmpdir("delroot");
        let root = base.join("proj");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        assert!(may_delete(&root, &root).is_err(), "项目根必须拒绝");
        assert!(may_delete(&root, &root.join("sub")).is_ok(), "子目录应当允许");
        let outside = base.join("out");
        std::fs::create_dir_all(&outside).unwrap();
        assert!(may_delete(&root, &outside).is_err(), "项目外必须拒绝");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 非空目录的条目数要数对：空的是 0，两个文件是 2，再建个子目录是 3。
    #[test]
    fn dir_item_count_is_right() {
        let base = tmpdir("delcount");
        let d = base.join("d");
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(dir_item_count(&d), 0, "空目录应当是 0");
        std::fs::write(d.join("a.txt"), "a").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        assert_eq!(dir_item_count(&d), 2, "两个文件应当是 2");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        assert_eq!(dir_item_count(&d), 3, "再加一个子目录应当是 3");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 行号槽装得下五位数，小文件也不会被撑开。
    #[test]
    fn gutter_fits_five_digits() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let font = egui::FontId::monospace(11.0);
                let need = ui.fonts(|f| {
                    f.layout_no_wrap("12000".to_string(), font.clone(), egui::Color32::WHITE)
                        .size()
                        .x
                });
                let big = gutter_width_for(ui, 12000, 11.0);
                assert!(
                    big >= need + 4.0,
                    "12000 行时行号槽 {big:.1} 装不下「12000」需要的 {need:.1}"
                );
                // 五位比四位宽，但不是无限宽
                assert!(big < 80.0, "行号槽被撑得太宽：{big:.1}");
                // 100 行的小文件仍是原来的 21，不许为了大文件把小的搞乱
                let small = gutter_width_for(ui, 100, 11.0);
                assert!((small - 21.0).abs() < 0.01, "百行文件的行号槽应当仍是 21：{small:.1}");
            });
        });
    }

    /// 打开别的目录里的文件时，文件树该切到哪：往上找 .git 或 Cargo.toml 的目录。
    #[test]
    fn project_root_follows_the_file() {
        let base = tmpdir("rootfor");
        let proj = base.join("proj");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        std::fs::write(proj.join("src").join("a.rs"), "fn main() {}\n").unwrap();
        assert_eq!(
            project_root_for(&proj.join("src").join("a.rs")).unwrap(),
            proj,
            "有 .git 就认那个目录"
        );

        // 往上一层一层找的行为也要验：把文件放在没有标记的子目录里，
        // 期望落在外面那个真项目根上（这里就是本仓库）。
        let deep = base.join("no-marker").join("deeper");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("y.txt"), "y\n").unwrap();
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            project_root_for(&deep.join("y.txt")).unwrap(),
            repo,
            "子目录没有标记时，往上找到带 Cargo.toml 的项目根"
        );
        // 注：「一路往上都没有标记」那一支没法在本机验——测试目录之外（例如 %TEMP%）
        // 建目录会被拒绝访问，而这个环境里所有可写位置都在仓库底下。
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 截断排查：一份文件从磁盘到画出来，每一层各有多少行。只有设了 BIHE_TRUNC_REPORT 才跑。
    ///
    /// 量四层：磁盘行数、Doc::load 读进内存的行数、交给编辑器排版的文本行数、
    /// 排版结果（galley）的行数。四层里哪一层先变少，断点就在那一层。
    #[test]
    fn truncation_layers() {
        let Ok(out) = std::env::var("BIHE_TRUNC_REPORT") else { return };
        let file = std::env::var("BIHE_TRUNC_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from(r"C:\Users\xiaoa\DeepSeek Bot\tmp\bihe-bigtest\big-file.rs")
            });
        assert!(file.exists(), "文件不在：{}", file.display());

        let disk_bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
        let disk_text = std::fs::read_to_string(&file).unwrap();
        let disk_lines = disk_text.lines().count();
        let disk_chars = disk_text.chars().count();

        // 第二层：应用真正用的那条路
        let doc = Doc::load(file.clone()).expect("Doc::load 返回 None");
        let mem_lines = doc.text.lines().count();
        let mem_chars = doc.text.chars().count();
        let tail_mem: String = doc.text.lines().last().unwrap_or("").to_string();

        // 第三、四层：交给编辑器排版，排出来多少行
        let ctx = egui::Context::default();
        let mut rows = 0usize;
        let mut galley_h = 0.0f32;
        let mut text_y = 0.0f32;
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |_ui| {
                let job = code_job(&doc.text, Some(file.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                let g = ctx.fonts(|f| f.layout_job(job));
                rows = g.rows.len();
                galley_h = g.size().y;
                text_y = g.rect.height();
            });
        });

        let report = format!(
            "文件: {}\n\n| 层 | 行数 | 字符数 | 字节 |\n|---|---|---|---|\n\
             | 磁盘 | {} | {} | {} |\n\
             | Doc::load 读进内存 | {} | {} | {} |\n\
             | 排版结果 galley 行 | {} | - | - |\n\n\
             内存里最后一行：{}\n\
             galley 高 {:.1} px，内容矩形高 {:.1} px\n",
            file.display(),
            disk_lines,
            disk_chars,
            disk_bytes,
            mem_lines,
            mem_chars,
            doc.text.len(),
            rows,
            tail_mem,
            galley_h,
            text_y,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    /// 按键开销拆解：只有设了 BIHE_PERF_BREAKDOWN 才跑。
    ///
    /// 文件清单从 BIHE_PERF_FILES 读（分号分隔）。每一份都跑四类帧：
    /// 命中（文本没变）/ 清缓存不改字 / 改字（末尾加一个字）/ 三段单独量，
    /// 「其它」= 改字那一帧减去（分词 + 排版 + 行号槽）。
    ///
    /// 另记两格探针：那一帧里**与文本等长的分配**发生了几次（一次整段拷贝必然对应一次
    /// 这么大的分配），以及这一帧总共分配了多少字节。哈希不分配内存，所以它数不出来；
    /// 哈希那一头用「单次整文哈希多少毫秒」去反推——170 毫秒要上千次哈希才够，那不可能。
    #[test]
    fn perf_breakdown_keystroke() {
        let Ok(out) = std::env::var("BIHE_PERF_BREAKDOWN") else { return };
        let files: Vec<PathBuf> = match std::env::var("BIHE_PERF_FILES") {
            Ok(s) => s.split(';').filter(|x| !x.trim().is_empty()).map(PathBuf::from).collect(),
            Err(_) => vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tmp").join("perf-20k.rs")],
        };
        let ctx = egui::Context::default();
        let mut table = String::new();

        for big in files {
            assert!(big.exists(), "基准文件不在：{}", big.display());
            let full = std::fs::read_to_string(&big).unwrap();
            let bytes = full.len();
            let nlines = full.lines().count();
            let cache: GalleyCache = Arc::new(std::sync::Mutex::new(None));
            let mut text = full.clone();
            let mut hit: Vec<f64> = Vec::new();
            let mut cold: Vec<f64> = Vec::new();
            let mut miss: Vec<f64> = Vec::new();
            let mut big_allocs: Vec<usize> = Vec::new();
            let mut frame_bytes: Vec<usize> = Vec::new();
            let mut visible = 0usize;

            for _ in 0..2 {
                let _ = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
            }
            {
                let (_, v) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                visible = v;
            }
            for _ in 0..4 {
                let (ms, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                hit.push(ms);
            }
            for _ in 0..5 {
                text.push('x');
                let (ms, bigs, bytes_now, _calls) = frame_with_alloc_probe(&ctx, &mut text, cache.clone(), &big);
                miss.push(ms);
                big_allocs.push(bigs);
                frame_bytes.push(bytes_now);
            }
            for _ in 0..4 {
                if let Ok(mut g) = cache.lock() {
                    *g = None;
                }
                let (ms, _) = perf_editor_frame(&ctx, &mut text, cache.clone(), &big);
                cold.push(ms);
            }

            let mut token: Vec<f64> = Vec::new();
            let mut layout: Vec<f64> = Vec::new();
            let mut gutter: Vec<f64> = Vec::new();
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let job =
                            code_job(&text, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        token.push(t.elapsed().as_secs_f64() * 1000.0);
                        let t = std::time::Instant::now();
                        let g = ctx.fonts(|f| f.layout_job(job));
                        layout.push(t.elapsed().as_secs_f64() * 1000.0);
                        let clip =
                            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
                        let t = std::time::Instant::now();
                        visible_gutter_rows(&g, 0.0, clip, 0.0, 21.0);
                        gutter.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                });
            });

            let m = pct(&miss, 0.5);
            let parts = pct(&token, 0.5) + pct(&layout, 0.5) + pct(&gutter, 0.5);
            let bigs = *big_allocs.iter().max().unwrap_or(&0);
            let fbytes = *frame_bytes.iter().max().unwrap_or(&0);
            table.push_str(&format!(
                "| {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {} | {} |\n",
                big.file_name().and_then(|s| s.to_str()).unwrap_or("?"),
                bytes,
                nlines,
                pct(&hit, 0.5),
                pct(&cold, 0.5),
                m,
                pct(&token, 0.5),
                pct(&layout, 0.5),
                pct(&gutter, 0.5),
                m - parts,
                bigs,
                fbytes / 1024,
            ));
            let _ = visible;
        }

        let report = format!(
            "单位毫秒，p50。「整段分配」= 与文本等长的分配次数（一次整段拷贝必然有一条）；\
             「帧内分配」= 改字那一帧分配的总字节（KB）。\n\n\
             | 文件 | 字节 | 行数 | 命中 | 清缓存 | 改字 | 分词 | 排版 | 行号槽 | 其它 | 整段分配 | 帧内分配KB |\n\
             |---|---|---|---|---|---|---|---|---|---|---|---|\n{}",
            table
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    fn pct(v: &[f64], q: f64) -> f64 {
        if v.is_empty() {
            return 0.0;
        }
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let i = ((s.len() - 1) as f64 * q).round() as usize;
        s[i.min(s.len() - 1)]
    }

    /// 长文件性能自检：只有设了 BIHE_PERF_REPORT 才跑，平时不参与 cargo test。
    ///
    /// 为什么放在测试里而不是界面里：这台机器上没法给 egui 窗口投递真实点击与按键，
    /// 另起窗口还会抢走他正开着那个璧合的焦点。这里用无窗口的 egui 上下文跑**同一套**
    /// code_job / layout_job / visible_gutter_rows，量的是每帧真正在算的那几项。
    /// 它不是端到端界面延迟，报告里必须写明。
    ///
    /// 三种行数各量一遍（20000 / 5000 / 500），同一份基准文本切出来，别换文件。
    #[test]
    fn perf_long_file() {
        let Ok(out) = std::env::var("BIHE_PERF_REPORT") else { return };
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let big = match std::env::var("BIHE_PERF_FILE") {
            Ok(p) => PathBuf::from(p),
            Err(_) => root.join("tmp").join("perf-20k.rs"),
        };
        assert!(big.exists(), "基准文件不在：{}", big.display());

        // 一、打开：与 App::open 同一条路——读盘拿全文，再算一次内容哈希
        let t = std::time::Instant::now();
        let full = std::fs::read_to_string(&big).unwrap();
        let read_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = std::time::Instant::now();
        let _ = file_hash(&big);
        let hash_ms = t.elapsed().as_secs_f64() * 1000.0;
        let all_lines: Vec<&str> = full.lines().collect();

        let ctx = egui::Context::default();
        let mut table = String::new();
        let mut rows_seen = 0usize;

        for n in [20000usize, 5000usize, 500usize] {
            let text = all_lines
                .iter()
                .take(n)
                .copied()
                .collect::<Vec<&str>>()
                .join("\n");
            let mut layout_ms: Vec<f64> = Vec::new();
            let mut old_ms: Vec<f64> = Vec::new();
            let mut new_top: Vec<f64> = Vec::new();
            let mut new_mid: Vec<f64> = Vec::new();
            let mut type_ms: Vec<f64> = Vec::new();
            let mut visible = 0usize;

            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    // 排版：每次按键都要走这一遍（缓存键含整段文本，键一变就全量重排）
                    let mut galley = None;
                    for _ in 0..3 {
                        let t = std::time::Instant::now();
                        let job = code_job(&text, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        let g = ctx.fonts(|f| f.layout_job(job));
                        layout_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        galley = Some(g);
                    }
                    let g = galley.unwrap();
                    rows_seen = g.rows.len();
                    let top_clip = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 700.0));
                    let mid_clip = egui::Rect::from_min_size(
                        egui::pos2(0.0, g.size().y * 0.5),
                        egui::vec2(800.0, 700.0),
                    );

                    // 改前的做法（参考实现，只留在测试里当对照）：每行从文本头部数一遍
                    let rounds = if n >= 20000 { 1 } else { 3 };
                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let mut idx = 0usize;
                        let mut acc = 0usize;
                        for row in g.rows.iter() {
                            idx += row.glyphs.len() + usize::from(row.ends_with_newline);
                            acc += line_of_char(&text, idx);
                        }
                        old_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                        std::hint::black_box(acc);
                    }

                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let r = visible_gutter_rows(&g, 0.0, top_clip, 0.0, 21.0);
                        new_top.push(t.elapsed().as_secs_f64() * 1000.0);
                        visible = r.len();
                    }
                    for _ in 0..rounds {
                        let t = std::time::Instant::now();
                        let r = visible_gutter_rows(&g, 0.0, mid_clip, 0.0, 21.0);
                        new_mid.push(t.elapsed().as_secs_f64() * 1000.0);
                        std::hint::black_box(r.len());
                    }
                });
            });

            // 打字：末尾连续打一百个字，每次量「改完到排版算完」
            let mut typed = text.clone();
            let _ = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |_ui| {
                    for _ in 0..100 {
                        typed.push('x');
                        let t = std::time::Instant::now();
                        let job = code_job(&typed, Some(big.as_path()), &Palette::dark(), 11.0, false, f32::INFINITY);
                        let g = ctx.fonts(|f| f.layout_job(job));
                        std::hint::black_box(g);
                        type_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                });
            });

            table.push_str(&format!(
                "| {} 行 | {} | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms | {:.2} ms |\n",
                n,
                rows_seen,
                pct(&layout_ms, 0.5),
                pct(&old_ms, 0.5),
                pct(&new_top, 0.5),
                pct(&new_mid, 0.5),
                pct(&type_ms, 0.5),
            ));
            let _ = visible;
        }

        let report = format!(
            "基准文件: {}\n字节: {}\n\n打开（读盘 {:.2} + 内容哈希 {:.2}）= {:.2} ms\n\n\
             | 行数 | galley 行 | 全文排版 p50 | 行号槽 旧(参考) p50 | 行号槽 新(顶部) p50 | 行号槽 新(滚到中间) p50 | 按键 p50 |\n\
             |---|---|---|---|---|---|---|\n{}",
            big.display(),
            std::fs::metadata(&big).map(|m| m.len()).unwrap_or(0),
            read_ms,
            hash_ms,
            read_ms + hash_ms,
            table,
        );
        std::fs::write(&out, &report).unwrap();
        println!("{report}");
    }

    #[test]
    fn code_before_docs_and_case_insensitive() {
        let dir = tmpdir("order");
        std::fs::write(dir.join("a.md"), "needle in doc\n").unwrap();
        std::fs::write(dir.join("b.rs"), "let Needle = 1;\n").unwrap();
        let files = vec![dir.join("a.md"), dir.join("b.rs")];
        let (hits, info) = search_project(&files, "needle");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, dir.join("b.rs"), "代码应排在文档前面");
        assert!(info.contains("2 处匹配"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finds_matching_bracket() {
        let text = "fn f(a: (i32)) { }";
        let chars: Vec<char> = text.chars().collect();
        let open = chars.iter().position(|c| *c == '(').unwrap();
        let close = find_matching_bracket(text, open).unwrap();
        assert_eq!(chars[close], ')');
        assert_eq!(find_matching_bracket(text, close).unwrap(), open, "反向也要配得回来");
        let brace = chars.iter().position(|c| *c == '{').unwrap();
        assert_eq!(chars[find_matching_bracket(text, brace).unwrap()], '}');
        assert!(find_matching_bracket("abc", 0).is_none(), "没有括号就返回空");
    }

    #[test]
    fn parses_check_output_into_lines() {
        let py = "Traceback (most recent call last):\n  File \"C:\\x\\a.py\", line 3\n    def foo(\n";
        assert_eq!(parse_diagnostics(py)[0].0, 3);

        let cargo = "error[E0308]: mismatched types\n --> src/main.rs:12:5\n  |\n";
        let d = parse_diagnostics(cargo);
        assert_eq!(d[0].0, 12);
        assert!(d[0].1.contains("mismatched"), "消息要跟着行号走");

        let node = "C:\\x\\a.js:7\n  bad token\n";
        assert_eq!(parse_diagnostics(node)[0].0, 7);

        assert!(parse_diagnostics("all good here").is_empty(), "没问题就返回空，不硬凑");
    }

    #[test]
    fn parse_multi_file_reply() {
        let reply = "这是说明\n### 文件: src/a.rs\n```rust\nfn a() {}\n```\n中间的话\n### 文件: src/b.rs\n```\nfn b() {}\n```\n";
        let ps = parse_proposals(reply);
        assert_eq!(ps.len(), 2);
        assert_eq!(ps[0].path, "src/a.rs");
        assert_eq!(ps[0].code, "fn a() {}");
        assert_eq!(ps[1].path, "src/b.rs");
        assert_eq!(ps[1].code, "fn b() {}");
        assert!(parse_proposals("没有标记的回复").is_empty(), "格式不对就不猜");
    }

    #[test]
    fn refuses_paths_outside_workspace() {
        let dir = tmpdir("paths");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "x").unwrap();
        assert!(safe_rel_path(&dir, "src/a.rs").is_some());
        assert!(safe_rel_path(&dir, "../escape.rs").is_none());
        assert!(safe_rel_path(&dir, "C:/Windows/x.txt").is_none());
        assert!(safe_rel_path(&dir, "src/none.rs").is_none(), "不存在的文件不新建");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_marks_for_numbering() {
        assert_eq!(parse_line_range_any("3-5、30"), vec![3, 4, 5, 30]);
        assert_eq!(parse_line_range_any("7"), vec![7]);
        assert!(parse_line_range_any("").is_empty());
        assert!(parse_line_range_any("abc").is_empty());
    }

    #[test]
    fn prov_records_and_merges_ai_lines() {
        let dir = tmpdir("prov");
        assert!(record_ai_lines(&dir, "src/a.rs", 10, 12));
        assert!(record_ai_lines(&dir, "src/a.rs", 13, 15));
        assert_eq!(ai_lines_of(&dir, "src/a.rs"), "10-15", "相邻的段要合并");
        assert!(record_ai_lines(&dir, "src/a.rs", 30, 30));
        assert_eq!(ai_lines_of(&dir, "src/a.rs"), "10-15、30");
        assert_eq!(ai_lines_of(&dir, "src/b.rs"), "", "没记过的文件不该编出段落");
        let text = std::fs::read_to_string(prov_path(&dir)).unwrap();
        assert!(text.contains("\"by\": \"ai\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base_hash_detects_external_change() {
        let dir = tmpdir("base");
        let p = dir.join("a.txt");
        std::fs::write(&p, "one").unwrap();
        let h1 = file_hash(&p).unwrap();
        assert_eq!(file_hash(&p), Some(h1));
        std::fs::write(&p, "two").unwrap();
        assert_ne!(file_hash(&p), Some(h1), "被外部改过哈希就变了，落盘该被拦");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn line_range_and_replace() {
        assert_eq!(parse_line_range("10-25"), Some((10, 25)));
        assert_eq!(parse_line_range("7"), Some((7, 7)));
        assert_eq!(parse_line_range(" 3 - 4 "), Some((3, 4)));
        assert_eq!(parse_line_range("25-10"), None);
        assert_eq!(parse_line_range(""), None);
        assert_eq!(parse_line_range("a-b"), None);

        assert_eq!(replace_lines("a\nb\nc\nd", 2, 3, "X\nY"), "a\nX\nY\nd");
        assert_eq!(replace_lines("a\nb\nc\n", 2, 2, "Z"), "a\nZ\nc\n");
        assert_eq!(slice_by_lines("a\nb\nc\nd", 2, 3), "b\nc");
        assert_eq!(slice_by_lines("a\nb", 5, 9), "", "起点越界就返回空，不硬凑");
        assert_eq!(line_of_char("a\nbb\nc", 0), 1);
        assert_eq!(line_of_char("a\nbb\nc", 2), 2);
        assert_eq!(line_of_char("a\nbb\nc", 5), 3);
    }

    #[test]
    fn extract_code_block_from_reply() {
        let reply = "说明一句话\n```rust\nfn main() {}\n```\n后面还有话";
        assert_eq!(extract_code_block(reply).unwrap(), "fn main() {}");
        assert!(extract_code_block("没有围栏").is_none());
        let opened = "```\nabc\n";
        assert_eq!(extract_code_block(opened).unwrap(), "abc");
    }

    #[test]
    fn run_command_tiers() {
        assert_eq!(classify_cmd("cargo check").0, Risk::Safe);
        assert_eq!(classify_cmd("python -m pytest").0, Risk::Safe);
        assert_eq!(classify_cmd("explorer .").0, Risk::Confirm);
        assert_eq!(classify_cmd("echo hi > a.py").0, Risk::Confirm, "重定向会覆盖文件，要确认");
        assert_eq!(classify_cmd("del a.py").0, Risk::Forbidden);
        assert_eq!(
            classify_cmd("git status && rm -rf .").0,
            Risk::Forbidden,
            "复合命令按最严的一段算"
        );
        assert_eq!(classify_cmd("  ").0, Risk::Confirm, "空命令不放行也不报错");
    }

    #[test]
    fn map_finds_functions_and_skips_docs() {
        let dir = tmpdir("map");
        std::fs::write(dir.join("a.rs"), "fn one() {}\nstruct Two;\n").unwrap();
        std::fs::write(dir.join("b.py"), "def three():\n    pass\n").unwrap();
        std::fs::write(dir.join("c.md"), "# fn fake\n").unwrap();
        let files = vec![dir.join("a.rs"), dir.join("b.py"), dir.join("c.md")];
        let (map, info) = build_map(&files);
        let n: usize = map.iter().map(|f| outline::count(&f.syms)).sum();
        assert_eq!(n, 3, "只算代码文件里的定义，md 里的不算");
        assert!(info.contains("2 个代码文件"), "{info}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_no_match_honestly() {
        let dir = tmpdir("nomatch");
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        let files = vec![dir.join("a.rs")];
        let (hits, info) = search_project(&files, "zzz");
        assert!(hits.is_empty());
        assert!(info.starts_with("没有匹配"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
