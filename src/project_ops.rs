//! 项目层面的操作：扫盘、读项目命令配置、建符号地图、全项目搜索、运行命令分类与检查。
//! 从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

pub(crate) fn walk_all(dir: &Path, files: &mut Vec<PathBuf>, dirs: &mut Vec<PathBuf>, process_dirs: bool) {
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

pub(crate) fn walk_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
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

pub(crate) fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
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
pub(crate) struct ProjectCmds {
    pub(crate) check: String,
    pub(crate) test: String,
    pub(crate) format: String,
    pub(crate) from_file: bool,
}

pub(crate) fn load_project_cmds(root: &Path) -> ProjectCmds {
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


/// 路径必须是工作区里的、已经存在的文件：不新建、不往外跳。
pub(crate) fn safe_rel_path(root: &Path, rel: &str) -> Option<PathBuf> {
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

/// 扫全项目建一张符号地图。只认代码文件，同样有 2 秒 / 3000 文件 / 1 MB 的预算，
/// 到上限就停并说明不全。每个文件存一棵符号树（与当前文件大纲同一份解析）。
pub(crate) fn build_map(files: &[PathBuf]) -> (Vec<MapFile>, String) {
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


pub(crate) fn is_code_file(p: &Path) -> bool {    matches!(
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
pub(crate) fn search_project(files: &[PathBuf], q: &str) -> (Vec<Hit>, String) {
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
pub(crate) enum Risk {
    Safe,
    Confirm,
    Forbidden,
}

/// 命令三档：白名单直接跑、其余要确认、删改类一律拒绝。
/// 复合命令按最严的一段算——`git status && rm -rf .` 不能因为前半句是白名单就放行。
pub(crate) fn classify_cmd(cmd: &str) -> (Risk, String) {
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

pub(crate) fn run_check(path: &Path) -> CheckResult {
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

pub(crate) fn cargo_root(path: &Path) -> Option<PathBuf> {
    let mut cur = path.parent()?;
    for _ in 0..6 {
        if cur.join("Cargo.toml").exists() {
            return Some(cur.to_path_buf());
        }
        cur = cur.parent()?;
    }
    None
}

pub(crate) fn keywords_for(path: Option<&Path>) -> &'static [&'static str] {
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
