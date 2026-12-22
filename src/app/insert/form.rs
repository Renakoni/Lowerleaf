use super::{PaperInput, Target};
use crate::app::{theme, toolbar};
use crate::i18n::{self, Text};
use crate::{editor::Editor, tex::blocks::Context as BlockContext, typeset::mapping};
use anyhow::{Result, ensure};
use eframe::egui;

pub struct PaperForm {
    kind: PaperInput,
    target: Target,
    value: String,
    caption: String,
    reference: Vec<(String, String)>,
    matches: Vec<usize>,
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
                    Text::SelectMath.get()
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
            matches: (0..refs.len()).collect(),
            reference: refs,
            first_frame: true,
            error: None,
        })
    }
    fn snippet(&self) -> Result<(String, bool)> {
        let v = self.value.trim();
        Ok(match self.kind {
            PaperInput::Math | PaperInput::Display => {
                ensure!(!v.is_empty(), Text::EnterMath.get());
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
                ensure!(keys.iter().all(|k| valid_key(k)), Text::EnterKeys.get());
                (format!("\\cite{{{}}}", keys.join(",")), true)
            }
            PaperInput::Link => {
                ensure!(
                    (v.starts_with("https://")
                        || v.starts_with("http://")
                        || v.starts_with("mailto:"))
                        && !v.chars().any(|c| c.is_whitespace() || "{}\\^".contains(c)),
                    Text::ValidLink.get()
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
        let modal = crate::app::dialogs::dialog(ctx, "insert-object").show(ctx, |ui| {
            let layer = ui.layer_id();
            let focus = !ui.is_sizing_pass()
                && ui.memory(|m| m.top_modal_layer() == Some(layer))
                && std::mem::take(&mut self.first_frame);
            ui.set_width(440.);
            ui.heading(i18n::insert_title(self.kind.title()));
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
            ui.label(
                egui::RichText::new(i18n::insert_at(
                    if self.kind == PaperInput::Display && self.target.range.is_empty() {
                        Text::AfterParagraph.get()
                    } else {
                        Text::OnPage.get()
                    },
                    self.target.file.display(),
                    line,
                ))
                .color(theme::colors(ui).muted),
            );
            ui.add_space(9.);
            match self.kind {
                PaperInput::Math | PaperInput::Display => {
                    ui.label(Text::LaTeXMath.get());
                    let field = ui.add(
                        egui::TextEdit::multiline(&mut self.value)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::same(10))
                            .desired_rows(4),
                    );
                    if focus {
                        field.request_focus();
                    }
                }
                PaperInput::Citation => {
                    let field = toolbar::search(ui, &mut self.value, Text::SearchCitations);
                    if focus {
                        field.request_focus();
                    }
                    if field.changed() {
                        let query = self.value.to_lowercase();
                        self.matches.clear();
                        self.matches
                            .extend(self.reference.iter().enumerate().filter_map(|(i, (k, s))| {
                                (query.is_empty()
                                    || k.to_lowercase().contains(&query)
                                    || s.to_lowercase().contains(&query))
                                .then_some(i)
                            }));
                    }
                    let height = ui.spacing().interact_size.y.max(
                        ui.text_style_height(&egui::TextStyle::Button)
                            + 2. * ui.spacing().button_padding.y,
                    );
                    egui::ScrollArea::vertical().max_height(180.).show_rows(
                        ui,
                        height,
                        self.matches.len(),
                        |ui, rows| {
                            for &i in &self.matches[rows] {
                                let (key, label) = &self.reference[i];
                                let text = format!("{key}   {label}");
                                let item =
                                    egui::Button::selectable(self.value == *key, text.as_str());
                                if ui.add(item.truncate()).on_hover_text(text).clicked() {
                                    self.value = key.clone();
                                    submit = true;
                                }
                            }
                        },
                    );
                }
                PaperInput::Link => {
                    ui.label(Text::LinkUrl.get());
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.value)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(9, 7)),
                    );
                    if focus {
                        field.request_focus();
                    }
                    ui.label(Text::LinkCaption.get());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.caption)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(9, 7)),
                    );
                }
            }
            if let Some(err) = &self.error {
                ui.colored_label(theme::colors(ui).danger, err);
            }
            ui.add_space(16.);
            theme::actions(ui, |ui| {
                submit |= theme::primary(ui, Text::Insert.get(), 100.).clicked();
                close = ui
                    .add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
                    .clicked();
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
