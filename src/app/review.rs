use crate::i18n::{self, Text};
use crate::{
    app::{
        editing::View,
        theme,
        toolbar::{self, Glyph},
    },
    editor::Editor,
    project,
    project::revisions::{Anchor, digest},
    typeset::mapping,
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    #[serde(default)]
    id: String,
    #[serde(default)]
    anchor: Option<Anchor>,
    file: PathBuf,
    line: usize,
    quote: String,
    comment: String,
    resolved: bool,
}
#[derive(Default)]
pub struct Review {
    notes: Vec<Note>,
    target: Option<Note>,
    focus_note: bool,
    pub caret_screen: Option<egui::Pos2>,
    open_note: Option<Note>,
    paper_notes: Vec<PaperNotes>,
    disk: Option<String>,
    checked: Option<Instant>,
    comment: String,
    resolved: bool,
}
struct PaperNotes {
    edition: std::sync::Weak<crate::typeset::Edition>,
    page: usize,
    boxes: Vec<(usize, [f32; 4])>,
}
fn location(note: &Note, text: &str) -> Option<(usize, std::ops::Range<usize>)> {
    if let Some(anchor) = &note.anchor {
        let r = anchor.locate(text, &digest(text), &note.quote)?;
        return Some((text[..r.start].matches('\n').count() + 1, r));
    }
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, s)| s.trim() == note.quote);
    let n = lines.next()?.0 + 1;
    if lines.next().is_some() {
        return None;
    }
    Some((n, mapping::line_range(text, n)?))
}
pub(super) const DECISION_HEIGHT: f32 = 34.;

pub fn decisions(ui: &mut egui::Ui, enabled: bool) -> Option<bool> {
    ui.add_enabled_ui(enabled, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(8., 3.);
            let compact = ui.available_width() < 132.;
            let mut decision = None;
            for (accept, icon, label) in [
                (true, Glyph::Check, Text::Accept),
                (false, Glyph::X, Text::Reject),
            ] {
                let ink = if accept {
                    theme::colors(ui).green
                } else {
                    theme::colors(ui).danger
                };
                let button = if compact {
                    egui::Button::new(toolbar::glyph(icon, 17.).color(ink))
                        .min_size(egui::vec2(28., 28.))
                } else {
                    egui::Button::new(egui::RichText::new(label.get()).color(ink))
                        .min_size(egui::vec2(60., 28.))
                };
                if ui.add(button).on_hover_text(label.get()).clicked() {
                    decision = Some(accept);
                }
            }
            decision
        })
        .inner
    })
    .inner
}

