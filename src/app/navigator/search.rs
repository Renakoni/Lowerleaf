mod controls;
mod local;

use super::{Dialog, Editor, Navigator, View};
use crate::i18n::{self, Text};
use anyhow::{Context, Result, ensure};
use controls::{Icon, field};
use eframe::egui::{self, Key, Modifiers, Rect, vec2};
pub(in crate::app) use local::FileFind;
use regex::{Regex, RegexBuilder};
use std::{ops::Range, path::PathBuf};

#[derive(Default)]
pub(super) struct Search {
    query: String,
    replacement: String,
    pub(super) focus: bool,
    preserve: bool,
    scope: Option<Range<usize>>,
    case: bool,
    whole: bool,
    regex: bool,
    index: usize,
    compiled: Option<Result<Regex, regex::Error>>,
}

impl Search {
    fn input(&mut self, ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id) -> bool {
        let focus = std::mem::take(&mut self.focus);
        let changed = field(
            ui,
            rect,
            id,
            &mut self.query,
            Text::Find.get(),
            &mut [
                (Icon::Case, &mut self.case),
                (Icon::Word, &mut self.whole),
                (Icon::Regex, &mut self.regex),
            ],
            focus,
        );
        if changed || self.compiled.is_none() {
            self.compiled = (!self.query.is_empty()).then(|| self.pattern());
            self.index = 0;
        }
        focus || changed
    }

    fn includes(&self, r: Range<usize>) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|s| s.start <= r.start && r.end <= s.end)
    }

    fn pattern(&self) -> Result<Regex, regex::Error> {
        let mut s = if self.regex {
            self.query.clone()
        } else {
            regex::escape(&self.query)
        };
        if self.whole {
            s = format!(r"\b(?:{s})\b");
        }
        RegexBuilder::new(&s)
            .case_insensitive(!self.case)
            .multi_line(true)
            .crlf(true)
            .build()
    }
    fn replace(&self, re: &Regex, src: &str, all: bool) -> Option<(String, usize)> {
        let mut out = String::new();
        let mut from = 0;
        let mut end = None;
        for (i, caps) in re
            .captures_iter(src)
            .filter(|c| self.includes(c.get(0).unwrap().range()))
            .enumerate()
        {
            if !all && i != self.index {
                continue;
            }
            let m = caps.get(0)?;
            out.push_str(&src[from..m.start()]);
            let start = out.len();
            if self.regex {
                caps.expand(&self.replacement, &mut out);
            } else {
                out.push_str(&self.replacement);
            }
            if self.preserve {
                let original = m.as_str();
                let replacement = &out[start..];
                let case = if original.to_uppercase() == original
                    && original.to_lowercase() != original
                {
                    replacement.to_uppercase()
                } else if original.to_lowercase() == original && original.to_uppercase() != original
                {
                    replacement.to_lowercase()
                } else if original.starts_with(char::is_uppercase) {
                    let mut chars = replacement.chars();
                    chars
                        .next()
                        .map(|c| c.to_uppercase().to_string() + chars.as_str())
                        .unwrap_or_default()
                } else {
                    replacement.to_owned()
                };
                out.replace_range(start.., &case);
            }
            end = Some(out.len());
            from = m.end();
            if !all {
                break;
            }
        }
        out.push_str(&src[from..]);
        Some((out, end?))
    }
}

struct Change {
    file: PathBuf,
    before: String,
    after: String,
    count: usize,
}

pub(super) struct ProjectReplace {
    changes: Vec<Change>,
}

impl ProjectReplace {
    pub(super) fn confirm(&self, ui: &mut egui::Ui, search: &Search) -> bool {
        ui.heading(Text::ProjectReplace.get());
        let count: usize = self.changes.iter().map(|c| c.count).sum();
        ui.label(i18n::matches(self.changes.len(), count));
        let replacement = if search.replacement.is_empty() {
            Text::Deletion.get()
        } else {
            &search.replacement
        };
        ui.monospace(format!("{}  →  {replacement}", search.query));
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height(210.)
            .show(ui, |ui| {
                for c in &self.changes {
                    ui.label(i18n::file_matches(c.file.display(), c.count));
                }
            });
        ui.separator();
        ui.weak(Text::ConfirmReplace.get());
        ui.button(Text::ReplaceAll.get()).clicked()
    }

