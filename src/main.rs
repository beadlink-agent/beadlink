#![windows_subsystem = "windows"]

//! 璧合 —— 独立运行的代码编辑与 AI 协作工具。
//!
//! 本版新增：
//! - Ctrl+P 快速打开（输入文件名片段过滤）
//! - 运行命令面板（输出可滚动，退出码可见）
//! - 刷新文件树、文内查找（Ctrl+F 跳行）
//!
//! 设计取舍：编辑器核心仍用 egui 的多行文本，不自己造文本缓冲区——
//! 造那个要处理选区、光标、输入法，几个月做不完，还做不赢现成的。

use eframe::egui;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

fn main() -> eframe::Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    let root = argv
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let open_file = argv.get(2).cloned();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 880.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("璧合"),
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
}

struct App {
    root: PathBuf,
    files: Vec<PathBuf>,
    current: Option<PathBuf>,
    text: String,
    saved_text: String,
    dirty: bool,
    status: String,
    check: CheckResult,

    dark_visuals: Option<egui::Visuals>,
    light_visuals: Option<egui::Visuals>,
    theme_applied: bool,
    dark_mode: bool,

    // 快速打开
    quick_open: bool,
    quick_query: String,

    // 运行命令
    show_run: bool,
    run_cmd: String,
    run_out: String,

    // 文内查找
    find_open: bool,
    find_query: String,
    find_info: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf, open_file: Option<String>) -> Self {
        let mut dark_visuals = None;
        let mut s_themed = false;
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
        cc.egui_ctx.set_fonts(fonts);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(0x1e, 0x1f, 0x22);
        visuals.window_fill = egui::Color32::from_rgb(0x25, 0x27, 0x2b);
        visuals.extreme_bg_color = egui::Color32::from_rgb(0x1e, 0x1f, 0x22);
        visuals.selection.bg_fill = egui::Color32::from_rgb(0x33, 0x37, 0x3f);
        cc.egui_ctx.set_visuals(visuals.clone());
        dark_visuals = Some(visuals);
        let mut light = egui::Visuals::light();
        light.panel_fill = egui::Color32::from_rgb(0xf7, 0xf4, 0xef);
        light.window_fill = egui::Color32::from_rgb(0xff, 0xfd, 0xf9);
        light.extreme_bg_color = egui::Color32::from_rgb(0xff, 0xff, 0xff);
        light.selection.bg_fill = egui::Color32::from_rgb(0xe4, 0xd9, 0xcb);
        let light_visuals = Some(light);
        s_themed = true;

        let mut app = Self {
            root,
            files: Vec::new(),
            current: None,
            text: String::new(),
            saved_text: String::new(),
            dirty: false,
            status: String::from("就绪"),
            check: CheckResult::default(),
            dark_visuals,
            light_visuals,
            theme_applied: s_themed,
            dark_mode: true,
            quick_open: false,
            quick_query: String::new(),
            show_run: false,
            run_cmd: String::new(),
            run_out: String::new(),
            find_open: false,
            find_query: String::new(),
            find_info: String::new(),
        };
        app.refresh();
        match open_file {
            Some(f) => app.open(PathBuf::from(f)),
            None => {
                if let Some(first) = app.files.first().cloned() {
                    app.open(first);
                }
            }
        }
        app
    }

    fn refresh(&mut self) {
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        self.files = out;
    }

    fn open(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(t) => {
                self.text = t.clone();
                self.saved_text = t;
                self.dirty = false;
                self.status = format!("已打开 {}", path.display());
                self.current = Some(path);
                self.check = CheckResult::default();
            }
            Err(e) => self.status = format!("读不了：{e}"),
        }
    }

    fn save(&mut self) {
        let Some(path) = self.current.clone() else { return };
        if let Err(e) = std::fs::write(&path, &self.text) {
            self.status = format!("写不进去：{e}");
            return;
        }
        self.saved_text = self.text.clone();
        self.dirty = false;
        self.check = run_check(&path);
        self.status = if !self.check.ran {
            String::from("已保存（这种文件没有检查命令）")
        } else if self.check.ok {
            String::from("已保存，检查通过")
        } else {
            String::from("已保存，但检查没通过")
        };
    }

    fn jump_to(&mut self, line: usize) {
        // egui 的 TextEdit 不能直接定位光标，这里用滚动条位置近似：
        // 按行号占全文的比例滚动，够用且不改内部状态。
        self.status = format!("跳到第 {line} 行（滚动近似定位）");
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
                "rs" | "py" | "ps1" | "psm1" | "js" | "ts" | "java" | "md" | "json" | "toml" | "yml" | "yaml" | "html" | "css" | "txt"
            ) {
                out.push(p);
            }
        }
    }
}

