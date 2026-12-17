//! 从 main.rs 的 impl App 里按职责搬出来的方法（纯搬移，不改逻辑）。
use super::*;

impl App {
    /// 真正执行一条命令。调用前必须已经过 classify_cmd 的三档判断。
    /// 保存设置。密钥只在用户重新填写时才更新，且落盘一律是密文。
    pub(crate) fn save_settings(&mut self) {
        self.cfg.api_base = self.base_input.trim().to_string();
        self.cfg.model = self.model_input.trim().to_string();
        self.cfg.beadlink_url = self.beadlink_input.trim().to_string();

        if !self.key_input.trim().is_empty() {
            match secret::protect(self.key_input.trim()) {
                Some(blob) => {
                    self.cfg.key_blob = blob;
                    self.api_key = self.key_input.trim().to_string();
                    self.key_input.clear();
                }
                None => {
                    self.ai_test_out = "密钥加密失败，没有保存（其余设置也没动）。".into();
                    return;
                }
            }
        }

        self.ai_test_out = match secret::save(&self.cfg) {
            Ok(_) => "已保存。密钥用当前 Windows 账户加密，配置文件里看不到原文。".into(),
            Err(e) => format!("设置存不下：{e}"),
        };
    }
    pub(crate) fn exec(&mut self, cmd: &str) {
        self.run_out = match no_window(Command::new("cmd"))
            .args(["/c", cmd])
            .current_dir(&self.root)
            .output()
        {
            Ok(o) => {
                let mut s = String::from_utf8_lossy(&o.stdout).to_string();
                s.push_str(&String::from_utf8_lossy(&o.stderr));
                format!("[退出码 {}]\n{}", o.status.code().unwrap_or(-1), s)
            }
            Err(e) => format!("跑不起来：{e}"),
        };
        self.status = "命令执行完毕".into();
    }
}