    pub(super) fn apply(&self, ctx: &egui::Context, e: &mut Editor) -> Result<()> {
        ensure!(
            !e.composing && e.inline.is_none() && e.block.is_none(),
            Text::FinishEditingFirst.get()
        );
        e.flush()?;
        // Validate the whole preview before the first write. write_text also checks
        // the expected content at commit time and respects tracked changes.
        for c in &self.changes {
            ensure!(
                e.root.join(&c.file).canonicalize()?.starts_with(&e.root)
                    && e.current_text(&c.file)? == c.before,
                i18n::file_updated(c.file.display())
            );
        }
        for (i, c) in self.changes.iter().enumerate() {
            if let Err(err) = e.write_text(&c.file, &c.before, &c.after) {
                let mut message = i18n::replace_failed(c.file.display(), err);
                for done in self.changes[..i].iter().rev() {
                    if let Err(rollback) = e.write_text(&done.file, &done.after, &done.before) {
                        message.push_str(&i18n::rollback_failed(done.file.display(), rollback));
                    }
                }
                anyhow::bail!(message);
            }
        }
        for c in &self.changes {
            let id = crate::app::editing::source_id(e, &c.file);
            let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            let mut undo = state.undoer();
            undo.add_undo(&(
                state.cursor.char_range().unwrap_or_default(),
                c.before.replace("\r\n", "\n"),
            ));
            state.set_undoer(undo);
            state.store(ctx, id);
            if let Some(inputs) = &mut e.inputs {
                std::sync::Arc::make_mut(inputs)
                    .texts
                    .insert(c.file.clone(), c.after.clone());
            }
        }
        e.paper_cursor = false;
        e.paper_selection = None;
        e.jump = None;
        e.reload().context(Text::ReloadFailed.get())?;
        e.status = i18n::files_replaced(self.changes.len());
        Ok(())
    }
}

