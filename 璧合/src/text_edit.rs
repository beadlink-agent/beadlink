//! 文本编辑工具（纯函数）：缩进与反缩进、注释切换、行操作、文本替换、跳行解析。
//! 从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

pub(crate) fn leading_ws(line: &str) -> String {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').collect()
}

/// 选中范围内的整行「退一级」：每行去掉最多 width 个前导空格，或一个 tab。
/// 返回（新全文, 覆盖同一批行的新范围）。
pub(crate) fn outdent_block(text: &str, sel: (usize, usize), width: usize) -> (String, (usize, usize)) {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts: Vec<usize> = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for l in &lines {
        starts.push(acc);
        acc += l.chars().count();
    }
    let line_of = |idx: usize| -> usize {
        let mut n = 0usize;
        for (i, s) in starts.iter().enumerate() {
            if *s <= idx {
                n = i;
            } else {
                break;
            }
        }
        n
    };
    let first = line_of(a);
    let last = line_of(b);
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i < first || i > last {
            out.push_str(l);
            continue;
        }
        let body = l.trim_end_matches('\n');
        let nl = if l.ends_with('\n') { "\n" } else { "" };
        let mut removed = 0usize;
        let mut ch = body.chars().peekable();
        let mut rest = String::new();
        if body.starts_with('\t') {
            let _ = ch.next();
            removed = 1;
        } else {
            while removed < width && ch.peek() == Some(&' ') {
                let _ = ch.next();
                removed += 1;
            }
        }
        rest.extend(ch);
        out.push_str(&rest);
        out.push_str(nl);
    }
    let total_new = out.chars().count();
    let first_start: usize = out
        .split_inclusive('\n')
        .take(first)
        .map(|l| l.chars().count())
        .sum();
    let covered: usize = out
        .split_inclusive('\n')
        .skip(first)
        .take(last + 1 - first)
        .map(|l| l.chars().count())
        .sum();
    (out, (first_start, (first_start + covered).min(total_new)))
}

/// 按扩展名给注释符：返回值是（行前缀，行后缀）。html/md 这类是块注释，成对。
pub(crate) fn comment_marks(path: &std::path::Path) -> (&'static str, &'static str) {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "rs" | "ts" | "js" | "java" | "c" | "h" | "cpp" | "hpp" | "go" => ("//", ""),
        "py" | "ps1" | "psm1" | "sh" | "toml" | "yaml" | "yml" => ("#", ""),
        "html" | "htm" | "md" | "xml" => ("<!--", "-->"),
        _ => ("//", ""),
    }
}

/// 选中范围内的整行注释切换：全都注释了就整块取消，否则整块注释上。
/// 返回（新全文, 是否变成注释）。
pub(crate) fn toggle_comments(
    text: &str,
    sel: (usize, usize),
    marks: (&str, &str),
) -> (String, bool, (usize, usize)) {
    let (pre, suf) = marks;
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    // 选中范围落在哪些行（按字符下标换算）
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut starts: Vec<usize> = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for l in &lines {
        starts.push(acc);
        acc += l.chars().count();
    }
    let line_of = |idx: usize| -> usize {
        let mut n = 0usize;
        for (i, s) in starts.iter().enumerate() {
            if *s <= idx {
                n = i;
            } else {
                break;
            }
        }
        n
    };
    let first = line_of(a);
    let last = line_of(b);
    // 全都已注释？（空行不算）
    let mut all_commented = true;
    let mut any_content = false;
    for i in first..=last {
        let body = lines[i].trim_end_matches('\n').trim_end_matches('\r');
        if body.trim().is_empty() {
            continue;
        }
        any_content = true;
        let t = body.trim_start();
        if !(t.starts_with(pre) && (suf.is_empty() || t.ends_with(suf))) {
            all_commented = false;
            break;
        }
    }
    if !any_content {
        return (text.to_string(), false, sel);
    }
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if i < first || i > last {
            out.push_str(l);
            continue;
        }
        let body = l.trim_end_matches('\n');
        let nl = if l.ends_with('\n') { "\n" } else { "" };
        if body.trim().is_empty() {
            out.push_str(l);
            continue;
        }
        if all_commented {
            // 还原：去掉第一个前缀与最后一个后缀（保留原来的缩进）
            let lead = &body[..body.len() - body.trim_start().len()];
            let rest = body.trim_start();
            let mut r = rest.trim_start_matches(pre).trim_start().to_string();
            if !suf.is_empty() {
                r = r.trim_end_matches(suf).trim_end().to_string();
            }
            out.push_str(lead);
            out.push_str(&r);
        } else {
            let lead = &body[..body.len() - body.trim_start().len()];
            let rest = body.trim_start();
            out.push_str(lead);
            out.push_str(pre);
            out.push(' ');
            out.push_str(rest);
            if !suf.is_empty() {
                out.push(' ');
                out.push_str(suf);
            }
        }
        out.push_str(nl);
    }
    // 注释会改变文本长度，原来那段下标就失效了：按「覆盖同一批行」重算一个范围，
    // 否则第二次按 Ctrl+/ 会落在旧位置上，末尾几行就漏掉。
    let total_new = out.chars().count();
    let first_start: usize = out
        .split_inclusive('\n')
        .take(first)
        .map(|l| l.chars().count())
        .sum();
    let covered: usize = out
        .split_inclusive('\n')
        .skip(first)
        .take(last + 1 - first)
        .map(|l| l.chars().count())
        .sum();
    (out, !all_commented, (first_start, (first_start + covered).min(total_new)))
}

