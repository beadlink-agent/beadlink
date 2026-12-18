//! 从 main.rs 拆出来的模块（纯搬移，不改逻辑）。
//! 需要用到 crate 里其它东西时走 `use super::*`。
use super::*;

/// 文本编码。真实文件里除了 UTF-8，另一半常见的就是 GBK，
/// 打开一个 GBK 的 .rs/.txt 直接 read_to_string 会整篇乱码甚至读失败。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TextEnc {
    Utf8,
    Utf8Bom,
    Gbk,
}

impl TextEnc {
    pub(crate) fn label(self) -> &'static str {
        match self {
            TextEnc::Utf8 => "UTF-8",
            TextEnc::Utf8Bom => "UTF-8 BOM",
            TextEnc::Gbk => "GBK",
        }
    }

    /// 状态栏点一下在这三种之间轮：UTF-8 → UTF-8 BOM → GBK → UTF-8
    pub(crate) fn next(self) -> Self {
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
pub(crate) enum Eol {
    Lf,
    Crlf,
}

impl Eol {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::Crlf => "CRLF",
        }
    }
    pub(crate) fn toggled(self) -> Self {
        match self {
            Eol::Lf => Eol::Crlf,
            Eol::Crlf => Eol::Lf,
        }
    }
}

pub(crate) const CP_GBK: u32 = 936;
/// MB_ERR_INVALID_CHARS：遇到非法字节直接报错，好让调用方退回「不是 GBK」。
pub(crate) const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;

/// GBK → String。失败（含非法字节）返回 None，由调用方决定怎么兜底。
pub(crate) fn gbk_to_string(bytes: &[u8]) -> Option<String> {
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
pub(crate) fn string_to_gbk(text: &str) -> Option<(Vec<u8>, bool)> {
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
pub(crate) fn detect_eol(text: &str) -> Eol {
    if text.contains("\r\n") {
        Eol::Crlf
    } else {
        Eol::Lf
    }
}

/// 编辑器里统一按 LF：读进来先把 CRLF 折成 LF，光标与行号就没那么多怪事。
pub(crate) fn to_lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// 读一份文件：BOM → 合法 UTF-8 → GBK 兜底。forced 用来在判错时手动纠正。
pub(crate) fn decode_bytes(bytes: &[u8], forced: Option<TextEnc>) -> (String, TextEnc, Eol) {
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
pub(crate) fn encode_text(text: &str, enc: TextEnc, eol: Eol) -> Result<Vec<u8>, String> {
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

pub(crate) struct Doc {
    pub(crate) path: PathBuf,
    pub(crate) text: String,
    pub(crate) saved: String,
    pub(crate) dirty: bool,
    /// 开始生成时磁盘那份的哈希；落盘前用它确认文件没被别的程序动过。
    pub(crate) base: Option<u64>,
    /// 载入/上次保存时磁盘那一版的哈希。落盘前跟它比，能发现「别的程序改过了」。
    pub(crate) disk_hash: Option<u64>,
    /// 磁盘上那份跟编辑器里比已经变了
    pub(crate) external: bool,
    /// 读到/保存时的磁盘指纹（mtime 秒, 长度）
    pub(crate) disk_fp: Option<(u64, u64)>,
    /// 这份文件用什么编码读写；判错可以在状态栏点着改
    pub(crate) enc: TextEnc,
    /// 写盘时用哪种换行；编辑器内部一律 LF
    pub(crate) eol: Eol,
}

impl Doc {
    pub(crate) fn load(path: PathBuf) -> Option<Self> {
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