impl Navigator {
    pub(super) fn find(
        &mut self,
        ui: &mut egui::Ui,
        e: &mut Editor,
        view: &mut View,
    ) -> Result<()> {
        let s = &mut self.search;
        ui.strong(Text::ProjectSearch.get());
        ui.add_space(3.);
        let id = ui.id().with("project-query");
        let replacement = id.with("replacement");
        let focused = ui.memory(|m| m.has_focus(id) || m.has_focus(replacement));
        // Results update as we type. Only clicking a result should activate the source.
        let shortcut = focused
            && ui.input_mut(|i| {
                let all = i.consume_key(Modifiers::COMMAND.plus(Modifiers::ALT), Key::Enter);
                i.consume_key(Modifiers::NONE, Key::Enter);
                all
            });
        let origin = ui.cursor().min;
        let width = ui.available_width();
        let rect = |x, y, w, h| Rect::from_min_size(origin + vec2(x, y), vec2(w, h));
        let toggle = if self.project_replace {
            Icon::Collapse
        } else {
            Icon::ProjectExpand
        };
        if toggle.button(
            ui,
            rect(0., 0., 18., if self.project_replace { 59. } else { 27. }),
            true,
            false,
        ) {
            self.project_replace = !self.project_replace;
            ui.memory_mut(|m| m.request_focus(id));
        }
        s.input(ui, rect(19., 0., width - 19., 27.), id);
        let mut unchanged = false;
        let mut groups = Vec::new();
        let mut count = 0;
        if let Some(Ok(re)) = &s.compiled
            && let Some(inputs) = &e.inputs
        {
            for (path, text) in &inputs.texts {
                let src = if path == &e.file { &e.draft } else { text };
                let mut previous = 0;
                let mut line = 1;
                let mut hits = Vec::new();
                for m in re.find_iter(src) {
                    line += src[previous..m.start()].matches('\n').count();
                    hits.push((line, m.range()));
                    previous = m.start();
                }
                if !hits.is_empty() {
                    count += hits.len();
                    groups.push((path, src, hits));
                }
            }
        }
        if self.project_replace {
            field(
                ui,
                rect(19., 32., width - 47., 27.),
                replacement,
                &mut s.replacement,
                Text::Replace.get(),
                &mut [(Icon::Preserve, &mut s.preserve)],
                false,
            );
            let enabled =
                count > 0 && !e.conflict && !e.composing && e.inline.is_none() && e.block.is_none();
            if (Icon::All.button(ui, rect(width - 26., 32., 26., 27.), enabled, false) || shortcut)
                && enabled
                && let Some(Ok(re)) = &s.compiled
            {
                let mut changes = Vec::new();
                for &(file, src, ref hits) in &groups {
                    if let Some((next, _)) = s.replace(re, src, true)
                        && next != *src
                    {
                        changes.push(Change {
                            file: file.clone(),
                            before: src.clone(),
                            after: next,
                            count: hits.len(),
                        });
                    }
                }
                if changes.is_empty() {
                    unchanged = true;
                } else {
                    self.dialog = Some(Dialog::Replace(ProjectReplace { changes }));
                }
            }
        }
        if let Some(Err(err)) = &s.compiled {
            ui.colored_label(ui.visuals().error_fg_color, err.to_string());
            return Ok(());
        }
        if s.query.is_empty() {
            return Ok(());
        }
        if count == 0 {
            ui.weak(Text::NoResults.get());
            return Ok(());
        }
        ui.add(
            egui::Label::new(
                egui::RichText::new(i18n::results(groups.len(), count))
                    .weak()
                    .size(12.),
            )
            .truncate(),
        );
        let mut target = None;
        egui::ScrollArea::vertical()
            .id_salt("results")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                for (path, src, hits) in groups {
                    let group = id.with(path);
                    let closed = ui.data(|d| d.get_temp::<bool>(group).unwrap_or_default());
                    let (rect, header) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 24.),
                        egui::Sense::click(),
                    );
                    if header.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            4.,
                            ui.visuals().widgets.hovered.weak_bg_fill,
                        );
                    }
                    let count = hits.len().to_string();
                    let badge = egui::Rect::from_center_size(
                        rect.right_center() - egui::vec2(18., 0.),
                        egui::vec2(30., 17.),
                    );
                    ui.painter()
                        .rect_filled(badge, 7., ui.visuals().widgets.inactive.weak_bg_fill);
                    ui.painter().text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        count,
                        egui::FontId::proportional(12.),
                        ui.visuals().text_color(),
                    );
                    let mut title = rect;
                    title.min.x += 17.;
                    title.max.x = badge.left() - 3.;
                    controls::chevron(
                        ui,
                        rect.left_center() + egui::vec2(7., 0.),
                        closed,
                        ui.visuals().weak_text_color(),
                    );
                    ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(title)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    )
                    .add(
                        egui::Label::new(egui::RichText::new(path.display().to_string()).size(13.))
                            .truncate()
                            .selectable(false),
                    );
                    if header.on_hover_text(path.display().to_string()).clicked() {
                        ui.data_mut(|d| d.insert_temp(group, !closed));
                    }
                    if closed {
                        continue;
                    }
                    // Only lay out visible snippets, even for a very common search term.
                    let row = 24.;
                    let (area, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), row * hits.len() as f32),
                        egui::Sense::hover(),
                    );
                    let first = ((ui.clip_rect().top() - area.top()) / row).floor() as usize;
                    let end = ((ui.clip_rect().bottom() - area.top()) / row).ceil() as usize;
                    for (i, (line, r)) in hits.into_iter().enumerate().take(end).skip(first) {
                        let pos = area.min + egui::vec2(7., row * i as f32);
                        let rect =
                            egui::Rect::from_min_size(pos, egui::vec2(area.width() - 7., row - 1.));
                        let start = src[..r.start].rfind('\n').map_or(0, |i| i + 1);
                        let snippet = src[start..].lines().next().unwrap_or("");
                        let left = &src[start..r.start];
                        let from = left
                            .char_indices()
                            .rev()
                            .nth(if rect.width() < 155. { 3 } else { 6 })
                            .map_or(start, |(i, _)| start + i);
                        let mut job = egui::text::LayoutJob::default();
                        let font = egui::FontId::proportional(13.);
                        let normal =
                            egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
                        job.append(
                            &format!("{line}   "),
                            0.,
                            egui::TextFormat::simple(font, ui.visuals().weak_text_color()),
                        );
                        if from > start {
                            job.append("…", 0., normal.clone());
                        }
                        job.append(&src[from..r.start], 0., normal.clone());
                        job.append(
                            src[r.clone()].lines().next().unwrap_or(""),
                            0.,
                            egui::TextFormat {
                                background: ui.visuals().selection.bg_fill,
                                ..normal.clone()
                            },
                        );
                        job.append(
                            src[r.end..].split(['\r', '\n']).next().unwrap_or(""),
                            0.,
                            normal,
                        );
                        let selected = *path == e.file
                            && ui.data(|d| d.get_temp::<Range<usize>>(group)) == Some(r.clone());
                        let response = ui.interact(rect, group.with(i), egui::Sense::click());
                        if selected || response.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                4.,
                                if selected {
                                    ui.visuals().widgets.active.weak_bg_fill
                                } else {
                                    ui.visuals().widgets.hovered.weak_bg_fill
                                },
                            );
                        }
                        ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(rect.shrink2(egui::vec2(4., 0.)))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        )
                        .add(egui::Label::new(job).truncate().selectable(false));
                        if response.on_hover_text(snippet).clicked() {
                            ui.data_mut(|d| d.insert_temp(group, r.clone()));
                            target = Some((path.clone(), src.clone(), r));
                        }
                    }
                }
            });
        if unchanged {
            e.status = Text::Unchanged.get().into();
        }
        if let Some((file, expected, r)) = target {
            self.open(ui.ctx(), e, view, &file, None)?;
            ensure!(expected == e.draft, Text::PickResult.get());
            e.jump = Some(r);
        }
        Ok(())
    }
}