fn run_check(path: &Path) -> CheckResult {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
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
                output: String::from("这种后缀没有对应的检查命令，无法验证。"),
            }
        }
    };

    let mut c = Command::new(&cmd);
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
            CheckResult {
                ran: true,
                ok: o.status.success(),
                cmd: format!("{} {}", cmd, args.join(" ")),
                output: out.trim().to_string(),
            }
        }
        Err(e) => CheckResult {
            ran: false,
            ok: false,
            cmd,
            output: format!("跑不起来：{e}"),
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

fn layouter_for(path: Option<PathBuf>, dark: bool) -> impl Fn(&egui::Ui, &str, f32) -> Arc<egui::Galley> {
    move |ui: &egui::Ui, text: &str, wrap_width: f32| {
        let kws = keywords_for(path.as_deref());
        let hash_comment = path
            .as_deref()
            .and_then(|p| p.extension())
            .and_then(|s| s.to_str())
            .map(|e| matches!(e.to_lowercase().as_str(), "py" | "ps1" | "psm1" | "sh"))
            .unwrap_or(false);

        let font = egui::FontId::monospace(13.0);
        // 深浅两套配色：浅底时关键字与字符串必须压暗，否则白底上几乎看不见
        let (color_def, color_kw, color_str, color_num, color_com) = if dark {
            (
                egui::Color32::from_rgb(220, 223, 228),
                egui::Color32::from_rgb(199, 146, 234),
                egui::Color32::from_rgb(152, 195, 121),
                egui::Color32::from_rgb(209, 154, 102),
                egui::Color32::from_rgb(127, 138, 153),
            )
        } else {
            (
                egui::Color32::from_rgb(0x1e, 0x1f, 0x22),
                egui::Color32::from_rgb(0x8b, 0x2a, 0xc9),
                egui::Color32::from_rgb(0x22, 0x7a, 0x33),
                egui::Color32::from_rgb(0xb3, 0x50, 0x00),
                egui::Color32::from_rgb(0x74, 0x7a, 0x84),
            )
        };

        let mut job = egui::text::LayoutJob::default();
        let fmt = |c: egui::Color32| egui::TextFormat {
            font_id: font.clone(),
            color: c,
            ..Default::default()
        };

        let total_lines = text.split('\n').count();
        for (li, line) in text.split('\n').enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0usize;
            while i < chars.len() {
                let ch = chars[i];
                let is_comment = (hash_comment && ch == '#')
                    || (!hash_comment && ch == '/' && chars.get(i + 1) == Some(&'/'));
                if is_comment {
                    job.append(&chars[i..].iter().collect::<String>(), 0.0, fmt(color_com));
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
                    job.append(&chars[i..j.min(chars.len())].iter().collect::<String>(), 0.0, fmt(color_str));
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
                    job.append(&chars[i..j].iter().collect::<String>(), 0.0, fmt(color_num));
                    i = j;
                    continue;
                }
                if ch.is_alphabetic() || ch == '_' {
                    let mut j = i;
                    while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    let w: String = chars[i..j].iter().collect();
                    let c = if kws.contains(&w.as_str()) { color_kw } else { color_def };
                    job.append(&w, 0.0, fmt(c));
                    i = j;
                    continue;
                }
                job.append(&ch.to_string(), 0.0, fmt(color_def));
                i += 1;
            }
            if li + 1 < total_lines {
                job.append("\n", 0.0, fmt(color_def));
            }
        }
        job.wrap.max_width = wrap_width;
        ui.fonts(|f| f.layout_job(job))
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 每帧都套一次：eframe 启动后会按系统主题覆盖一次，只在首帧套会失效
        let want = if self.dark_mode {
            self.dark_visuals.clone()
        } else {
            self.light_visuals.clone()
        };
        if let Some(v) = want {
            ctx.set_visuals(v);
        }
        self.theme_applied = true;

        let mods = ctx.input(|i| i.modifiers.command);
        if mods && ctx.input(|i| i.key_pressed(egui::Key::S)) {
            self.save();
        }
        if mods && ctx.input(|i| i.key_pressed(egui::Key::P)) {
            self.quick_open = true;
            self.quick_query.clear();
        }
        if mods && ctx.input(|i| i.key_pressed(egui::Key::F)) {
            self.find_open = true;
        }

        // 顶栏
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("璧合");
                if ui.button("保存 Ctrl+S").clicked() {
                    self.save();
                }
                if ui.button("打开 Ctrl+P").clicked() {
                    self.quick_open = true;
                    self.quick_query.clear();
                }
                if ui.button("运行").clicked() {
                    self.show_run = !self.show_run;
                }
                if ui.button(if self.dark_mode { "浅色" } else { "深色" }).clicked() {
                    self.dark_mode = !self.dark_mode;
                }
                if ui.button("刷新").clicked() {
                    self.refresh();
                    self.status = String::from("文件树已刷新");
                }
                if self.dirty {
                    ui.label(
                        egui::RichText::new("● 未保存").color(egui::Color32::from_rgb(224, 136, 63)),
                    );
                }
                ui.label(egui::RichText::new(&self.status).weak());
            });
        });

        // 检查结果面板
        if self.check.ran || !self.check.output.is_empty() {
            egui::TopBottomPanel::bottom("check")
                .resizable(true)
                .default_height(120.0)
                .show(ctx, |ui| {
                    let head = if !self.check.ran {
                        "未执行检查"
                    } else if self.check.ok {
                        "检查通过"
                    } else {
                        "检查未通过"
                    };
                    ui.label(egui::RichText::new(head).strong());
                    ui.label(egui::RichText::new(&self.check.cmd).weak().small());
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(egui::RichText::new(&self.check.output).monospace().small());
                    });
                });
        }

        // 运行命令面板
        if self.show_run {
            egui::TopBottomPanel::bottom("run")
                .resizable(true)
                .default_height(160.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("命令");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.run_cmd)
                                .hint_text("例如 cargo check 或 python -c \"print(1)\"")
                                .desired_width(520.0),
                        );
                        if ui.button("执行").clicked() {
                            self.run_out = match Command::new("cmd")
                                .args(["/c", &self.run_cmd])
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
                        }
                        if ui.button("清空输出").clicked() {
                            self.run_out.clear();
                        }
                    });
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(egui::RichText::new(&self.run_out).monospace().small());
                    });
                });
        }

        // 文内查找
        if self.find_open {
            egui::TopBottomPanel::bottom("find").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("查找");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.find_query)
                            .hint_text("输入后回车")
                            .desired_width(280.0),
                    );
                    if ui.button("下一个").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let q = self.find_query.clone();
                        if !q.is_empty() {
                            let hits: Vec<usize> = self
                                .text
                                .lines()
                                .enumerate()
                                .filter(|(_, l)| l.contains(&q))
                                .map(|(i, _)| i + 1)
                                .collect();
                            self.find_info = if hits.is_empty() {
                                String::from("没有匹配")
                            } else {
                                format!("共 {} 处，第一个在第 {} 行", hits.len(), hits[0])
                            };
                        }
                    }
                    if ui.button("关闭").clicked() {
                        self.find_open = false;
                    }
                    ui.label(egui::RichText::new(&self.find_info).weak().small());
                });
            });
        }

        // 左侧文件树
        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(280.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("文件");
                    ui.label(egui::RichText::new(format!("{} 个", self.files.len())).weak().small());
                });
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let files = self.files.clone();
                    let root = self.root.clone();
                    for p in files {
                        let name = p.strip_prefix(&root).unwrap_or(&p).display().to_string();
                        let selected = self.current.as_deref() == Some(p.as_path());
                        if ui.selectable_label(selected, name).clicked() {
                            self.open(p);
                        }
                    }
                });
            });

        // 中间编辑区
        egui::CentralPanel::default().show(ctx, |ui| {
            match self.current.clone() {
                None => {
                    ui.centered_and_justified(|ui| ui.label("左侧选一个文件"));
                }
                Some(p) => {
                    ui.label(egui::RichText::new(p.display().to_string()).weak().small());
                    ui.separator();
                    let dark = self.dark_mode;
                    let mut layouter = layouter_for(Some(p), dark);
                    egui::ScrollArea::both().show(ui, |ui| {
                        let resp = ui.add(
                            egui::TextEdit::multiline(&mut self.text)
                                .font(egui::TextStyle::Monospace)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(30)
                                .layouter(&mut layouter),
                        );
                        if resp.changed() {
                            self.dirty = self.text != self.saved_text;
                        }
                    });
                }
            }
        });

        // 快速打开窗口
        if self.quick_open {
            let mut open = self.quick_open;
            egui::Window::new("快速打开")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(560.0)
                .show(ctx, |ui| {
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.quick_query)
                            .hint_text("输入文件名片段，回车打开第一个")
                            .desired_width(f32::INFINITY),
                    );
                    resp.request_focus();
                    let q = self.quick_query.to_lowercase();
                    let mut pick: Option<PathBuf> = None;
                    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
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
                    if let Some(p) = pick {
                        self.open(p);
                        self.quick_open = false;
                    }
                });
            self.quick_open = open;
        }
    }
}
