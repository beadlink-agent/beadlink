//! 从 main.rs 拆出来的模块（纯搬移，不改逻辑）。
//! 需要用到 crate 里其它东西时走 `use super::*`。
use super::*;

/// 右键菜单点出来的动作。菜单只负责收集，动作统一到循环外执行——
/// 在闭包里直接改状态会和借用打架，也容易一次点两个动作。
#[derive(Default)]
pub(crate) struct TreeMenuAct {
    pub(crate) new_file: Option<PathBuf>,
    pub(crate) new_dir: Option<PathBuf>,
    pub(crate) open: Option<PathBuf>,
    pub(crate) reveal: Option<PathBuf>,
    pub(crate) rename: Option<PathBuf>,
    pub(crate) delete: Option<PathBuf>,
    pub(crate) copy: Option<String>,
}

/// 画一份文件树右键菜单。target 为 None 就是「空白处右键」，只给新建两项。
pub(crate) fn tree_menu(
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
pub(crate) enum TreeRow {
    Dir(PathBuf, usize, bool),
    File(PathBuf, usize),
}

/// 点一下文件树的行，这一下该做什么。
///
/// 2026-12-10 定的产品行为：**单击就是执行**——点文件就打开，点目录只展开/收起。
/// 以前是双击才打开，可 `key.log` 里 94 次点树只有 11 次被认成双击，
/// 说明他的点击习惯本来就是单击，不必跟双击较劲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowClick {
    OpenFile,
    ToggleDir,
}

/// 这个决定单独抽出来，是为了能写成测试守住：
/// 改回「双击才开」时没有任何界面会报警，只有这条测试会。
pub(crate) fn row_click_action(is_dir: bool) -> RowClick {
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
pub(crate) fn selected_row_path(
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
pub(crate) fn build_tree_rows(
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

/// 文件树行的缓存键：这些东西一变，行就得重建；否则每帧都白摊一遍。
#[derive(Clone, PartialEq)]
pub(crate) struct TreeKey {
    pub(crate) root: PathBuf,
    /// 文件清单的代号：refresh() 一次加一，比「条数有没有变」可靠
    pub(crate) gen: u64,
    pub(crate) filter: String,
    pub(crate) collapsed: std::collections::HashSet<PathBuf>,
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
pub(crate) fn tree_log(msg: &str) {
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
pub(crate) fn has_self_check() -> bool {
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

pub(crate) fn tree_probe_on() -> bool {
    std::env::var("BIHE_TREE_LOG").is_ok()
}

/// 树画完之后记一行：since=进程起到这一帧多久（首帧可用就看它），
/// dt=离上一帧多久，clone/build=这一帧在文件树上花的两笔时间。
pub(crate) fn tree_probe_end(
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
