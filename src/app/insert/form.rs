use super::{PaperInput, Target};
use crate::{editor::Editor, tex::blocks::Context as BlockContext, typeset::mapping};
use anyhow::{Result, ensure};
use eframe::egui;

pub struct PaperForm {
    kind: PaperInput,
    target: Target,
    value: String,
    caption: String,
    reference: Vec<(String, String)>,
    first_frame: bool,
    pub error: Option<String>,
}
impl PaperForm {
    pub fn new(
        kind: PaperInput,
        mut target: Target,
        e: &Editor,
        refs: Vec<(String, String)>,
    ) -> Result<Self> {
        if kind == PaperInput::Display {
            let paragraph = target.object_paragraph(e)?;
            if !target.range.is_empty() {
                let body = target.body(e)?;
                let chapter = e.file != e.main;
                ensure!(
                    BlockContext::at(&target.source, target.range.start, body.clone(), chapter)
                        .plain()
                        && BlockContext::at(&target.source, target.range.end, body, chapter)
                            .plain(),
                    "请选择完整的公式内容，选区不能截断 LaTeX 命令"
                );
            } else {
                target.range = paragraph.end..paragraph.end;
            }
        }
        let selected = target.selected().to_owned();
        Ok(Self {
            kind,
            target,
            value: if matches!(kind, PaperInput::Math | PaperInput::Display) {
                selected.clone()
            } else {
                String::new()
            },
            caption: if kind == PaperInput::Link {
                selected
            } else {
                String::new()
            },
            reference: refs,
            first_frame: true,
            error: None,
        })
    }
    fn snippet(&self) -> Result<(String, bool)> {
        let v = self.value.trim();
        Ok(match self.kind {
            PaperInput::Math | PaperInput::Display => {
                ensure!(!v.is_empty(), "请输入公式");
                (
                    if self.kind == PaperInput::Math {
                        format!(r"\({v}\)")
                    } else {
                        format!("\n\\[\n{v}\n\\]\n")
                    },
                    false,
                )
            }
            PaperInput::Citation => {
                let keys: Vec<_> = v.split(',').map(str::trim).collect();
                ensure!(
                    keys.iter().all(|k| valid_key(k)),
                    "请输入引用键，多条文献用英文逗号分隔"
                );
                (format!("\\cite{{{}}}", keys.join(",")), true)
            }
            PaperInput::Link => {
                ensure!(
                    (v.starts_with("https://")
                        || v.starts_with("http://")
                        || v.starts_with("mailto:"))
                        && !v.chars().any(|c| c.is_whitespace() || "{}\\^".contains(c)),
                    "请输入有效的 HTTP、HTTPS 或 mailto 链接"
                );
                let label = if self.caption.is_empty() {
                    mapping::escape_text(v)
                } else if self.caption == self.target.selected() {
                    self.caption.clone()
                } else {
                    mapping::escape_text(&self.caption)
                };
                let url = v.replace('%', r"\%").replace('#', r"\#");
                (format!("\\href{{{url}}}{{{label}}}"), false)
            }
        })
    }
    pub fn show(&mut self, ctx: &egui::Context, e: &mut Editor) -> Result<(bool, bool)> {
        let mut submit = false;
        let mut close = false;
        let modal = egui::Modal::new("insert-object".into()).show(ctx, |ui| {
            let layer = ui.layer_id();
            let focus = !ui.is_sizing_pass()
                && ui.memory(|m| m.top_modal_layer() == Some(layer))
                && std::mem::take(&mut self.first_frame);
            ui.set_width(440.);
            ui.heading(format!("插入{}", self.kind.title()));
            let anchor = if matches!(self.kind, PaperInput::Citation) {
                self.target.range.end
            } else {
                self.target.range.start
            };
            let line = self.target.source[..anchor]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
                + 1;
            ui.small(format!(
                "{}  ·  {}  ·  第 {} 行",
                if self.kind == PaperInput::Display && self.target.range.is_empty() {
                    "排版正文 · 段落之后"
                } else {
                    "排版正文"
                },
                self.target.file.display(),
                line
            ));
            ui.separator();
            match self.kind {
                PaperInput::Math | PaperInput::Display => {
                    ui.label("LaTeX 公式");
                    let field = ui.add(
                        egui::TextEdit::multiline(&mut self.value)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3),
                    );
                    if focus {
                        field.request_focus();
                    }
                }
                PaperInput::Citation => {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.value).hint_text("搜索或输入引用键"),
                    );
                    if focus {
                        field.request_focus();
                    }
                    let query = self.value.to_lowercase();
                    egui::ScrollArea::vertical()
                        .max_height(180.)
                        .show(ui, |ui| {
                            for (key, label) in self
                                .reference
                                .iter()
                                .filter(|(k, s)| {
                                    k.to_lowercase().contains(&query)
                                        || s.to_lowercase().contains(&query)
                                })
                                .take(100)
                            {
                                if ui
                                    .selectable_label(
                                        self.value == *key,
                                        format!("{key}   {label}"),
                                    )
                                    .clicked()
                                {
                                    self.value = key.clone();
                                    submit = true;
                                }
                            }
                        });
                }
                PaperInput::Link => {
                    ui.label("链接地址");
                    let field = ui.text_edit_singleline(&mut self.value);
                    if focus {
                        field.request_focus();
                    }
                    ui.label("显示文字");
                    ui.text_edit_singleline(&mut self.caption);
                }
            }
            if let Some(err) = &self.error {
                ui.label(err);
            }
            ui.separator();
            ui.horizontal(|ui| {
                submit |= ui.button("插入").clicked();
                close = ui.button("取消").clicked();
            });
            if matches!(self.kind, PaperInput::Citation | PaperInput::Link)
                && !e.composing
                && ui.input(|i| {
                    i.key_pressed(egui::Key::Enter)
                        && !i
                            .events
                            .iter()
                            .any(|event| matches!(event, egui::Event::Ime(_)))
                })
            {
                submit = true;
            }
        });
        if submit {
            self.target.valid(e)?;
            let (text, after) = self.snippet()?;
            let range = if after {
                self.target.range.end..self.target.range.end
            } else {
                self.target.range.clone()
            };
            self.target.insert_snippet(
                ctx,
                e,
                range,
                &text,
                (self.kind == PaperInput::Link).then_some("hyperref"),
            )?;
            return Ok((true, true));
        }
        Ok((close || modal.should_close(), false))
    }
}

fn valid_key(v: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_alphanumeric() || ":._-/+@".contains(c))
}