/// 行操作的公共起点：把光标/选区扩成「整行范围」（字符下标，含行尾换行）。
///
/// 规矩是**有选区就按整行处理**：只选半行也扩到整行，免得把一行切成半截。
/// 选区终点正好落在行首时不把下一行算进来——那是「选到这里为止」的常见手势。
pub(crate) fn line_span(chars: &[char], sel: (usize, usize)) -> (usize, usize) {
    let (a, b) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let mut s = a.min(chars.len());
    while s > 0 && chars[s - 1] != '\n' {
        s -= 1;
    }
    let mut e = b.min(chars.len());
    let ends_at_line_start = b > a && e > 0 && chars.get(e - 1) == Some(&'\n');
    if !ends_at_line_start {
        while e < chars.len() && chars[e] != '\n' {
            e += 1;
        }
        if e < chars.len() {
            e += 1;
        }
    }
    (s, e)
}

/// Ctrl+D：把当前行（或选中的整行）复制一份插在它后面。
pub(crate) fn line_op_duplicate(text: &str, sel: (usize, usize)) -> (String, Option<(usize, usize)>) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    let block: Vec<char> = chars[s..e].to_vec();
    if block.is_empty() {
        return (text.to_string(), None);
    }
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + block.len());
    out.extend_from_slice(&chars[..e]);
    out.extend_from_slice(&block);
    out.extend_from_slice(&chars[e..]);
    let inserted = block.len();
    (out.into_iter().collect(), Some((s + inserted, s + inserted)))
}

/// Ctrl+Shift+K：删掉当前行（或选中的整行）。整份文件只有这一行时留一个空行，不删空文件。
pub(crate) fn line_op_delete(text: &str, sel: (usize, usize)) -> (String, Option<(usize, usize)>) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    if s == e {
        return (text.to_string(), None);
    }
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    out.extend_from_slice(&chars[..s]);
    out.extend_from_slice(&chars[e..]);
    let caret = s.min(out.len());
    (out.into_iter().collect(), Some((caret, caret)))
}

/// Alt+↑ / Alt+↓：把当前行（或选中的整行）整块上下挪一行。
/// 返回 (新文本, 新选区, 有没有动)。到头了就「没动」，让调用方给一句说明。
pub(crate) fn line_op_move(
    text: &str,
    sel: (usize, usize),
    up: bool,
) -> (String, Option<(usize, usize)>, bool) {
    let chars: Vec<char> = text.chars().collect();
    let (s, e) = line_span(&chars, sel);
    if s == e {
        return (text.to_string(), None, false);
    }
    let block: Vec<char> = chars[s..e].to_vec();
    if up {
        if s == 0 {
            return (text.to_string(), None, false);
        }
        // 上一行的行首
        let mut p = s - 1;
        while p > 0 && chars[p - 1] != '\n' {
            p -= 1;
        }
        let mut out: Vec<char> = Vec::with_capacity(chars.len());
        out.extend_from_slice(&chars[..p]);
        out.extend_from_slice(&block);
        out.extend_from_slice(&chars[p..s]);
        out.extend_from_slice(&chars[e..]);
        let start = p;
        let end = p + block.len();
        (out.into_iter().collect(), Some((start, end)), true)
    } else {
        if e >= chars.len() {
            return (text.to_string(), None, false);
        }
        // 下一行的行尾（含换行）
        let mut ne = e;
        while ne < chars.len() && chars[ne] != '\n' {
            ne += 1;
        }
        if ne < chars.len() {
            ne += 1;
        }
        let next: Vec<char> = chars[e..ne].to_vec();
        let mut out: Vec<char> = Vec::with_capacity(chars.len());
        out.extend_from_slice(&chars[..s]);
        out.extend_from_slice(&next);
        out.extend_from_slice(&block);
        out.extend_from_slice(&chars[ne..]);
        let start = s + next.len();
        let end = start + block.len();
        (out.into_iter().collect(), Some((start, end)), true)
    }
}

