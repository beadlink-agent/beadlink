//! 程序入口与窗口初始化：从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

pub(crate) fn run() -> eframe::Result<()> {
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
