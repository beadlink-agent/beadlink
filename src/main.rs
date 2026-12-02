#![windows_subsystem = "windows"]

//! 璧合 —— 独立运行的代码编辑与 AI 协作工具。
//!
//! 本版新增两件事：
//! 1. 语法着色：按语言给关键字、字符串、注释、数字上色（自己分词，不引第三方解析器）；
//! 2. 保存与检查：Ctrl+S 写盘，然后按文件后缀跑一条检查命令，把结果摆在下面。
//!
//! 为什么自己写分词：引 tree-sitter 要编译 C 代码，在这台 GNU 工具链上容易出岔子；
//! 行内着色只需要认字符串、注释、数字和关键字，几十行足够。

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
        Box::new(move |cc| Ok(Box::new(App::new(cc, root)))),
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
    entries: Vec<PathBuf>,
    current: Option<PathBuf>,
    text: String,
    saved_text: String,
    dirty: bool,
    status: String,
    check: CheckResult,
    dark_visuals: Option<egui::Visuals>,
    theme_applied: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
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
        // 深色主题：跟网页版璧合一致，长时间看不刺眼
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = egui::Color32::from_rgb(0x1e, 0x1f, 0x22);
        visuals.window_fill = egui::Color32::from_rgb(0x25, 0x27, 0x2b);
        visuals.extreme_bg_color = egui::Color32::from_rgb(0x1e, 0x1f, 0x22);
        visuals.selection.bg_fill = egui::Color32::from_rgb(0x33, 0x37, 0x3f);
        cc.egui_ctx.set_visuals(visuals.clone());
        dark_visuals = Some(visuals);

        let mut app = Self {
            root,
            entries: Vec::new(),
            current: None,
            text: String::new(),
            saved_text: String::new(),
            dirty: false,
            status: String::from("就绪"),
            check: CheckResult::default(),
            dark_visuals,
            theme_applied: s_themed,
        };
        app.refresh_tree();
        app
    }

    fn refresh_tree(&mut self) {
        let mut out = Vec::new();
        walk(&self.root, &mut out, 0);
        self.entries = out;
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
        self.status = String::from("已保存");
        self.check = run_check(&path);
        if self.check.ran {
            self.status = if self.check.ok {
                String::from("已保存，检查通过")
            } else {
                String::from("已保存，但检查没通过")
            };
        }
    }
}

/// 只列两层，先不递归整盘。
fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 1 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if name.starts_with('.') || name == "target" || name == "node_modules" || name == "__pycache__" {
            continue;
        }
        out.push(p.clone());
        if p.is_dir() {
            walk(&p, out, depth + 1);
        }
    }
}

/// 按后缀选检查命令。跑不了就如实说跑不了，不当成通过。
fn run_check(path: &Path) -> CheckResult {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let file = path.to_string_lossy().to_string();

    let (cmd, args): (String, Vec<String>) = match ext.as_str() {
        "py" => ("python".into(), vec!["-X".into(), "utf8".into(), "-m".into(), "py_compile".into(), file.clone()]),
        "json" => ("python".into(), vec!["-X".into(), "utf8".into(), "-m".into(), "json.tool".into(), file.clone()]),
        "js" | "mjs" => ("node".into(), vec!["--check".into(), file.clone()]),
        "ps1" => (
            "powershell".into(),
            vec![
                "-NoProfile".into(),
                "-Command".into(),
                format!("$e=$null;[void][System.Management.Automation.Language.Parser]::ParseFile('{}',[ref]$null,[ref]$e);if($e){{$e|Out-String;exit 1}}", file.replace('\'', "''")),
            ],
        ),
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
            cmd: format!("{cmd}"),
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

/// 行内着色：认注释、字符串、数字、关键字。够用，不做完整词法。
fn layouter_for(path: Option<PathBuf>) -> impl Fn(&egui::Ui, &str, f32) -> Arc<egui::Galley> {
    move |ui: &egui::Ui, text: &str, wrap_width: f32| {
        let kws = keywords_for(path.as_deref());
        let hash_comment = path
            .as_deref()
            .and_then(|p| p.extension())
            .and_then(|s| s.to_str())
            .map(|e| matches!(e.to_lowercase().as_str(), "py" | "ps1" | "psm1" | "sh"))
            .unwrap_or(false);

        let font = egui::FontId::monospace(13.0);
        let color_def = egui::Color32::from_rgb(220, 223, 228);
        let color_kw = egui::Color32::from_rgb(199, 146, 234);
        let color_str = egui::Color32::from_rgb(152, 195, 121);
        let color_num = egui::Color32::from_rgb(209, 154, 102);
        let color_com = egui::Color32::from_rgb(127, 138, 153);

        let mut job = egui::text::LayoutJob::default();
        let fmt = |c: egui::Color32| egui::TextFormat {
            font_id: font.clone(),
            color: c,
            ..Default::default()
        };

        for (li, line) in text.split('\n').enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0usize;
            while i < chars.len() {
                let ch = chars[i];
                // 注释
                let is_comment = (hash_comment && ch == '#')
                    || (!hash_comment && ch == '/' && chars.get(i + 1) == Some(&'/'));
                if is_comment {
                    job.append(&chars[i..].iter().collect::<String>(), 0.0, fmt(color_com));
                    break;
                }
                // 字符串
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
                // 数字
                if ch.is_ascii_digit() {
                    let mut j = i;
                    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '.' || chars[j] == '_') {
                        j += 1;
                    }
                    job.append(&chars[i..j].iter().collect::<String>(), 0.0, fmt(color_num));
                    i = j;
                    continue;
                }
                // 标识符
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
            if li + 1 < text.split('\n').count() {
                job.append("\n", 0.0, fmt(color_def));
            }
        }
        job.wrap.max_width = wrap_width;
        ui.fonts(|f| f.layout_job(job))
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.theme_applied {
            if let Some(v) = &self.dark_visuals {
                ctx.set_visuals(v.clone());
            }
            self.theme_applied = true;
        }
        // Ctrl+S 保存
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save();
        }

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("璧合");
                if ui.button("保存 (Ctrl+S)").clicked() {
                    self.save();
                }
                if self.dirty {
                    ui.label(egui::RichText::new("● 未保存").color(egui::Color32::from_rgb(224, 136, 63)));
                }
                ui.label(egui::RichText::new(&self.status).weak());
            });
        });

        if self.check.ran || !self.check.output.is_empty() {
            egui::TopBottomPanel::bottom("check")
                .resizable(true)
                .default_height(140.0)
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

        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.label("文件");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let entries = self.entries.clone();
                    for p in entries {
                        let name = p.strip_prefix(&self.root).unwrap_or(&p).display().to_string();
                        if p.is_dir() {
                            ui.label(egui::RichText::new(format!("▸ {name}")).weak());
                        } else {
                            let selected = self.current.as_deref() == Some(p.as_path());
                            if ui.selectable_label(selected, name).clicked() {
                                self.open(p);
                            }
                        }
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            match self.current.clone() {
                None => {
                    ui.centered_and_justified(|ui| ui.label("左侧选一个文件"));
                }
                Some(p) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(p.display().to_string()).weak().small());
                    });
                    ui.separator();
                    let path_for_layer = Some(p.clone());
                    let mut layouter = layouter_for(path_for_layer);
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
    }
}
