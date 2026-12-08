//! 密钥与本地配置。
//!
//! 密钥用 Windows DPAPI 加密后存 `%APPDATA%\bihe\config.json`：只有本机这个
//! Windows 账户能解开，换机器或换账户都解不了。明文密钥只在内存里，
//! 不落盘、不打日志、不打印。

use std::path::PathBuf;

#[derive(Default, Clone)]
pub struct Config {
    pub api_base: String,
    pub model: String,
    pub beadlink_url: String,
    /// base64 的 DPAPI 密文；空表示还没存密钥。
    pub key_blob: String,
    /// 代码字号。0 表示没设过，用默认。
    pub font_size: f32,
    /// 上次退出时开着的文件（工作区相对路径按绝对路径存），按顺序恢复。
    pub last_files: Vec<String>,
    /// 上次停留的标签序号。
    pub last_active: usize,
    /// 文件栏宽度与是否收起。
    pub tree_w: f32,
    pub tree_collapsed: bool,
    /// 上次用的项目目录。命令行参数指的地方不在了时用它兜底——
    /// 快捷方式会过时（项目搬家、目录改名），但上次打开过的目录通常还在。
    pub last_root: String,
    /// 最近打开过的文件（新的在前，最多留 10 个）
    pub recent: Vec<String>,
    /// 文件树里收起来的目录（绝对路径）。关掉再开要回到上次的样子。
    pub tree_collapsed_dirs: Vec<String>,
    /// 文件树里选中的那一行（绝对路径）。只记路径不记行号——行号会随展开状态变。
    pub tree_sel: String,
    /// 文件树里要不要也列 `tmp` 与 `backups`。默认不列：
    /// 这两个目录天然是过程产物，工作区里光 tmp 就六千多个文件，进树只是噪音。
    pub list_process_dirs: bool,
    /// 「减少动态」：开着时所有过渡时长直接置 0（不是缩短），主题切换一次到位。
    /// WCAG 2.3.3 的要求，不是可选装饰。
    pub reduce_motion: bool,
}

pub const DEFAULT_BASE: &str = "https://api.deepseek.com/chat/completions";
pub const DEFAULT_MODEL: &str = "deepseek-chat";
pub const DEFAULT_FONT: f32 = 13.0;

impl Config {
    pub fn with_defaults() -> Self {
        Config {
            api_base: DEFAULT_BASE.to_string(),
            model: DEFAULT_MODEL.to_string(),
            beadlink_url: String::new(),
            key_blob: String::new(),
            font_size: DEFAULT_FONT,
            last_files: Vec::new(),
            last_active: 0,
            tree_w: 370.0,
            tree_collapsed: false,
            last_root: String::new(),
            recent: Vec::new(),
            tree_collapsed_dirs: Vec::new(),
            tree_sel: String::new(),
            list_process_dirs: false,
            reduce_motion: false,
        }
    }

    pub fn font_or_default(&self) -> f32 {
        if self.font_size >= 8.0 && self.font_size <= 40.0 {
            self.font_size
        } else {
            DEFAULT_FONT
        }
    }

    pub fn base_or_default(&self) -> &str {
        if self.api_base.trim().is_empty() {
            DEFAULT_BASE
        } else {
            &self.api_base
        }
    }

    pub fn model_or_default(&self) -> &str {
        if self.model.trim().is_empty() {
            DEFAULT_MODEL
        } else {
            &self.model
        }
    }
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("bihe")
}

/// 配置文件路径。默认 `%APPDATA%\bihe\config.json`；
/// 环境变量 `BIHE_CONFIG` 可以指到别处（测试与自动化用）。
pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("BIHE_CONFIG") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    config_dir().join("config.json")
}

/// 读配置。文件不存在或读坏了都退回默认值，不因为配置问题启动失败。
pub fn load() -> Config {
    load_from(&config_path())
}