#[test]
fn project_replace_checks_the_preview_and_keeps_per_file_undo() -> Result<()> {
    use egui::{Event, PointerButton};
    use std::fs;
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("main.tex");
    let chapter = dir.path().join("chapter.tex");
    let original = "\\documentclass{article}\r\n\\begin{document}Test\\end{document}";
    fs::write(&main, original)?;
    fs::write(&chapter, "TEST 中文 test")?;
    let ctx = egui::Context::default();
    crate::app::theme::configure(&ctx);
    let mut e = Editor::open(&main, &ctx)?;
    e.inputs = Some(e.current_inputs()?.into());
    let mut nav = Navigator::default();
    nav.search();
    nav.project_replace = true;
    nav.search.preserve = true;
    let frame = |nav: &mut Navigator, e: &mut Editor, events| {
        ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(210.);
                    nav.find(ui, e, &mut View::Source).unwrap();
                });
            },
        )
    };
    let center = |out: egui::FullOutput, label: &str| {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .unwrap()
    };
    let click = |nav: &mut Navigator, e: &mut Editor, pos| {
        for pressed in [true, false] {
            frame(
                nav,
                e,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    };
    frame(&mut nav, &mut e, vec![]);
    let out = frame(&mut nav, &mut e, vec![Event::Text("test".into())]);
    click(&mut nav, &mut e, center(out, "替换"));
    let out = frame(&mut nav, &mut e, vec![Event::Text("term".into())]);
    assert_eq!(nav.search.replacement, "term");
    click(&mut nav, &mut e, center(out, "ac"));
    let Some(Dialog::Replace(batch)) = nav.dialog.take() else {
        panic!("missing confirmation")
    };
    assert_eq!(batch.changes.len(), 2);
    assert_eq!(fs::read_to_string(&chapter)?, "TEST 中文 test");
    fs::write(&main, "external")?;
    assert!(batch.apply(&ctx, &mut e).is_err());
    assert_eq!(fs::read_to_string(&main)?, "external");
    assert_eq!(fs::read_to_string(&chapter)?, "TEST 中文 test");
    fs::write(&main, original)?;
    batch.apply(&ctx, &mut e)?;
    assert_eq!(e.draft, original.replace("Test", "Term"));
    assert_eq!(fs::read_to_string(&main)?, e.draft);
    assert_eq!(fs::read_to_string(&chapter)?, "TERM 中文 term");
    for c in batch.changes {
        let id = crate::app::editing::source_id(&e, &c.file);
        let state = egui::TextEdit::load_state(&ctx, id).unwrap();
        let current = (
            state.cursor.char_range().unwrap_or_default(),
            c.after.replace("\r\n", "\n"),
        );
        assert_eq!(
            state.undoer().undo(&current).unwrap().1,
            c.before.replace("\r\n", "\n")
        );
    }
    Ok(())
}

#[test]
fn selected_replacements_preserve_case_and_outside_text() {
    let src = "test Test TEST test";
    let s = Search {
        query: "test".into(),
        replacement: "term".into(),
        preserve: true,
        scope: Some(5..14),
        ..Default::default()
    };
    assert_eq!(
        s.replace(&s.pattern().unwrap(), src, true).unwrap().0,
        "test Term TERM test"
    );
}

#[test]
fn whole_words_captures_and_literal_dollars() {
    let mut s = Search {
        query: "test".into(),
        whole: true,
        replacement: "$5".into(),
        ..Default::default()
    };
    let raw = "Test testing test\r\n中文";
    assert_eq!(
        s.replace(&s.pattern().unwrap(), raw, true).unwrap().0,
        "$5 testing $5\r\n中文"
    );
    s.query = "(te)(st)".into();
    s.regex = true;
    s.case = true;
    s.replacement = "$2$1".into();
    assert_eq!(
        s.replace(&s.pattern().unwrap(), raw, false).unwrap().0,
        "Test testing stte\r\n中文"
    );
    s.query = "(".into();
    assert!(s.pattern().is_err());
}