fn change_list(ui: &mut egui::Ui, e: &mut Editor, view: &mut View) -> Result<()> {
    ui.label(theme::title(
        &i18n::suggestion(e.revisions.pending.len()),
        14.,
    ));
    let mut go = None;
    for c in &e.revisions.pending {
        let mark = e
            .edition
            .as_ref()
            .and_then(|d| d.review_marks.iter().find(|m| &m.change == c));
        let name = mark.map_or_else(
            || c.file.display().to_string(),
            |m| format!("{} · L{}", c.file.display(), m.line),
        );
        let text = if c.new.trim().is_empty() {
            &c.old
        } else {
            &c.new
        };
        if ui
            .add(
                egui::Button::new(name)
                    .frame_when_inactive(false)
                    .truncate(),
            )
            .on_hover_text(text.trim())
            .clicked()
        {
            go = Some(c.clone());
        }
    }
    if let Some(c) = go {
        e.flush()?;
        e.block = None;
        e.switch(&c.file)?;
        e.selected_change = Some(c.id.clone());
        let span = e
            .revisions
            .spans(&e.file, &e.accepted_text)
            .into_iter()
            .find(|(ch, _)| ch.id == c.id)
            .map(|(_, r)| r);
        if let Some(r) = span {
            let line = e.draft[..r.start].matches('\n').count() + 1;
            e.jump = Some(r);
            if *view != View::Source
                && !e.pending
                && let Some(doc) = &e.edition
                && let Ok((p, b)) = doc.forward(&e.file, line)
            {
                e.reveal_page(p, Some(b))?;
            } else if *view == View::Proof {
                *view = View::Split;
            }
        } else {
            *view = View::Source;
        }
    }
    Ok(())
}
impl Review {
    pub fn capture(&mut self, e: &mut Editor, mut r: std::ops::Range<usize>) -> Result<()> {
        let text = &e.draft;
        let line = text
            .get(..r.start)
            .context(Text::SelectionChanged.get())?
            .matches('\n')
            .count()
            + 1;
        if r.is_empty() {
            r = mapping::line_range(text, line).context(Text::SelectComment.get())?;
        }
        let quote = text.get(r.clone()).context(Text::SelectionChanged.get())?;
        ensure!(!quote.trim().is_empty(), Text::SelectComment.get());
        let selected = r.clone();
        let note = Note {
            id: uuid::Uuid::new_v4().to_string(),
            anchor: Some(Anchor::at(text, &digest(text), r)),
            file: e.file.clone(),
            line,
            quote: quote.into(),
            comment: String::new(),
            resolved: false,
        };
        e.flush()?;
        e.block = None;
        e.jump = Some(selected);
        self.open_note = None;
        self.target = Some(note);
        self.focus_note = true;
        Ok(())
    }
    pub fn import(&mut self, e: &mut Editor, root: &Path) -> Result<usize> {
        let path = e.root.join(".lowerleaf/reviews.json");
        if path.try_exists()? {
            ensure!(
                path.canonicalize()?.starts_with(&e.root),
                Text::NotesOutside.get()
            );
        }
        self.load(&path)?;
        let mut other = Self::default();
        other.load(&root.join(".lowerleaf/reviews.json"))?;
        let before = self.notes.len();
        for n in other.notes {
            if !self
                .notes
                .iter()
                .any(|old| (!n.id.is_empty() && old.id == n.id) || old == &n)
            {
                self.notes.push(n);
            }
        }
        let count = self.notes.len() - before;
        if count > 0
            && let Err(err) = self.save(e, &path)
        {
            self.notes.truncate(before);
            return Err(err);
        }
        Ok(count)
    }
    fn load(&mut self, path: &Path) -> Result<()> {
        let raw = match fs::read_to_string(path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if raw != self.disk {
            let notes = raw
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .context(Text::NotesReadError.get())?
                .unwrap_or_default();
            self.notes = notes;
            self.paper_notes.clear();
            self.disk = raw;
        }
        self.checked = Some(Instant::now());
        Ok(())
    }
    fn save(&mut self, e: &mut Editor, path: &Path) -> Result<()> {
        let update = serde_json::to_string_pretty(&self.notes)?;
        if let Some(previous) = &self.disk {
            project::save(path, previous, &update)?;
        } else {
            let parent = path.parent().unwrap();
            fs::create_dir_all(parent)?;
            ensure!(
                parent.canonicalize()?.starts_with(&e.root),
                Text::NotesFolderOutside.get()
            );
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.write_all(update.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(path)
                .context(Text::NotesChanged.get())?;
        }
        self.disk = Some(update);
        self.paper_notes.clear();
        if let Some(d) = &mut e.untitled {
            d.project_name.get_or_insert_with(|| "manuscript".into());
            d.blank = false;
        }
        Ok(())
    }
    pub fn sync(&mut self, e: &Editor) -> Result<()> {
        if self
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_millis(600))
        {
            return Ok(());
        }
        let path = e.root.join(".lowerleaf/reviews.json");
        if path.exists() {
            ensure!(
                path.canonicalize()?.starts_with(&e.root),
                Text::NotesFileOutside.get()
            );
        }
        self.load(&path)
    }
    pub fn source_notes(&self, file: &Path, text: &str) -> Vec<(usize, std::ops::Range<usize>)> {
        self.notes
            .iter()
            .enumerate()
            .filter(|(_, n)| !n.resolved && n.file == file)
            .filter_map(|(i, n)| Some((i, location(n, text)?.1)))
            .collect()
    }
    pub fn retain_paper_pages(&mut self, visible: &std::ops::Range<usize>) {
        self.paper_notes
            .retain(|cache| visible.contains(&cache.page));
    }
    pub fn paper_notes(
        &mut self,
        doc: &std::sync::Arc<crate::typeset::Edition>,
        page: usize,
    ) -> Vec<(usize, [f32; 4])> {
        self.paper_notes
            .retain(|cache| cache.edition.ptr_eq(&std::sync::Arc::downgrade(doc)));
        if let Some(cache) = self.paper_notes.iter().find(|cache| cache.page == page) {
            return cache.boxes.clone();
        }
        let mut boxes = Vec::new();
        for (index, note) in self.notes.iter().enumerate().filter(|(_, n)| !n.resolved) {
            let Some(text) = doc.inputs.texts.get(&note.file) else {
                continue;
            };
            let Some((first, r)) = location(note, text) else {
                continue;
            };
            let last = first + text[r.clone()].matches('\n').count();
            let page_data = &doc.pages[page];
            for n in first..=last {
                if !doc.contains_source_line(page, &note.file, n)
                    && !doc.contains_source_line(page, &note.file, n + 1)
                {
                    continue;
                }
                for (i, w) in page_data.words.iter().enumerate() {
                    if crate::typeset::mapping::locate(text, n, page_data, i)
                        .is_some_and(|word| word.start < r.end && word.end > r.start)
                    {
                        boxes.push((index, w.bounds));
                    }
                }
            }
        }
        self.paper_notes.push(PaperNotes {
            edition: std::sync::Arc::downgrade(doc),
            page,
            boxes: boxes.clone(),
        });
        boxes
    }
    pub fn underline(&mut self, ui: &mut egui::Ui, index: usize, rect: egui::Rect) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let note = &self.notes[index];
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(165, 105, 14)),
        );
        let target = egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - 2.),
            rect.right_bottom() + egui::vec2(0., 3.),
        );
        if ui
            .interact(
                target,
                ui.auto_id_with(("note", index, rect.left().to_bits(), rect.top().to_bits())),
                egui::Sense::click(),
            )
            .on_hover_text(&note.comment)
            .clicked()
        {
            self.open_note = Some(note.clone());
            self.caret_screen = Some(rect.left_bottom());
        }
    }
    pub fn popup(&mut self, ctx: &egui::Context, e: &mut Editor) -> Result<()> {
        let Some(note) = self.target.as_ref().or(self.open_note.as_ref()).cloned() else {
            return Ok(());
        };
        self.sync(e)?;
        let composing = self.target.is_some();
        let mut open = true;
        let mut submit = false;
        egui::Window::new(if composing {
            Text::AddComment.get()
        } else {
            Text::Comment.get()
        })
        .id(egui::Id::new((
            "annotation",
            &e.root,
            &note.file,
            &note.id,
            note.line,
            &note.quote,
        )))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .frame(egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::symmetric(16, 12)))
        .default_width(314.)
        .default_pos(
            self.caret_screen
                .or_else(|| ctx.pointer_latest_pos())
                .unwrap_or(ctx.screen_rect().center())
                + egui::vec2(0., 5.),
        )
        .show(ctx, |ui| {
            ui.set_width(314.);
            ui.add(
                egui::Label::new(egui::RichText::new(&note.quote).color(theme::colors(ui).muted))
                    .truncate(),
            )
            .on_hover_text(&note.quote);
            if composing {
                let response = ui.add(
                    egui::TextEdit::multiline(&mut self.comment)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::same(8))
                        .hint_text(Text::CommentHint.get()),
                );
                if std::mem::take(&mut self.focus_note) {
                    response.request_focus();
                }
                ui.add_space(6.);
                theme::actions(ui, |ui| {
                    submit = ui
                        .add_enabled_ui(!self.comment.trim().is_empty(), |ui| {
                            theme::primary(ui, Text::SaveComment.get(), 120.).clicked()
                        })
                        .inner;
                });
            } else {
                ui.label(&note.comment);
                let (icon, label) = if note.resolved {
                    (Glyph::RotateCcw, Text::Reopen)
                } else {
                    (Glyph::CircleCheck, Text::Resolve)
                };
                submit = ui
                    .add(egui::Button::new((toolbar::glyph(icon, 15.), label.get())))
                    .clicked();
            }
        });
        if submit {
            let previous = self.notes.clone();
            if composing {
                let mut n = note;
                n.comment = self.comment.trim().into();
                self.notes.push(n);
            } else {
                let n = self
                    .notes
                    .iter_mut()
                    .find(|n| **n == note)
                    .context(Text::CommentChanged.get())?;
                n.resolved = !n.resolved;
            }
            if let Err(err) = self.save(e, &e.root.join(".lowerleaf/reviews.json")) {
                self.notes = previous;
                self.checked = None;
                return Err(err);
            }
        }
        if !open || submit {
            self.target = None;
            self.open_note = None;
            self.comment.clear();
        }
        Ok(())
    }
    pub fn pane(&mut self, ui: &mut egui::Ui, e: &mut Editor, view: &mut View) -> Result<()> {
        self.sync(e)?;
        if e.reviewing {
            egui::ScrollArea::vertical()
                .id_salt("suggestions")
                .max_height(ui.available_height() * 0.62)
                .auto_shrink([false, true])
                .show(ui, |ui| change_list(ui, e, view))
                .inner?;
            ui.add_space(6.);
            ui.separator();
        }
        let label = if self.target.is_some() {
            Text::ReselectOriginal
        } else {
            Text::LeaveComment
        };
        let empty = self.notes.is_empty();
        let mut add = false;
        ui.horizontal(|ui| {
            ui.label(theme::title(Text::Comment.get(), 14.));
            if !empty {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    add = toolbar::icon_button(ui, Glyph::MessageSquarePlus, label.get()).clicked();
                });
            }
        });
        if empty {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.16).min(80.));
                ui.label(toolbar::glyph(Glyph::MessagesSquare, 33.).color(theme::colors(ui).muted));
                ui.add_space(5.);
                ui.label(
                    egui::RichText::new(Text::NoComments.get()).color(theme::colors(ui).muted),
                );
                ui.add_space(8.);
                add = ui
                    .add(egui::Button::new(label.get()).min_size(egui::vec2(0., 34.)))
                    .clicked();
            });
        }
        if add {
            let t = crate::app::insert::Target::capture(
                ui.ctx(),
                e,
                *view,
                e.untitled.as_ref().is_some_and(|d| d.blank)
                    && *view == View::Proof
                    && e.block.is_none()
                    && e.inline.is_none(),
            )?;
            self.capture(e, t.range)?;
        }
        if empty {
            return Ok(());
        }
        if self.notes.iter().any(|n| n.resolved) {
            ui.checkbox(&mut self.resolved, Text::ShowResolved.get());
            if !self.resolved && self.notes.iter().all(|n| n.resolved) {
                ui.weak(Text::NoOpenComments.get());
            }
        }
        let mut jump = None;
        egui::ScrollArea::vertical()
            .id_salt("reviews")
            .show(ui, |ui| {
                for (index, note) in self
                    .notes
                    .iter()
                    .enumerate()
                    .filter(|(_, n)| self.resolved || !n.resolved)
                {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("“{}”", note.quote.trim())).weak(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&note.quote);
                    ui.label(&note.comment);
                    if ui
                        .selectable_label(false, format!("{} · {}", note.file.display(), note.line))
                        .on_hover_text(&note.quote)
                        .clicked()
                    {
                        jump = Some(index);
                    }
                    ui.separator();
                }
            });
        if let Some(i) = jump {
            let n = &self.notes[i];
            self.open_note = Some(n.clone());
            self.caret_screen = ui.ctx().pointer_latest_pos();
            ensure!(
                e.inputs
                    .as_ref()
                    .is_some_and(|p| p.texts.contains_key(&n.file)),
                Text::CommentMoved.get()
            );
            e.flush()?;
            e.block = None;
            e.switch(&n.file)?;
            if let Some((line, range)) = location(n, &e.draft) {
                if *view != View::Source
                    && !e.pending
                    && let Some(doc) = e
                        .edition
                        .as_ref()
                        .filter(|d| d.inputs.texts.get(&n.file) == Some(&e.draft))
                    && let Ok((page, b)) = doc.forward(&n.file, line)
                {
                    e.reveal_page(page, Some(b))?;
                } else if *view == View::Proof {
                    *view = View::Split;
                }
                e.jump = Some(range);
            } else {
                anyhow::bail!(Text::AmbiguousComment.get());
            }
        }
        Ok(())
    }
}
