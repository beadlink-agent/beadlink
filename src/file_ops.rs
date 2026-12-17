//! 文件操作工具：在资源管理器中显示、相对路径校验、新建目录目标、删除保护与回收站。
//! 从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

pub(crate) fn reveal_log(msg: &str) {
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
pub(crate) fn reveal_in_explorer(path: &Path) -> Result<(), String> {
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

pub(crate) fn validate_rel_path(input: &str) -> Result<Vec<String>, String> {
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
pub(crate) fn new_dir_target(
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
pub(crate) struct DelAsk {
    pub(crate) path: std::path::PathBuf,
    pub(crate) is_dir: bool,
    /// 非空目录里的条目数（只数一层，够用来提醒「这不是空文件夹」）
    pub(crate) items: usize,
}

/// 数一个目录里有几项（只数直接子项）。空目录返回 0。
pub(crate) fn dir_item_count(p: &std::path::Path) -> usize {
    std::fs::read_dir(p).map(|rd| rd.count()).unwrap_or(0)
}

/// 项目根不许删：删了整棵树连同仓库一起没了，没有撤销这条路。
pub(crate) fn may_delete(root: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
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
pub(crate) fn move_to_recycle_bin(path: &std::path::Path) -> Result<(), String> {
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
pub(crate) fn move_to_recycle_bin(_path: &std::path::Path) -> Result<(), String> {
    Err("这个平台没有回收站".into())
}
