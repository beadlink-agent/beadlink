//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 流结束后解析多文件结果，并记下每个文件此刻的磁盘哈希当基线。
    pub(crate) fn collect_proposals(&mut self) {
        self.proposals = parse_proposals(&self.ai_out);
        for p in &mut self.proposals {
            if let Some(abs) = safe_rel_path(&self.root, &p.path) {
                p.base = file_hash(&abs);
            }
        }
    }
    /// 应用其中一份。三道关：路径必须在工作区且已存在、基线必须没变、只写进编辑器不落盘。
    pub(crate) fn apply_proposal(&mut self, idx: usize) {
        let Some(p) = self.proposals.get(idx) else { return };
        let (rel, code, base) = (p.path.clone(), p.code.clone(), p.base);
        let Some(abs) = safe_rel_path(&self.root, &rel) else {
            self.status = format!("{rel} 不在工作区里或不是已存在的文件，这一份不动");
            return;
        };
        if let Some(b) = base {
            if file_hash(&abs) != Some(b) {
                self.status = format!("{rel} 在生成期间被别的程序改过，这一份不应用");
                return;
            }
        }
        self.open(abs.clone());
        let Some(i) = self.tabs.iter().position(|d| d.path == abs) else {
            self.status = format!("{rel} 打不开，这一份不动");
            return;
        };
        self.tabs[i].text = code;
        self.tabs[i].dirty = self.tabs[i].text != self.tabs[i].saved;
        self.tabs[i].base = base;
        self.active = i;
        let lines = self.tabs[i].text.lines().count().max(1);
        record_ai_lines(&self.root, &rel_key(&abs, &self.root), 1, lines);
        if let Some(p) = self.proposals.get_mut(idx) {
            p.applied = true;
        }
        self.prov_dirty = true;
        self.status = format!("{rel} 已写进编辑器（未落盘，Ctrl+S 才存）");
    }
    /// 在后台线程发一次最小请求，验证地址、密钥、模型三样都对。
    pub(crate) fn test_ai(&mut self, ctx: &egui::Context) {
        if self.api_key.is_empty() {
            self.ai_test_out = "还没密钥可用，先在上面填一次。".into();
            return;
        }
        let mut cfg = self.cfg.clone();
        cfg.api_base = self.base_input.trim().to_string();
        cfg.model = self.model_input.trim().to_string();
        let key = self.api_key.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = ai::ask(&cfg, &key, "你在做连通性测试。", "只回一个字：好");
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.ai_test_rx = Some(rx);
        self.ai_test_out = "正在测试…".into();
    }
    /// 把编辑器当前选区换算成行范围，填进「行范围」输入框。
    pub(crate) fn fill_lines_from_sel(&mut self) {
        let Some(d) = self.tabs.get(self.active) else { return };
        let Some((a, b)) = self.last_sel else {
            self.ai_lines = format!("1-{}", d.text.lines().count().max(1));
            return;
        };
        let text = &d.text;
        let from = line_of_char(text, a);
        let to = line_of_char(text, b);
        self.ai_lines = if from == to {
            format!("{from}")
        } else {
            format!("{from}-{to}")
        };
    }
    /// 拼出这次要发给模型的东西。行范围写错就当整个文件；修改模式没写要求就不发。
    pub(crate) fn ai_prompt(&self) -> Option<(String, String, usize, usize)> {
        let d = self.tabs.get(self.active)?;
        let (from, to) = match parse_line_range(&self.ai_lines) {
            Some(r) => r,
            None => (1, d.text.lines().count().max(1)),
        };
        let code = slice_by_lines(&d.text, from, to);
        if code.trim().is_empty() {
            return None;
        }
        let rel = d
            .path
            .strip_prefix(&self.root)
            .unwrap_or(&d.path)
            .display()
            .to_string();
        let system = match self.ai_task {
            AiTask::Explain => {
                "你在向一个正在学编程的开发者解释代码。用简体中文书面语，直接说这段代码在做什么、关键在哪、哪里可能出问题。不复述代码，不客套。"
            }
            AiTask::Annotate => {
                "你在给代码补注释。只输出补好注释的完整代码，整段用 ``` 围起来，不要解释。注释用简体中文，写清为什么这么做，不要复述语句本身。"
            }
            AiTask::Edit => {
                "你在按用户要求改代码。只输出结果，不要解释。每个要改的文件用一行「### 文件: 相对路径」开头，紧接着一个 ``` 围起来的完整文件内容；不要新建文件，不要把多个文件塞进同一个代码块。"
            }
        };
        let mut user = format!("文件：{rel}\n第 {from}–{to} 行\n\n```\n{code}\n```\n");
        if self.ai_task == AiTask::Edit {
            let inst = self.ai_inst.trim();
            if inst.is_empty() {
                return None;
            }
            user.push_str(&format!("\n要求：{inst}\n"));
        }
        Some((system.to_string(), user, from, to))
    }
    pub(crate) fn start_ai(&mut self, ctx: &egui::Context) {
        if self.ai_stream.is_some() {
            return;
        }
        let Some((system, user, _, _)) = self.ai_prompt() else {
            self.ai_state = AiState::Failed(
                "没有可处理的代码：先打开文件、确认行范围；修改模式下还要写清要求。".into(),
            );
            return;
        };
        let cfg = self.cfg.clone();
        let key = self.api_key.clone();
        // 记下开始生成那一刻磁盘上的样子，落盘前拿它比对，防止盖掉别人的改动。
        if let Some(d) = self.tabs.get_mut(self.active) {
            d.base = file_hash(&d.path);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            ai::ask_stream(&cfg, &key, &system, &user, tx, stop2);
        });
        self.ai_out.clear();
        self.proposals.clear();
        self.ai_state = AiState::Streaming;
        self.ai_stream = Some((rx, stop));
        ctx.request_repaint();
    }
    /// 按当前选区（没有选区就用整个文件）直接开一次 AI 任务。快捷键走这里。
    pub(crate) fn start_ai_on_selection(&mut self, ctx: &egui::Context, task: AiTask) {
        self.right = Some(RightView::Ai);
        self.ai_task = task;
        self.fill_lines_from_sel();
        self.start_ai(ctx);
    }
    pub(crate) fn stop_ai(&mut self) {
        if let Some((_, stop)) = &self.ai_stream {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.ai_state = AiState::Stopped;
    }
    /// 把结果写进编辑器（不落盘）。优先取回复里的第一段代码块。
    pub(crate) fn apply_ai(&mut self) {
        let Some((from, to)) = parse_line_range(&self.ai_lines) else {
            self.ai_state = AiState::Failed("行范围填得不对，没法替换。".into());
            return;
        };
        let code = extract_code_block(&self.ai_out).unwrap_or_else(|| self.ai_out.clone());
        if code.trim().is_empty() {
            self.ai_state = AiState::Failed("还没有结果可应用。".into());
            return;
        }
        let Some(d) = self.tabs.get_mut(self.active) else { return };
        let new_text = replace_lines(&d.text, from, to, &code);
        if new_text == d.text {
            self.ai_state = AiState::Failed("替换后没有变化，检查一下行范围。".into());
            return;
        }
        let rel = rel_key(&d.path, &self.root);
        d.text = new_text;
        d.dirty = d.text != d.saved;
        let recorded = record_ai_lines(&self.root, &rel, from, to);
        self.prov_dirty = true;
        self.status = if recorded {
            format!("AI 结果已写进编辑器（第 {from}–{to} 行），Ctrl+S 才落盘")
        } else {
            format!("AI 结果已写进编辑器（第 {from}–{to} 行），但来源记录没存下，别忘了这一处是 AI 改的")
        };
    }
}
