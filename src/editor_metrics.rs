//! 编辑器测量与性能探针：行号槽宽/可见行、整行范围、光标定位、括号配对、帧耗时探针。
//! 从 main.rs 搬出来（纯搬移，逻辑一行没动）。
use super::*;

/// 第 line 行（1 起）的字符范围，用来整行选中。
pub(crate) fn line_char_range(text: &str, line: usize) -> (usize, usize) {
    let mut idx = 0usize;
    for (n, l) in text.split_inclusive('\n').enumerate() {
        if n + 1 == line {
            let body = l.trim_end_matches('\n');
            return (idx, idx + body.chars().count());
        }
        idx += l.chars().count();
    }
    (idx, idx)
}

/// 从一段文本里截出 from..=to 行，右键菜单的「复制」用。
pub(crate) fn slice_lines_for_copy(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() || from == 0 || from > lines.len() {
        return String::new();
    }
    let to = to.min(lines.len());
    lines[from - 1..to].join("\n")
}

/// 字符下标 → 行号（1 起）。选区两端落在同一行时，取这一行。

/// 行号槽该多宽：按「最大行号有几位」量出来，再留 8 px 余量，最窄 21 px。
/// 小文件不会被撑开（100 行仍然 21），大文件按位数长（12000 行约 41）。
pub(crate) fn gutter_width_for(ui: &egui::Ui, lines: usize, font_size: f32) -> f32 {
    let digits = lines.max(1).to_string().len();
    let num_font = egui::FontId::monospace(font_size);
    let widest = ui.fonts(|f| {
        f.layout_no_wrap(
            "0".repeat(digits),
            num_font,
            egui::Color32::WHITE,
        )
        .size()
        .x
    });
    // 四位以内沿用原来的 21 px：多出的一点点会落进行号槽左边那 13 px 内边距里，
    // 观感没变，不值得为此把每份小文件的正文右移。五位起必须真加宽，
    // 否则首位被面板边缘裁掉——10000 显示成 0000 就是这么来的。
    if digits <= 4 {
        21.0
    } else {
        (widest + 8.0).max(21.0)
    }
}

/// 每帧行号槽要画的行：只返回看得见的那些，并算出它们属于文档第几行。
///
/// 为什么不用 line_of_char：那个函数是从文本开头一格一格数到目标位置，
/// 对 galley 的每一行都调一次就是 O(行数 × 文本长度)——2 万行实测单帧 5.8 秒。
/// galley 的 rows 是按文本顺序排的，并且每一行自己记着「末尾是不是换行」，
/// 顺着累加就是行号：O(行数)，与文本长度无关；看不见的行连碰都不碰。

/// 同 perf_editor_frame，另外返回这一帧里排版算了几次（未命中, 命中）。
#[cfg(test)]
pub(crate) fn perf_editor_frame_counted(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize, usize) {
    use std::sync::atomic::Ordering;
    LAYOUT_MISSES.store(0, Ordering::Relaxed);
    LAYOUT_HITS.store(0, Ordering::Relaxed);
    A_COUNT.store(0, Ordering::Relaxed);
    A_BYTES.store(0, Ordering::Relaxed);
    A_BIG.store(0, Ordering::Relaxed);
    A_BIG_LIMIT.store(text.len(), Ordering::Relaxed);
    let (ms, _) = perf_editor_frame(ctx, text, cache, big);
    let _ = (
        A_COUNT.load(Ordering::Relaxed),
        A_BYTES.load(Ordering::Relaxed),
    );
    (
        ms,
        LAYOUT_MISSES.load(Ordering::Relaxed),
        LAYOUT_HITS.load(Ordering::Relaxed),
    )
}

/// 跑一帧，返回（毫秒, 整段级分配次数, 这一帧分配的字节总数, 这一帧的分配次数）。
#[cfg(test)]
pub(crate) fn frame_with_alloc_probe(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize, usize, usize) {
    use std::sync::atomic::Ordering;
    A_COUNT.store(0, Ordering::Relaxed);
    A_BYTES.store(0, Ordering::Relaxed);
    A_BIG.store(0, Ordering::Relaxed);
    A_BIG_LIMIT.store(text.len(), Ordering::Relaxed);
    let (ms, _) = perf_editor_frame(ctx, text, cache, big);
    (
        ms,
        A_BIG.load(Ordering::Relaxed),
        A_BYTES.load(Ordering::Relaxed),
        A_COUNT.load(Ordering::Relaxed),
    )
}

