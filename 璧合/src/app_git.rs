//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 读某个文件相对 HEAD 的 diff。未跟踪的新文件用 --no-index 跟空文件比。
    pub(crate) fn load_diff(&mut self, rel: &str) {
        self.git_diff_path = rel.to_string();
        let out = no_window(std::process::Command::new("git"))
            .args(["diff", "--no-color", "--", rel])
            .current_dir(&self.root)
            .output();
        let mut text = match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
            Err(e) => format!("跑不起来：{e}"),
        };
        if text.trim().is_empty() {
            // 未跟踪文件：git diff 不会给出内容，直接读文件正文当作新增
            let full = self.root.join(rel);
            match std::fs::read_to_string(&full) {
                Ok(body) => {
                    let mut s = String::from("（新文件，未纳入 git，下面是全文）\n");
                    for line in body.lines().take(400) {
                        s.push('+');
                        s.push_str(line);
                        s.push('\n');
                    }
                    text = s;
                }
                Err(e) => text = format!("读不了这个文件：{e}"),
            }
        }
        self.git_diff_text = text;
    }
    /// 读一次 git 状态：分支 + 改动清单。只用 porcelain，不碰仓库内容。
    pub(crate) fn refresh_git(&mut self) {
        let out = no_window(Command::new("git"))
            .args(["status", "--porcelain", "-uall"])
            .current_dir(&self.root)
            .output();
        let branch = no_window(Command::new("git"))
            .args(["branch", "--show-current"])
            .current_dir(&self.root)
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let mut marks = std::collections::HashMap::new();
        if let Ok(o) = out {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                if line.len() < 4 {
                    continue;
                }
                let xy = &line[..2];
                let path = line[3..].trim();
                // 重命名写成 "old -> new"，取后半段
                let path = path.rsplit(" -> ").next().unwrap_or(path);
                let c = if xy.contains('D') {
                    'D'
                } else if xy.contains('R') {
                    'R'
                } else if xy.contains('A') || xy == "??" {
                    'A'
                } else if xy.contains('M') {
                    'M'
                } else {
                    '*'
                };
                marks.insert(path.replace('\\', "/"), c);
            }
        }
        let mut files: Vec<(String, char)> = marks.iter().map(|(k, v)| (k.clone(), *v)).collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        // 增删行数：一次 numstat 全拿到，别为每个文件各跑一次 git
        let mut numstat = std::collections::HashMap::new();
        if let Ok(o) = no_window(std::process::Command::new("git"))
            .args(["diff", "--numstat"])
            .current_dir(&self.root)
            .output()
        {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let mut it = line.split('\t');
                let (a, d, p) = match (it.next(), it.next(), it.next()) {
                    (Some(a), Some(d), Some(p)) => (a, d, p),
                    _ => continue,
                };
                // 二进制文件这里是 "-"，跳过
                if let (Ok(a), Ok(d)) = (a.parse::<u32>(), d.parse::<u32>()) {
                    numstat.insert(p.replace('\\', "/"), (a, d));
                }
            }
        }

        self.git = GitInfo {
            branch,
            marks,
            files,
            numstat,
        };
    }
    /// 把当前仓库的状态、未暂存差异、已暂存差异一次抓出来，显示在运行面板里。
    pub(crate) fn show_git(&mut self) {
        let run = |args: &[&str]| -> String {
            match no_window(Command::new("git"))
                .args(args)
                .current_dir(&self.root)
                .output()
            {
                Ok(o) => {
                    let mut s = String::from_utf8_lossy(&o.stdout).to_string();
                    let e = String::from_utf8_lossy(&o.stderr);
                    if !e.trim().is_empty() {
                        s.push_str(&e);
                    }
                    s
                }
                Err(e) => format!("跑不起来：{e}\n"),
            }
        };
        let branch = run(&["rev-parse", "--abbrev-ref", "HEAD"]);
        let status = run(&["status", "--short"]);
        let unstaged = run(&["diff", "--stat"]);
        let staged = run(&["diff", "--cached", "--stat"]);
        let or_none = |s: &str| {
            if s.trim().is_empty() {
                "（无）".to_string()
            } else {
                s.trim_end().to_string()
            }
        };
        self.run_out = format!(
            "分支：{}\n\n--- 改动清单 ---\n{}\n\n--- 未暂存 ---\n{}\n\n--- 已暂存 ---\n{}",
            branch.trim(),
            or_none(&status),
            or_none(&unstaged),
            or_none(&staged)
        );
    }
}
