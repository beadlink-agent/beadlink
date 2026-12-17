//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 跳到与光标处配对的括号。
    pub(crate) fn jump_to_bracket(&mut self, ctx: &egui::Context) {
        let Some(id) = self.editor_id else {
            self.status = "先点一下编辑器".into();
            return;
        };
        let caret = egui::text_edit::TextEditState::load(ctx, id)
            .and_then(|s| s.cursor.char_range().map(|r| r.primary.index))
            .unwrap_or(0);
        let Some(d) = self.tabs.get(self.active) else { return };
        match find_matching_bracket(&d.text, caret) {
            Some(i) => {
                set_caret(ctx, id, i);
                let line = line_of_char(&d.text, i);
                self.status = format!("跳到配对的括号（第 {line} 行）");
            }
            None => self.status = "这一处没有可配对的括号".into(),
        }
    }
    /// 把光标挪到指定行（1 起）。行号是按字符算的，所以先把前面的行长度加起来。
    pub(crate) fn jump_to_line(&mut self, ctx: &egui::Context, line: usize) {
        let Some(id) = self.editor_id else {
            self.status = "先点一下编辑器，再跳行".into();
            return;
        };
        let Some(d) = self.tabs.get(self.active) else { return };
        let idx = line_start_char(&d.text, line);
        let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
                idx,
            ))));
        state.store(ctx, id);
        ctx.memory_mut(|m| m.request_focus(id));
        // 只改光标还不够：长文件里目标行可能早就在屏幕外，看起来就像没跳。
        // 浏览器/编辑器都是「光标到哪，视图跟到哪」——记下目标行，等编辑器排版出来
        // 在滚动区里把那一行滚到正中（见 update_editor.rs 里消费它的地方）。
        self.scroll_to_line = Some(line);
        ctx.request_repaint();
        self.status = format!("已跳到第 {line} 行");
    }
    /// 当前文件里替换。`all` 为真就全换，否则从光标处换下一处。
    /// 动手前把「旧全文 + 光标」喂给 egui 自己的撤销器：这样替换之后按 Ctrl+Z
    /// 走的是编辑器原本那条撤销链，不需要我们再写一套。
    pub(crate) fn replace_in_doc(&mut self, ctx: &egui::Context, needle: &str, repl: &str, all: bool) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let Some(d) = self.tabs.get_mut(self.active) else { return 0 };
        let old_text = d.text.clone();
        let (new_text, done) = replace_text(&old_text, needle, repl, all);
        if done == 0 {
            return 0;
        }
        if let Some(id) = self.editor_id {
            let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            let range = st.cursor.char_range();
            if let Some(range) = range {
                st.undoer()
                    .feed_state(ctx.input(|i| i.time), &(range, old_text.clone()));
            }
            st.store(ctx, id);
        }
        d.text = new_text;
        d.dirty = d.text != d.saved;
        done
    }
    pub(crate) fn do_find(&mut self, ctx: &egui::Context) {
        let q = self.find_query.clone();
        self.find_hits.clear();
        self.find_idx = 0;
        if q.is_empty() {
            self.find_info.clear();
            return;
        }
        let Some(d) = self.tabs.get(self.active) else { return };
        self.find_hits = d
            .text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(&q))
            .map(|(i, _)| i + 1)
            .collect();
        self.find_info = if self.find_hits.is_empty() {
            "没有匹配".into()
        } else {
            format!("共 {} 处", self.find_hits.len())
        };
        if let Some(&line) = self.find_hits.first() {
            self.jump_to_line(ctx, line);
        }
    }
    pub(crate) fn next_hit(&mut self, ctx: &egui::Context) {
        if self.find_hits.is_empty() {
            return;
        }
        self.find_idx = (self.find_idx + 1) % self.find_hits.len();
        let line = self.find_hits[self.find_idx];
        self.jump_to_line(ctx, line);
        self.find_info = format!("第 {}/{} 处（第 {line} 行）", self.find_idx + 1, self.find_hits.len());
    }
}