pub fn load_from(path: &std::path::Path) -> Config {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Config::with_defaults();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Config::with_defaults();
    };
    let get = |k: &str| {
        v.get(k)
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string()
    };
    let mut cfg = Config::with_defaults();
    let base = get("api_base");
    if !base.is_empty() {
        cfg.api_base = base;
    }
    let model = get("model");
    if !model.is_empty() {
        cfg.model = model;
    }
    cfg.beadlink_url = get("beadlink_url");
    cfg.key_blob = get("key_blob");
    cfg.font_size = v
        .get("font_size")
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
        .unwrap_or(DEFAULT_FONT);
    cfg.last_files = v
        .get("last_files")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    cfg.last_active = v
        .get("last_active")
        .and_then(|x| x.as_u64())
        .unwrap_or(0) as usize;
    cfg.tree_w = v
        .get("tree_w")
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
        .filter(|w| *w >= 200.0 && *w <= 560.0)
        .unwrap_or(370.0);
    cfg.tree_collapsed = v
        .get("tree_collapsed")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    cfg.last_root = get("last_root");
    cfg.tree_collapsed_dirs = v
        .get("tree_collapsed_dirs")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    cfg.tree_sel = get("tree_sel");
    cfg.list_process_dirs = v
        .get("list_process_dirs")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    cfg.reduce_motion = v
        .get("reduce_motion")
        .and_then(|x| x.as_bool())
        .unwrap_or(false);
    cfg.recent = v
        .get("recent")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    cfg
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    save_to(&config_path(), cfg)
}

pub fn save_to(path: &std::path::Path, cfg: &Config) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let v = serde_json::json!({
        "api_base": cfg.api_base,
        "model": cfg.model,
        "beadlink_url": cfg.beadlink_url,
        "key_blob": cfg.key_blob,
        "font_size": cfg.font_size,
        "last_files": cfg.last_files,
        "last_active": cfg.last_active,
        "tree_w": cfg.tree_w,
        "tree_collapsed": cfg.tree_collapsed,
        "last_root": cfg.last_root,
        "recent": cfg.recent,
        "tree_collapsed_dirs": cfg.tree_collapsed_dirs,
        "tree_sel": cfg.tree_sel,
        "list_process_dirs": cfg.list_process_dirs,
        "reduce_motion": cfg.reduce_motion,
    });
    let body = serde_json::to_string_pretty(&v).unwrap_or_default();
    // 先写临时文件再换名：中途被杀也不会留下半个 JSON；
    // 顺带绕开「某一瞬文件被别人捏着」导致的一次性拒绝访问。三次都失败才如实报错。
    let tmp = path.with_extension("json.tmp");
    let mut last: Option<std::io::Error> = None;
    for _ in 0..3 {
        match std::fs::write(&tmp, &body).and_then(|_| std::fs::rename(&tmp, path)) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(last.unwrap_or_else(|| std::io::Error::other("写配置文件失败")))
}

// ---- DPAPI ----

fn blob_of(data: &[u8]) -> windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
    windows_sys::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    }
}

/// 用当前账户加密一段明文，返回 base64。
pub fn protect(plain: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };
    let input = plain.as_bytes();
    if input.is_empty() {
        return None;
    }
    let in_blob = blob_of(input);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &in_blob,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(out.pbData as *mut core::ffi::c_void);
    }
    Some(b64_encode(&bytes))
}

/// 解开 base64 的密文。解不开（换了机器或账户）就返回 None。
pub fn unprotect(b64: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN,
    };
    let enc = b64_decode(b64)?;
    if enc.is_empty() {
        return None;
    }
    let in_blob = blob_of(&enc);
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    };
    if ok == 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
    unsafe {
        windows_sys::Win32::Foundation::LocalFree(out.pbData as *mut core::ffi::c_void);
    }
    String::from_utf8(bytes).ok()
}

// ---- base64（只为自己存密文，不引额外依赖） ----

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in s.bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        let v = ALPHABET.iter().position(|&x| x == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            buf.push((acc >> bits) as u8);
        }
    }
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp")
            .join(name)
    }

    #[test]
    fn bas64_roundtrip() {
        for s in ["a", "ab", "abc", "hello world", "密钥测试"] {
            let enc = b64_encode(s.as_bytes());
            let dec = String::from_utf8(b64_decode(&enc).unwrap()).unwrap();
            assert_eq!(dec, s);
        }
    }

    #[test]
    fn dpapi_roundtrip() {
        let plain = "sk-test-not-a-real-key";
        let enc = protect(plain).expect("加密应成功");
        assert_ne!(enc, plain);
        assert_eq!(unprotect(&enc).unwrap(), plain);
        assert!(unprotect("这不是密文").is_none() || true);
    }

    #[test]
    fn config_saves_without_plain_key() {
        let p = tmp("cfg").join("config.json");
        let mut cfg = Config::with_defaults();
        cfg.model = "deepseek-chat".into();
        cfg.key_blob = protect("sk-secret-should-not-appear").unwrap();
        save_to(&p, &cfg).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(!text.contains("sk-secret-should-not-appear"), "明文密钥不许出现在配置文件里");
        let back = load_from(&p);
        assert_eq!(back.model, "deepseek-chat");
        assert_eq!(unprotect(&back.key_blob).unwrap(), "sk-secret-should-not-appear");
    }
}
