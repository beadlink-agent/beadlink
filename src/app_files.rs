//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 另存为：写到新路径，原文件一个字不动。写成功才把标签指向新文件。
    pub(crate) fn save_as(&mut self, rel: &str) -> Result<(), String> {
        let target = new_dir_target(&self.root, &self.root.clone(), rel)?;
        let Some(d) = self.tabs.get_mut(self.active) else {
            return Err("没有打开的文件".into());
        };
        if let Some(parent) = target.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let bytes = encode_text(&d.text, d.enc, d.eol)?;
        std::fs::write(&target, &bytes).map_err(|e| format!("写不进去：{e}"))?;
        d.path = target.clone();
        d.saved = d.text.clone();
        d.dirty = false;
        d.disk_hash = file_hash(&target);
        d.disk_fp = disk_fp(&target);
        drop_draft(&target);
        self.refresh();
        self.status = format!("已另存为 {}", target.display());
        Ok(())
    }
    /// 全部保存：把每个脏标签都写回它自己的文件。返回（成功数, 失败描述）。
    pub(crate) fn save_all(&mut self) -> (usize, Vec<String>) {
        let mut ok = 0usize;
        let mut bad: Vec<String> = Vec::new();
        for d in self.tabs.iter_mut() {
            if !d.dirty {
                continue;
            }
            match std::fs::write(&d.path, &d.text) {
                Ok(_) => {
                    d.saved = d.text.clone();
                    d.dirty = false;
                    d.disk_hash = file_hash(&d.path);
                    d.disk_fp = disk_fp(&d.path);
                    drop_draft(&d.path);
                    ok += 1;
                }
                Err(e) => bad.push(format!("{}：{e}", d.path.display())),
            }
        }
        self.draft_hash = None;
        (ok, bad)
    }
    pub(crate) fn refresh(&mut self) {
        self.files_gen = self.files_gen.wrapping_add(1);
        let mut out = Vec::new();
        let mut dout = Vec::new();
        walk_all(&self.root, &mut out, &mut dout, self.cfg.list_process_dirs);
        self.files = out;
        self.dirs = dout;
        self.cmds = load_project_cmds(&self.root);
        self.refresh_git();
    }
    pub(crate) fn doc(&mut self) -> Option<&mut Doc> {
        self.tabs.get_mut(self.active)
    }
    pub(crate) fn open(&mut self, path: PathBuf) {
        self.prov_dirty = true;
        if let Some(i) = tab_of(&self.tabs, &path) {
            self.active = i;
            self.save_session();
            return;
        }
        match Doc::load(path.clone()) {
            Some(d) => {
                // 大文件：先让这一帧过去，窗口与骨架先出来，整篇排版留到下一帧再做。
                // 不这么做的话，打开 2 万行的文件会有一帧两百多毫秒什么都不画。
                if d.text.lines().count() > DEGRADE_HIGHLIGHT_LINES {
                    self.defer_paint = true;
                }
                self.tabs.push(d);
                self.active = self.tabs.len() - 1;
                // 打开的文件不在文件树那个根里，就把树切到它所在的项目：
                // 不切的话左边列的是别的目录，「文件 N 个」和正在看的文件对不上，
                // 筛选框里也搜不到手里这个文件。
                let mut switched: Option<std::path::PathBuf> = None;
                if !path.starts_with(&self.root) {
                    if let Some(new_root) = project_root_for(&path) {
                        if new_root != self.root {
                            self.root = new_root;
                            self.refresh();
                            switched = Some(self.root.clone());
                        }
                    }
                }
                // 状态栏只放相对项目根的路径：绝对路径一眼看不完，还把状态栏撑长
                let shown = path
                    .strip_prefix(&self.root)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                self.cfg.recent.retain(|p| p != &path.display().to_string());
                self.cfg.recent.insert(0, path.display().to_string());
                self.cfg.recent.truncate(10);
                self.status = match switched {
                    Some(r) => format!("已打开 {}；文件树跟着切到 {}", shown, r.display()),
                    None => format!("已打开 {}", shown),
                };
                self.check = CheckResult::default();
            }
            None => self.status = "读不了这个文件".into(),
        }
        self.save_session();
    }
    /// 把「现在开着哪些文件、停在哪一个、文件栏什么状态」写回配置。
    /// 每次开/关文件、收起/展开文件栏时调用：文件很小，不必等退出再存。
    pub(crate) fn save_session(&mut self) {
        self.cfg.last_files = self
            .tabs
            .iter()
            .map(|d| d.path.display().to_string())
            .collect();
        self.cfg.last_active = self.active;
        self.cfg.tree_w = self.tree_w;
        self.cfg.tree_collapsed = self.tree_collapsed;
        self.cfg.last_root = self.root.display().to_string();
        // 存不下就说出来：以前这里是 let _ =，写失败跟写成功长得一模一样，
        // 于是「恢复上次会话」坏了只能靠猜。
        if let Err(e) = secret::save(&self.cfg) {
            self.status = format!("会话没存下：{e}（{}）", secret::config_path().display());
        }
    }
    pub(crate) fn close_tab(&mut self, idx: usize) {
        // 有未保存内容就先问，别一声不响把改动扔掉
        if self.tabs.get(idx).map(|d| d.dirty).unwrap_or(false) {
            self.pending_close = Some(CloseAsk::Tab(idx));
            return;
        }
        self.close_tab_now(idx);
    }
    pub(crate) fn close_tab_now(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.tabs.remove(idx);
            if self.active >= self.tabs.len() && !self.tabs.is_empty() {
                self.active = self.tabs.len() - 1;
            }
        }
        // 标签全关了，挂在屏上的浮层就失去对象了（跳到行指向「本文件」，
        // 替换指向当前文件）。留着它就是在问一个不存在的文件，收掉。
        if self.tabs.is_empty() {
            self.dialog.open = false;
            self.replace_open = false;
        }
        self.save_session();
    }
    /// 字号改了立刻存进配置，下次打开还是这个大小。
    pub(crate) fn save_font(&mut self) {
        match secret::save(&self.cfg) {
            Ok(_) => self.status = format!("字号 {}", self.cfg.font_or_default()),
            Err(e) => self.status = format!("字号改了，但没存进配置：{e}"),
        }
    }
    /// 行操作落地：换文本、把旧全文喂进撤销器、保住选区，三件行操作共用这一段。
    /// 撤销逻辑只写一处——写漏一个入口，等于那条操作没有撤销。
    pub(crate) fn apply_edit(
        &mut self,
        ctx: &egui::Context,
        new_text: String,
        new_sel: Option<(usize, usize)>,
        msg: &str,
    ) {
        let editor_id = self.editor_id;
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        if new_text == d.text {
            self.status = msg.into();
            return;
        }
        let old_text = d.text.clone();
        let old_text_snapshot = old_text.clone();
        let old_sel_value = self.last_sel.unwrap_or((0, 0));
        if let Some(id) = editor_id {
            let mut st = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
            if let Some(range) = st.cursor.char_range() {
                st.undoer()
                    .feed_state(ctx.input(|i| i.time), &(range, old_text));
            }
            st.store(ctx, id);
        }
        // 换之前先记一笔，Ctrl+Z 才回得来（egui 自己的 Undoer 对整段替换不落点）
        self.prog_undo
            .push((d.path.clone(), old_text_snapshot, old_sel_value));
        if self.prog_undo.len() > 100 {
            self.prog_undo.remove(0);
        }
        d.text = new_text;
        d.dirty = d.text != d.saved;
        if let Some(r) = new_sel {
            self.last_sel = Some(r);
        }
        // 焦点还给编辑器：Ctrl+Z 是 TextEdit 自己在处理，焦点不在它身上就按不动。
        // 行操作按完焦点丢了，撤销键落空——真机上就是「删掉一行后 Ctrl+Z 没反应」。
        if let Some(id) = editor_id {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.status = msg.into();
    }
    /// 换编码：只改「保存时用哪种编码」，不动内存里的文本。
    /// 判错乱码时不用它纠正——点顶栏「从磁盘重读当前文件」，reload() 会按这里选的编码重新解。
    /// 反过来说，转码（GBK 读进来、UTF-8 存出去）就是「改标记 + 保存」，中间不能重读，
    /// 重读会把已经正确的内容按新编码再解一遍，直接解成乱码。
    pub(crate) fn switch_enc(&mut self, want: TextEnc) {
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        d.enc = want;
        let label = want.label();
        self.status = if d.dirty {
            format!("编码改成 {label}，保存时按它写出去")
        } else {
            format!("保存将按 {label} 写；判错了就点顶栏「从磁盘重读当前文件」")
        };
    }
    /// 换换行符：纯标记，保存时才写出去；所以标脏，别让人以为已经落了盘。
    pub(crate) fn switch_eol(&mut self, want: Eol) {
        let Some(d) = self.tabs.get_mut(self.active) else {
            self.status = "先打开一个文件".into();
            return;
        };
        d.eol = want;
        d.dirty = true;
        let label = want.label();
        self.status = format!("换行改成 {label}，保存后磁盘上才是这个");
    }
    /// 保存。带基线校验：如果这段内容是 AI 生成的，落盘前要确认磁盘上那份
    /// 在生成期间没被别人改过——改过就拒绝，免得把别人的改动一键盖掉。
    pub(crate) fn save(&mut self) {

        let Some(d) = self.tabs.get_mut(self.active) else { return };
        let path = d.path.clone();
        if let Some(base) = d.base {
            if file_hash(&path) != Some(base) {
                self.status =
                    "文件在生成期间被别的程序改过，这次不落盘。点「重读」看清当前内容再决定。"
                        .into();
                return;
            }
        }
        // 磁盘上那一版还是我们认识的那一版吗？不是就停手，别覆盖别人的编辑。
        if let Some(known) = d.disk_hash {
            if file_hash(&path) != Some(known) {
                self.status = format!(
                    "{} 在磁盘上被别的程序改过了，这次没保存。点「重读」看当前内容，确认后再保存。",
                    path.file_name().and_then(|s| s.to_str()).unwrap_or("这个文件")
                );
                return;
            }
        }
        // 先写临时文件再换名：写到一半断电/被杀，原文件不会变成半截。
        let tmp = path.with_extension("bihe-tmp");
        let bytes = match encode_text(&d.text, d.enc, d.eol) {
            Ok(b) => b,
            Err(e) => {
                self.status = format!("保存失败：内容按 {} 写不出来（{e}）", d.enc.label());
                return;
            }
        };
        if let Err(e) = std::fs::write(&tmp, &bytes) {
            self.status = format!(
                "保存失败：写临时文件 {} 时出错（{e}）。改动还在编辑器里，没丢。",
                tmp.display()
            );
            return;
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            self.status = format!(
                "保存失败：替换 {} 时出错（{e}）。改动还在编辑器里，没丢。",
                path.display()
            );
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        d.saved = d.text.clone();
        d.dirty = false;
        d.base = None;
        d.disk_hash = file_hash(&path);
        d.disk_fp = disk_fp(&path);
        // 存住了，草稿就没用了：留着下次开机会白问一句
        drop_draft(&path);
        self.draft_hash = None;
        self.check = run_check(&path);
        // 检查没过就把「问题」那一栏顶起来——这时候用户想看的正是那几行错。
        // 检查通过不主动开：以前存一次盘弹一块板子出来，看代码的人得先去关它。
        if self.check.ran && !self.check.ok {
            self.bottom = Some(BottomView::Problems);
        }
        self.status = if !self.check.ran {
            "已保存（这种文件没有检查命令）".into()
        } else if self.check.ok {
            "已保存，检查通过".into()
        } else {
            "已保存，但检查没通过".into()
        };
    }
    /// 从磁盘重读当前文件，丢掉编辑器里的改动。基线冲突时用它对齐。
    pub(crate) fn reload(&mut self) {
        let Some(d) = self.tabs.get_mut(self.active) else { return };
        match std::fs::read(&d.path) {
            Ok(bytes) => {
                let (t, enc, eol) = decode_bytes(&bytes, Some(d.enc));
                d.enc = enc;
                d.eol = eol;
                d.text = t.clone();
                d.saved = t;
                d.dirty = false;
                d.base = None;
                d.disk_hash = file_hash(&d.path);
                d.disk_fp = disk_fp(&d.path);
                d.external = false;
                self.status = "已从磁盘重读".into();
            }
            Err(e) => self.status = format!("读不出来：{e}"),
        }
    }
}
