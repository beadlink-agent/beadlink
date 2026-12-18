//! 从 main.rs 的 update 里拆出来的一整段（纯搬移，逻辑一行没动）。
use super::*;

impl App {
    /// 状态栏：文件行/字/保存状态、提示文字、git 简况；右端是编码/换行/缩进/折行/字号/跳括号。
    /// 返回「这一帧点了跳括号按钮」——调用点与拆出来之前一模一样。
    pub(crate) fn draw_status_bar(&mut self, ctx: &egui::Context) -> bool {
        let mut jump_bracket = false;
            // 状态栏
            egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
                // 状态栏是「看一眼就好」的地方：字号压到 12，项与项之间留 13，不挤成一条线
                ui.spacing_mut().item_spacing.x = 13.0;
                ui.horizontal(|ui| {
                    if let Some(d) = self.tabs.get(self.active) {
                        let lines = d.text.lines().count();
                        let chars = d.text.chars().count();
                        let lang = d
                            .path
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_uppercase();
                        ui.label(
                            egui::RichText::new(format!(
                                "{}  行 {}  字符 {}  {}",
                                lang,
                                lines,
                                chars,
                                if d.dirty { "● 未保存" } else { "已保存" }
                            ))
                            .small()
                            .weak(),
                        );
                    } else {
                        ui.label(egui::RichText::new("没有打开的文件").small().weak());
                    }
                    ui.separator();
                    ui.label(egui::RichText::new(&self.status).small().weak());
                    // git：分支名与改动条数，点一下开面板看 diff
                    if !self.git.branch.is_empty() {
                        ui.separator();
                        let n = self.git.marks.len();
                        let txt = if n == 0 {
                            format!("git {}", self.git.branch)
                        } else {
                            format!("git {} · {} 处改动", self.git.branch, n)
                        };
                        if ui
                            .add(egui::Button::new(egui::RichText::new(txt).small().weak()).frame(false))
                            .on_hover_text("看改动清单与 diff")
                            .clicked()
                        {
                            self.git_panel = !self.git_panel;
                            if self.git_panel && self.git_diff_path.is_empty() {
                                if let Some((p, _)) = self.git.files.first().cloned() {
                                    self.load_diff(&p);
                                }
                            }
                        }
                    }
                    // 显示类操作放在状态栏右端：顶栏留给高频的文件与结构操作。
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // 编码与换行：判错了要能当场纠正，不然一打开就是整篇乱码。
                        if let Some(d) = self.tabs.get(self.active) {
                            let enc = d.enc;
                            let eol = d.eol;
                            if text_button(ui, enc.label(), "点一下换保存用的编码；判错了去点顶栏「从磁盘重读当前文件」", false)
                                .clicked()
                            {
                                self.switch_enc(enc.next());
                            }
                            ui.add_space(4.0);
                            if text_button(ui, eol.label(), "点一下在 LF / CRLF 之间切，保存时写出去", false)
                                .clicked()
                            {
                                self.switch_eol(eol.toggled());
                            }
                            ui.add_space(4.0);
                        }
                        let iw = self.indent_w;
                        if text_button(ui, &format!("缩进 {iw}"), "点一下在 2 / 4 / 8 之间切", false)
                            .clicked()
                        {
                            self.indent_w = match iw {
                                2 => 4,
                                4 => 8,
                                _ => 2,
                            };
                            self.status = format!("缩进改成 {} 格", self.indent_w);
                        }
                        ui.add_space(4.0);
                        if text_button(ui, "折行", "开关长行折行", self.wrap_code).clicked() {
                            self.wrap_code = !self.wrap_code;
                            self.status = if self.wrap_code {
                                "长行折行了；折出来的续行没有行号".into()
                            } else {
                                "长行不折，横向滚动；行号与内容一一对应".into()
                            };
                        }
                        ui.add_space(4.0);
                        if text_button(ui, "A+", "字号大一号", false).clicked() {
                            self.cfg.font_size = (self.cfg.font_or_default() + 1.0).min(28.0);
                            self.save_font();
                        }
                        // 当前字号摊在明面上：A- 13 A+，不用点开才知道现在多大
                        ui.label(
                            egui::RichText::new(format!("{:.0}", self.cfg.font_or_default()))
                                .size(12.0)
                                .weak(),
                        );
                        if text_button(ui, "A-", "字号小一号", false).clicked() {
                            self.cfg.font_size = (self.cfg.font_or_default() - 1.0).max(9.0);
                            self.save_font();
                        }
                        if text_button(ui, "{}", "跳到配对的括号（Ctrl+M）", false).clicked() {
                            jump_bracket = true;
                        }
                    });
                });
            });
        jump_bracket
    }
}
