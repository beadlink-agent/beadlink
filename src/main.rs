//! 璧合 —— 独立运行的代码编辑与 AI 协作工具。
//!
//! 第一版目标：证明「独立程序 + 中文界面 + 文件树 + 看代码」这条路走得通。
//! 界面用 egui，纯 Rust，不依赖浏览器内核；窗口、字体、绘制全在本地。

use eframe::egui;
use std::path::{Path, PathBuf};

fn main() -> eframe::Result<()> {
    // 工作区根目录：默认取当前目录，可从命令行传入
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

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

struct App {
    root: PathBuf,
    entries: Vec<PathBuf>,
    current: Option<PathBuf>,
    text: String,
    status: String,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, root: PathBuf) -> Self {
        // 中文字体：Windows 自带微软雅黑，直接读进来，免得界面出现方框
        let mut fonts = egui::FontDefinitions::default();
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\msyh.ttc") {
            fonts
                .font_data
                .insert("msyh".to_owned(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "msyh".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .insert(0, "msyh".to_owned());
        }
        cc.egui_ctx.set_fonts(fonts);

        let mut app = Self {
            root,
            entries: Vec::new(),
            current: None,
            text: String::new(),
            status: String::from("就绪"),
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
                self.text = t;
                self.status = format!("已打开 {}", path.display());
                self.current = Some(path);
            }
            Err(e) => self.status = format!("读不了：{e}"),
        }
    }
}

/// 只列两层，先不递归整个磁盘——大树在界面上会卡。
fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 1 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    items.sort();
    for p in items {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        out.push(p.clone());
        if p.is_dir() {
            walk(&p, out, depth + 1);
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("璧合");
                ui.label(egui::RichText::new(&self.status).weak());
            });
        });

        egui::SidePanel::left("tree")
            .resizable(true)
            .default_width(260.0)
            .show(ctx, |ui| {
                ui.label("文件");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let entries = self.entries.clone();
                    for p in entries {
                        let name = p
                            .strip_prefix(&self.root)
                            .unwrap_or(&p)
                            .display()
                            .to_string();
                        if p.is_dir() {
                            ui.label(egui::RichText::new(format!("▸ {name}")).weak());
                        } else if ui.selectable_label(false, name).clicked() {
                            self.open(p);
                        }
                    }
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            match &self.current {
                None => {
                    ui.centered_and_justified(|ui| ui.label("左侧选一个文件"));
                }
                Some(p) => {
                    ui.label(egui::RichText::new(p.display().to_string()).weak());
                    ui.separator();
                    egui::ScrollArea::both().show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut self.text)
                                .font(egui::TextStyle::Monospace)
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
                }
            }
        });
    }
}
