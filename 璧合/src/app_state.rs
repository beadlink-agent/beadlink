//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 右键菜单里要用项目根做「能不能删」的判断；闭包里直接读 self 会和可变借用打架，
    /// 所以给它一个只读入口。
    pub(crate) fn root_for_menu(&self) -> std::path::PathBuf {
        self.root.clone()
    }
    /// 当前选中的那个路径（不是目录）：树里选中的行原样返回。
    pub(crate) fn selected_path_or_active(&self) -> Option<std::path::PathBuf> {
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        let i = self.tree_sel?;
        match rows.get(i)? {
            TreeRow::Dir(p, _, _) => Some(p.clone()),
            TreeRow::File(p, _) => Some(p.clone()),
        }
    }
    /// 当前选中的那一行如果是目录就用它，是文件就用它所在目录；什么都没选就项目根。
    pub(crate) fn selected_dir_or_root(&self) -> std::path::PathBuf {
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        if let Some(i) = self.tree_sel {
            if let Some(row) = rows.get(i) {
                return match row {
                    TreeRow::Dir(p, _, _) => p.clone(),
                    TreeRow::File(p, _) => p
                        .parent()
                        .map(|x| x.to_path_buf())
                        .unwrap_or_else(|| self.root.clone()),
                };
            }
        }
        self.root.clone()
    }
    /// 主题：帧头统一应用，并按同一个进度插值。
    ///
    /// 三条要点，对应「切主题闪眼睛」的根：
    /// 1. 只在帧的最开头应用一次——绝不在画面画到一半时改 Visuals（那是同一帧新旧混用）；
    /// 2. 面板底、浮层底、文字、边框、选中色、控件五态、代码底、语法色、清屏色
    ///    全部按同一个 `t` 走，所以任何一帧都是自洽的一套中间色；
    /// 3. 插值在线性光里做（见 `mix_color`），深到浅的中段不发灰。
    pub(crate) fn apply_theme(&mut self, ctx: &egui::Context) {
        const DUR: f32 = 0.40;
        if let Some((from, to, started)) = self.theme_anim {
            // 「减少动态」开着就直接到终点：置 1，不是缩短时长（WCAG 2.3.3 要的是「关掉」）
            let p = if self.cfg.reduce_motion {
                1.0
            } else {
                (started.elapsed().as_secs_f32() / DUR).clamp(0.0, 1.0)
            };
            // 先缓后缓：起手和收尾都慢。切换是「看得懂的变化」，不是「要抓住眼球的变化」
            let eased = p * p * (3.0 - 2.0 * p);
            self.theme_t = from + (to - from) * eased;
            if p >= 1.0 {
                self.theme_t = to;
                self.theme_anim = None;
                // 过渡期间点的那几下：目标早就是最新的，这里补一段走向它，不叠第二层
                let want = if self.dark_mode { 1.0 } else { 0.0 };
                if (want - self.theme_t).abs() > 0.001 {
                    self.theme_anim = Some((self.theme_t, want, std::time::Instant::now()));
                }
            } else {
                // 只有过渡期间才连续重绘；静止时不刷帧
                ctx.request_repaint();
            }
        }
        // 自检用：每个动画帧记一行 t，用来回答「连切二十次有没有跳变、有没有叠层」
        if self.theme_anim.is_some() {
            if let Ok(path) = std::env::var("BIHE_THEME_LOG") {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let seg = self.theme_anim.map(|a| a.1).unwrap_or(-1.0);
                    let _ = writeln!(f, "THEME t={:.4} seg_to={:.1} want={}", self.theme_t, seg, if self.dark_mode { 1 } else { 0 });
                }
            }
        }
        self.pal = Palette::mix(self.theme_t);
        if let (Some(l), Some(d)) = (self.light_visuals.as_ref(), self.dark_visuals.as_ref()) {
            let v = mix_visuals(l, d, self.theme_t);
            ctx.set_visuals(v);
        }
    }
    /// 读一次「谁在改这个文件」的状态文件，一秒最多一次。
    ///
    /// 四条约束都在这里：**不许每帧读盘**（按秒节流）、**不许缓存旧状态**（文件删了、
    /// 清空了、读坏了都立刻清空）、同一文件多人写**只认最后那条**（后写的覆盖前一条，
    /// 不做队列——它是状态，不是消息）、路径不匹配就当作没人。
    pub(crate) fn poll_agent_activity(&mut self, ctx: &egui::Context) {
        // 界面空闲时不会重绘，也就不会再来读。要让提示「两秒内出现」，得自己约下一次：
        // 一秒叫醒一次，代价是一秒一帧；比起「鼠标不动提示就不出来」，这一帧值得。
        ctx.request_repaint_after(std::time::Duration::from_millis(1000));
        if let Some(t) = self.agent_act_at {
            if t.elapsed().as_millis() < 1000 {
                return;
            }
        }
        self.agent_act_at = Some(std::time::Instant::now());
        // 读不到（文件不在、没权限）就是空：当没人，不留旧值
        let raw = std::fs::read_to_string(agent_activity_path()).unwrap_or_default();
        if raw == self.agent_act_raw {
            return;
        }
        self.agent_act_raw = raw;
        self.agent_act = parse_agent_activity(&self.agent_act_raw);
    }
    /// 当前这个文件有没有人在改：路径不匹配就当没有。
    pub(crate) fn agent_note_for(&self, path: &std::path::Path) -> Option<(String, String)> {
        let a = self.agent_act.as_ref()?;
        if !same_file_path(&a.path, path) {
            return None;
        }
        Some((a.who.clone(), a.what.clone()))
    }
    /// 把树的展开状态与选中行落盘。按秒节流：连按方向键不该每次都写盘。
    pub(crate) fn persist_tree_state(&mut self) {
        if let Some(t) = self.tree_state_at {
            if t.elapsed().as_secs_f32() < 1.0 {
                return;
            }
        }
        self.tree_state_at = Some(std::time::Instant::now());
        self.cfg.tree_collapsed_dirs = self
            .collapsed_dirs
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        self.cfg.tree_sel = self
            .selected_path_or_active()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        // 量一下这一次落盘要多久，答案是「跟标签数有没有关系」的证据。
        // 一秒一次节流之外还会写整份配置（含 last_files），所以标签多了会不会变慢要实测。
        let t_save = std::time::Instant::now();
        match secret::save(&self.cfg) {
            Ok(()) => tree_log(&format!(
                "TREE_STATE saved collapsed={} sel={} tabs={} ms={:.2}",
                self.cfg.tree_collapsed_dirs.len(),
                self.cfg.tree_sel,
                self.tabs.len(),
                t_save.elapsed().as_secs_f64() * 1000.0
            )),
            Err(e) => tree_log(&format!(
                "TREE_STATE save_failed {e} path={}",
                secret::config_path().display()
            )),
        }
    }
    /// 后台扫盘：窗口先出来，清单扫完再填。只给启动用——
    /// 建完文件/目录那些地方紧接着要用新清单，那里仍是同步的 refresh()。
    pub(crate) fn start_scan_async(&mut self) {
        let root = self.root.clone();
        let process_dirs = self.cfg.list_process_dirs;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut files = Vec::new();
            let mut dirs = Vec::new();
            walk_all(&root, &mut files, &mut dirs, process_dirs);
            let _ = tx.send((files, dirs));
        });
        self.scan_rx = Some(rx);
        self.status = "正在列目录…".into();
    }
    /// 每帧看一眼后台扫盘的结果；拿到了就填进树，并让树的行缓存失效。
    pub(crate) fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.scan_rx else { return };
        match rx.try_recv() {
            Ok((files, dirs)) => {
                let n = files.len();
                self.files = files;
                self.dirs = dirs;
                self.files_gen = self.files_gen.wrapping_add(1);
                self.tree_key = None;
                self.scan_rx = None;
                self.cmds = load_project_cmds(&self.root);
                self.refresh_git();
                // 扫描完成这句不许盖掉选中行的路径：恢复出来的选中行就在这一帧之前刚写好状态栏
                if self.tree_sel.is_none() {
                    self.status = format!("列目录完成：{n} 个文件");
                }
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                // 还没扫完：接着要帧，扫完那一刻才能立刻填上
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.scan_rx = None;
                self.status = "列目录失败了，按顶栏刷新再试".into();
            }
        }
    }
    /// 开浮层：先把其它浮层收起来，再开这一个。浮层不许叠着。
    pub(crate) fn raise(&mut self, which: Overlay) {
        if which != Overlay::QuickOpen {
            self.quick_open = false;
        }
        if which != Overlay::Settings {
            self.show_settings = false;
        }
        if which != Overlay::Dialog {
            self.dialog.open = false;
        }
        if which != Overlay::Replace {
            self.replace_open = false;
        }
        // 草稿提示是启动时那次询问：只要别的浮层要出来，它就退位。
        // 数据还在草稿目录里，下次打开同一个文件照样会问。
        if which != Overlay::Drafts {
            self.drafts_closed = true;
        }
    }
    /// 当前文件的符号树（带缓存：文本没变就不重新解析——大文件每帧重算会卡）。
    pub(crate) fn outline_symbols(&mut self) -> (Vec<outline::Sym>, outline::SymSource) {
        let Some(d) = self.tabs.get(self.active) else {
            return (Vec::new(), outline::SymSource::Tree);
        };
        // 文本指纹（FNV-1a）：比「指向同一个 String」可靠——原地改内容地址不变。
        let mut h: u64 = 0xcbf29ce484222325;
        for b in d.text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        if let Some((p, ph, syms, src)) = &self.outline_cache {
            if p == &d.path && *ph == h {
                return (syms.clone(), *src);
            }
        }
        let (syms, src) = outline::parse_symbols(&d.path, &d.text);
        self.outline_cache = Some((d.path.clone(), h, syms.clone(), src));
        (syms, src)
    }
    /// 光标在第几行（1 起）。拿不到（还没点过编辑器）就返回 None。
    pub(crate) fn cursor_line_of(&self, ctx: &egui::Context) -> Option<usize> {
        let id = self.editor_id?;
        let st = egui::text_edit::TextEditState::load(ctx, id)?;
        let range = st.cursor.char_range()?;
        let idx = range.primary.index;
        let d = self.tabs.get(self.active)?;
        let mut line = 1usize;
        for (n, ch) in d.text.chars().enumerate() {
            if n >= idx {
                break;
            }
            if ch == '\n' {
                line += 1;
            }
        }
        Some(line)
    }
}
