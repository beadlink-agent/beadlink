//! 从 main.rs 拆出来的模块（纯搬移，不改逻辑）。
//! 需要用到 crate 里其它东西时走 `use super::*`。
use super::*;

#[derive(PartialEq, Clone, Copy, Debug, Default)]
pub(crate) enum AiTask {
    #[default]
    Explain,
    Annotate,
    Edit,
}

#[derive(PartialEq, Clone, Debug, Default)]
pub(crate) enum AiState {
    #[default]
    Idle,
    Streaming,
    Done,
    Stopped,
    Failed(String),
}

/// 多文件改动：模型回复里每个文件一块，逐块解析。
pub(crate) struct Proposal {
    /// 相对工作区的路径
    pub(crate) path: String,
    pub(crate) code: String,
    /// 生成那一刻磁盘上这个文件的哈希；应用前用它做基线校验
    pub(crate) base: Option<u64>,
    pub(crate) applied: bool,
}

/// 解析多文件回复。格式是 `### 文件: 相对路径` 起头，紧跟一个 ``` 围起来的完整内容。
/// 不合这个格式就返回空，调用方退回单文件那套，绝不猜哪段属于哪个文件。
pub(crate) fn parse_proposals(reply: &str) -> Vec<Proposal> {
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