pub(crate) fn replace_text(text: &str, needle: &str, repl: &str, all: bool) -> (String, usize) {
    if needle.is_empty() {
        return (text.to_string(), 0);
    }
    let hits = text.matches(needle).count();
    if hits == 0 {
        return (text.to_string(), 0);
    }
    if all {
        (text.replace(needle, repl), hits)
    } else {
        (text.replacen(needle, repl, 1), 1)
    }
}

pub(crate) fn goto_target(raw: &str, total: usize) -> Result<usize, String> {
    match raw.trim().parse::<usize>() {
        Ok(n) if n >= 1 && n <= total.max(1) => Ok(n),
        Ok(n) => Err(format!("第 {n} 行超出范围（本文件 {total} 行）")),
        Err(_) => Err("只认数字，例如 8888".into()),
    }
}

/// 把「10-15、30」这种说明解析成行号集合。行号显示用它给 AI 改过的行上色。
pub(crate) fn parse_line_range_any(s: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for part in s.split(['、', ',', '，']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match part.split_once('-') {
            Some((a, b)) => {
                let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) else {
                    continue;
                };
                for i in a..=b.min(a + 5000) {
                    out.push(i);
                }
            }
            None => {
                if let Ok(a) = part.parse::<usize>() {
                    out.push(a);
                }
            }
        }
    }
    out
}

/// 把 "10-25" / "10" 解析成 1 起止的行号。写错就返回 None，不猜。
pub(crate) fn parse_line_range(s: &str) -> Option<(usize, usize)> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (a, b) = match s.split_once('-') {
        Some((a, b)) => (a.trim(), b.trim()),
        None => (s, s),
    };
    let a: usize = a.parse().ok()?;
    let b: usize = b.parse().ok()?;
    if a == 0 || b < a {
        return None;
    }
    Some((a, b))
}

/// 按行号取文本（1 起，含两端）。起点超出实际行数就返回空，让上层如实说「没有这段」。
pub(crate) fn slice_by_lines(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || from == 0 || from > lines.len() {
        return String::new();
    }
    let to = to.min(lines.len()).max(from);
    lines[from - 1..to].join("\n")
}

/// 用新代码替换 from..=to 这几行，其余原样保留。
pub(crate) fn replace_lines(text: &str, from: usize, to: usize, new_code: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let n = i + 1;
        if n < from || n > to {
            out.push_str(l);
            out.push('\n');
        } else if n == from {
            out.push_str(new_code.trim_end_matches('\n'));
            out.push('\n');
        }
    }
    if !text.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

/// 从模型回复里取出第一段 ``` 围起来的代码；没有围栏就把整段当代码。
pub(crate) fn extract_code_block(s: &str) -> Option<String> {
    let mut lines = s.lines();
    let mut started = false;
    let mut body = String::new();
    for line in lines.by_ref() {
        if !started {
            if line.trim_start().starts_with("```") {
                started = true;
            }
            continue;
        }
        if line.trim_start().starts_with("```") {
            return Some(body.trim_end().to_string());
        }
        body.push_str(line);
        body.push('\n');
    }
    if started {
        Some(body.trim_end().to_string())
    } else {
        None
    }
}

/// 第 `line` 行（1 起）行首在全文里的字符下标；行号越界就夹到全文末尾，不 panic。
/// 跳行（光标定位）和「把那一行滚进可见区」都用这一个算式，免得两处各算一遍还错位。
pub(crate) fn line_start_char(text: &str, line: usize) -> usize {
    let mut idx = 0usize;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if n + 1 >= line {
            break;
        }
        idx += l.chars().count();
    }
    idx
}

