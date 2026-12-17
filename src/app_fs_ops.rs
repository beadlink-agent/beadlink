//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 弹删除确认。项目根直接拒绝，菜单那边已经灰掉了，这里再兜一层。
    pub(crate) fn ask_delete(&mut self, path: std::path::PathBuf) {
        if let Err(e) = may_delete(&self.root, &path) {
            self.status = e;
            return;
        }
        let is_dir = path.is_dir();
        let items = if is_dir { dir_item_count(&path) } else { 0 };
        self.confirm_delete = Some(DelAsk { path, is_dir, items });
    }
    /// 真删：先关掉指向它的标签，再移回收站（失败就硬删），最后刷新树。
    pub(crate) fn delete_now(&mut self, ask: &DelAsk) {
        let path = ask.path.clone();
        // 指向被删对象的标签先关掉：文件夹要连它下面打开的文件一起关
        self.tabs
            .retain(|d| !(d.path == path || (ask.is_dir && d.path.starts_with(&path))));
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        let r = move_to_recycle_bin(&path).or_else(|_| {
            if path.is_dir() {
                std::fs::remove_dir_all(&path).map_err(|e| e.to_string())
            } else {
                std::fs::remove_file(&path).map_err(|e| e.to_string())
            }
        });
        match r {
            Ok(_) => {
                self.refresh();
                self.status = format!(
                    "已删除{}",
                    if ask.is_dir { "文件夹" } else { "文件" }
                );
            }
            Err(e) => self.status = format!("删不掉：{e}"),
        }
    }
    /// 打开「新建文件夹」对话框。工具栏与右键菜单都走这里，只有一份。
    pub(crate) fn open_new_dir_dialog(&mut self, parent: std::path::PathBuf) {
        self.raise(Overlay::Dialog);
        self.dialog = FileDialog {
            open: true,
            kind: DlgKind::NewDir,
            value: String::new(),
            hint: format!(
                "建在 {}（可以写相对路径，如 docs/notes）",
                parent.strip_prefix(&self.root).unwrap_or(&parent).display()
            ),
            err: None,
        };
        self.dialog_parent = Some(parent);
        self.dialog_focus = true;
    }
    /// 在当前选中的目录（没选就是根）里建一个文件夹。名字不合法就把原因交回去，
    /// 不静默失败、也不在磁盘上留下半个东西。
    pub(crate) fn create_dir_here(&mut self, parent: std::path::PathBuf, name: &str) -> Result<std::path::PathBuf, String> {
        let target = new_dir_target(&self.root, &parent, name)?;
        std::fs::create_dir_all(&target).map_err(|e| format!("建不出来：{e}"))?;
        // 一路上的父目录都展开，否则新目录会藏在收起的文件夹里看不见
        let mut d = target.parent().map(|p| p.to_path_buf());
        while let Some(p) = d {
            self.collapsed_dirs.remove(&p);
            if p == self.root {
                break;
            }
            d = p.parent().map(|x| x.to_path_buf());
        }
        self.tree_filter.clear();
        self.refresh();
        // 刷新之后把选中态落到新目录那一行
        let rows = build_tree_rows(&self.root, &self.files, &self.dirs, &self.collapsed_dirs);
        self.tree_sel = rows.iter().position(|r| match r {
            TreeRow::Dir(p, _, _) => *p == target,
            TreeRow::File(_, _) => false,
        });
        self.tree_focus = true;
        self.tree_scroll_to_sel = true;
        self.status = format!(
            "已建文件夹 {}",
            target.strip_prefix(&self.root).unwrap_or(&target).display()
        );
        Ok(target)
    }
    /// 新建文件对话框，指定建在哪个目录下（右键菜单用；顶栏那条建在根）。
    pub(crate) fn open_new_file_dialog(&mut self, parent: PathBuf) {
        self.raise(Overlay::Dialog);
        self.dialog = FileDialog {
            open: true,
            kind: DlgKind::New,
            value: String::new(),
            hint: format!(
                "建在 {}（可以写相对路径，如 src/app/main.rs）",
                parent
                    .strip_prefix(&self.root)
                    .unwrap_or(&parent)
                    .display()
            ),
            err: None,
        };
        self.dialog_parent = Some(parent);
        self.dialog_focus = true;
    }
    pub(crate) fn create_file(&mut self, name: &str) {
        let parent = self
            .dialog_parent
            .clone()
            .unwrap_or_else(|| self.root.clone());
        let path = match new_dir_target(&self.root, &parent, name) {
            Ok(p) => p,
            Err(e) => {
                self.status = e.clone();
                self.dialog.err = Some(e);
                return;
            }
        };
        if path.exists() {
            self.status = "同名文件已存在".into();
            return;
        }
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&path, "") {
            Ok(_) => {
                self.refresh();
                self.open(path);
                self.status = format!("已新建 {name}");
            }
            Err(e) => self.status = format!("建不了：{e}"),
        }
    }
    pub(crate) fn rename_file(&mut self, from: &Path, name: &str) {
        let to = from.with_file_name(name);
        if to.exists() {
            self.status = "目标文件名已存在".into();
            return;
        }
        match std::fs::rename(from, &to) {
            Ok(_) => {
                for d in &mut self.tabs {
                    if d.path == from {
                        d.path = to.clone();
                    }
                }
                self.refresh();
                self.status = format!("已重命名为 {name}");
            }
            Err(e) => self.status = format!("改不了名：{e}"),
        }
    }
}
