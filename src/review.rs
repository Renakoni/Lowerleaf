use crate::{
    editor::Editor,
    mapping, project,
    revisions::{Anchor, digest},
    workspace::View,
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
    paper_notes: Option<PaperNotes>,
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
pub fn decisions(ui: &mut egui::Ui, enabled: bool) -> Option<bool> {
    let mut decision = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                enabled,
                egui::Button::new("接受").small().fill(crate::ui::GREEN),
            )
            .clicked()
        {
            decision = Some(true);
        }
        if ui
            .add_enabled(enabled, egui::Button::new("拒绝").small())
            .clicked()
        {
            decision = Some(false);
        }
    });
    decision
}

/// Byte ranges within each version, on Unicode word boundaries.
pub fn word_changes(old: &str, new: &str) -> [Vec<std::ops::Range<usize>>; 2] {
    let diff = similar::TextDiff::configure()
        .timeout(Duration::from_millis(15))
        .diff_unicode_words(old, new);
    let mut ranges = [Vec::new(), Vec::new()];
    let mut offsets = [0; 2];
    for piece in diff.iter_all_changes() {
        for side in 0..2 {
            if (side == 0 && piece.tag() == similar::ChangeTag::Insert)
                || (side == 1 && piece.tag() == similar::ChangeTag::Delete)
            {
                continue;
            }
            let start = offsets[side];
            offsets[side] += piece.value().len();
            if piece.tag() != similar::ChangeTag::Equal {
                ranges[side].push(start..offsets[side]);
            }
        }
    }
    ranges
}

fn change_list(ui: &mut egui::Ui, e: &mut Editor, view: &mut View) -> Result<()> {
    ui.strong(format!("段落建议 · {}", e.revisions.pending.len()));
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
            .add(egui::Button::new(name).frame(false))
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
                if p != e.page {
                    e.page = p;
                    e.load_page();
                }
                e.highlight = Some((p, b, Instant::now()));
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
            .context("选区已更新")?
            .matches('\n')
            .count()
            + 1;
        if r.is_empty() {
            r = mapping::line_range(text, line).context("请选中要批注的文字")?;
        }
        let quote = text.get(r.clone()).context("选区已更新")?;
        ensure!(!quote.trim().is_empty(), "请选中要批注的文字");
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
            ensure!(path.canonicalize()?.starts_with(&e.root), "批注位于工程外");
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
                .context("无法读取工程批注")?
                .unwrap_or_default();
            self.notes = notes;
            self.paper_notes = None;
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
                "批注目录位于工程外"
            );
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.write_all(update.as_bytes())?;
            tmp.as_file().sync_all()?;
            tmp.persist_noclobber(path)
                .context("批注文件已更新，请重试")?;
        }
        self.disk = Some(update);
        self.paper_notes = None;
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
                "批注文件位于工程外"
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
    pub fn paper_notes(
        &mut self,
        doc: &std::sync::Arc<crate::typeset::Edition>,
        page: usize,
    ) -> Vec<(usize, [f32; 4])> {
        if let Some(cache) = &self.paper_notes
            && cache.page == page
            && cache.edition.ptr_eq(&std::sync::Arc::downgrade(doc))
        {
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
                    if crate::mapping::locate(text, n, page_data, i)
                        .is_some_and(|word| word.start < r.end && word.end > r.start)
                    {
                        boxes.push((index, w.bounds));
                    }
                }
            }
        }
        self.paper_notes = Some(PaperNotes {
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
            egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(202, 146, 41)),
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
        egui::Window::new(if composing { "添加批注" } else { "批注" })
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
            .default_width(260.)
            .default_pos(
                self.caret_screen
                    .or_else(|| ctx.pointer_latest_pos())
                    .unwrap_or(ctx.screen_rect().center())
                    + egui::vec2(0., 5.),
            )
            .show(ctx, |ui| {
                ui.set_max_width(330.);
                ui.add(egui::Label::new(egui::RichText::new(&note.quote).italics()).truncate())
                    .on_hover_text(&note.quote);
                if composing {
                    let response = ui.add(
                        egui::TextEdit::multiline(&mut self.comment)
                            .desired_rows(2)
                            .hint_text("写下批注…"),
                    );
                    if std::mem::take(&mut self.focus_note) {
                        response.request_focus();
                    }
                    submit = ui
                        .add_enabled(
                            !self.comment.trim().is_empty(),
                            egui::Button::new("保存批注"),
                        )
                        .clicked();
                } else {
                    ui.label(&note.comment);
                    submit = ui
                        .small_button(if note.resolved {
                            "重新打开"
                        } else {
                            "标为已解决"
                        })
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
                    .context("这条批注已更新，请重新打开")?;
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
        ui.strong("批注");
        if ui
            .small_button(if self.target.is_some() {
                "重新选取原文"
            } else {
                "为选区留言…"
            })
            .clicked()
        {
            let t = crate::insert::Target::capture(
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
        ui.checkbox(&mut self.resolved, "显示已解决");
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
                "批注对应的文件已移走"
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
                    if page != e.page {
                        e.page = page;
                        e.load_page();
                    }
                    e.highlight = Some((page, b, Instant::now()));
                } else if *view == View::Proof {
                    *view = View::Split;
                }
                e.jump = Some(range);
            } else {
                anyhow::bail!("已打开文件。批注原文已改变或出现多次，无法唯一定位");
            }
        }
        Ok(())
    }
}