/// 性能自检用：把真实的编辑器控件跑一帧，返回整帧毫秒数与可见行数。
#[cfg(test)]
pub(crate) fn perf_editor_frame(
    ctx: &egui::Context,
    text: &mut String,
    cache: GalleyCache,
    big: &Path,
) -> (f64, usize) {
    let mut input = egui::RawInput::default();
    input.screen_rect = Some(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(1440.0, 900.0),
    ));
    let mut visible = 0usize;
    let t = std::time::Instant::now();
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::both().show(ui, |ui| {
                let mut layouter =
                    layouter_for(Some(big.to_path_buf()), Palette::dark(), false, 11.0, cache.clone());
                let o = egui::TextEdit::multiline(text)
                    .font(egui::TextStyle::Monospace)
                    .code_editor()
                    .frame(false)
                    .desired_width(f32::INFINITY)
                    .desired_rows(28)
                    .layouter(&mut layouter)
                    .show(ui);
                visible = visible_gutter_rows(&o.galley, o.galley_pos.y, ui.clip_rect(), 0.0, 21.0)
                    .len();
            });
        });
    });
    (t.elapsed().as_secs_f64() * 1000.0, visible)
}
pub(crate) fn visible_gutter_rows(
    galley: &egui::Galley,
    galley_pos_y: f32,
    clip: egui::Rect,
    gutter_left: f32,
    gutter_w: f32,
) -> Vec<(usize, f32, f32)> {
    let mut out: Vec<(usize, f32, f32)> = Vec::new();
    let mut line = 1usize;
    for row in &galley.rows {
        let top = galley_pos_y + row.rect.top();
        let h = row.rect.height();
        if clip.intersects(egui::Rect::from_min_size(
            egui::pos2(gutter_left, top),
            egui::vec2(gutter_w, h),
        )) {
            out.push((line, top, h));
        }
        if row.ends_with_newline {
            line += 1;
        }
    }
    out
}
pub(crate) fn line_of_char(text: &str, idx: usize) -> usize {
    let mut line = 1;
    for (n, c) in text.chars().enumerate() {
        if n >= idx {
            break;
        }
        if c == '\n' {
            line += 1;
        }
    }
    line
}

/// 找出光标处（或光标前一格）括号的另一半。
/// 照 VS Code 的三层兜底：当前位置有括号就配它；没有就配光标所在的那对；都没有就找下一个括号。
pub(crate) fn find_matching_bracket(text: &str, caret: usize) -> Option<usize> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let is_open = |c: char| matches!(c, '(' | '[' | '{');
    let is_close = |c: char| matches!(c, ')' | ']' | '}');
    let pair_of = |c: char| match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    };

    // 候选起点：光标所在字符、光标前一格
    let mut start = None;
    for cand in [caret, caret.checked_sub(1).unwrap_or(0)] {
        if cand < chars.len() && (is_open(chars[cand]) || is_close(chars[cand])) {
            start = Some(cand);
            break;
        }
    }
    let start = start?;
    let ch = chars[start];
    let want = pair_of(ch)?;
    let forward = is_open(ch);
    let mut depth = 0usize;

    if forward {
        for i in start..chars.len() {
            let c = chars[i];
            if c == ch {
                depth += 1;
            } else if c == want {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    } else {
        let mut i = start + 1;
        while i > 0 {
            i -= 1;
            let c = chars[i];
            if c == ch {
                depth += 1;
            } else if c == want {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
    }
    None
}

/// 把光标放到字符下标 idx 处。
pub(crate) fn set_caret(ctx: &egui::Context, id: egui::Id, idx: usize) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            idx,
        ))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// 选中 a..b 这段字符。
pub(crate) fn set_caret_range(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(a),
            egui::text::CCursor::new(b),
        )));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}
