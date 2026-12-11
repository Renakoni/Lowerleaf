use crate::{
    editor::Editor,
    mapping, project,
    revisions::{Anchor, Change, digest},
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
    diff: Option<DiffCard>,
    disk: Option<String>,
    checked: Option<Instant>,
    comment: String,
    resolved: bool,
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
struct DiffCard {
    change: Change,
    source: bool,
    rows: [egui::text::LayoutJob; 2],
}
fn diff_job(ui: &egui::Ui, change: &Change, added: bool, source: bool) -> egui::text::LayoutJob {
    use egui::{Color32, FontId, TextFormat, text::LayoutJob};
    let accent = if added {
        Color32::from_rgb(156, 230, 198)
    } else {
        Color32::from_rgb(243, 183, 178)
    };
    let strong = if added {
        Color32::from_rgb(43, 98, 78)
    } else {
        Color32::from_rgb(113, 63, 69)
    };
    let font = if source {
        FontId::monospace(13.)
    } else {
        FontId::proportional(14.)
    };
    let mut job = LayoutJob::default();
    let (old_range, new_range) = mapping::changed_bytes(&change.old, &change.new);
    let excerpt = |s: &str, r: std::ops::Range<usize>| {
        if source {
            s.to_owned()
        } else {
            let prose = if crate::writing::raw_markup(s, true) {
                let start = s[..r.start].rfind('\n').map_or(0, |i| i + 1);
                let end = r.end + s[r.end..].find('\n').unwrap_or(s.len() - r.end);
                &s[start..end]
            } else {
                s
            };
            crate::writing::displayed(crate::blocks::title(prose.trim_end()).unwrap_or(prose)).0
        }
    };
    let (mut before, mut after) = (
        excerpt(&change.old, old_range),
        excerpt(&change.new, new_range),
    );
    if before == after {
        before.clone_from(&change.old);
        after.clone_from(&change.new);
    }
    let display = |s: &str| {
        if change.old.trim_end() == change.new.trim_end() {
            s.replace("\r\n", "\n")
                .replace('\n', "↵\n")
                .replace(' ', "·")
        } else {
            s.trim_end().to_owned()
        }
    };
    let (before, after) = (display(&before), display(&after));
    let diff = similar::TextDiff::configure()
        .timeout(Duration::from_millis(8))
        .diff_unicode_words(&before, &after);
    for piece in diff.iter_all_changes() {
        use similar::ChangeTag::*;
        if (added && piece.tag() == Delete) || (!added && piece.tag() == Insert) {
            continue;
        }
        let mut fmt = TextFormat::simple(font.clone(), ui.visuals().text_color());
        if piece.tag() != Equal {
            fmt.background = strong;
            fmt.color = accent;
        }
        job.append(piece.value(), 0., fmt);
    }
    job
}
fn diff_row(ui: &mut egui::Ui, job: &egui::text::LayoutJob, added: bool) {
    use egui::{Color32, RichText};
    let accent = if added {
        Color32::from_rgb(156, 230, 198)
    } else {
        Color32::from_rgb(243, 183, 178)
    };
    let fill = if added {
        Color32::from_rgb(37, 66, 60)
    } else {
        Color32::from_rgb(68, 49, 55)
    };
    egui::Frame::new()
        .fill(fill)
        .corner_radius(3)
        .inner_margin(6)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(
                    RichText::new(if added { "+" } else { "−" })
                        .color(accent)
                        .strong(),
                );
                ui.add(egui::Label::new(job.clone()).wrap().selectable(true));
            });
        });
}

fn change_list(
    ui: &mut egui::Ui,
    e: &mut Editor,
    view: View,
    cache: &mut Option<DiffCard>,
) -> Result<()> {
    ui.horizontal(|ui| {
        ui.strong("段落建议");
        ui.small(e.revisions.pending.len().to_string());
    });
    if e.revisions.pending.is_empty() {
        ui.weak("在源码或排版页改写，建议会出现在这里。");
        return Ok(());
    }
    let mut action = None;
    let mut navigate = None;
    for (i, c) in e.revisions.pending.iter().enumerate() {
        let mark = e
            .edition
            .as_ref()
            .and_then(|doc| doc.review_marks.iter().find(|m| m.id == c.id));
        let selected = e.selected_change.as_ref().map_or(i == 0, |id| id == &c.id);
        let pos = mark.map_or_else(
            || c.file.display().to_string(),
            |m| format!("{} · L{}", c.file.display(), m.line),
        );
        if ui.selectable_label(selected, &pos).clicked() {
            e.selected_change = Some(c.id.clone());
            if let Some(m) = mark {
                navigate = Some((c.file.clone(), m.span.clone(), m.line));
            }
        }
        if selected {
            if !e.pending && e.error.is_none() && mark.is_none() {
                ui.small("原文有变动或建议重叠，请核对");
            }
            let source = view != View::Proof;
            if cache
                .as_ref()
                .is_none_or(|d| &d.change != c || d.source != source)
            {
                *cache = Some(DiffCard {
                    change: c.clone(),
                    source,
                    rows: [
                        diff_job(ui, c, false, source),
                        diff_job(ui, c, true, source),
                    ],
                });
            }
            let rows = &cache.as_ref().unwrap().rows;
            if !c.old.is_empty() {
                diff_row(ui, &rows[0], false);
            }
            if !c.new.is_empty() {
                diff_row(ui, &rows[1], true);
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !e.composing && !e.conflict,
                        egui::Button::new("接受").fill(crate::ui::GREEN),
                    )
                    .clicked()
                {
                    action = Some((c.clone(), true));
                }
                if ui
                    .add_enabled(!e.composing && !e.conflict, egui::Button::new("拒绝"))
                    .clicked()
                {
                    action = Some((c.clone(), false));
                }
            });
        } else {
            let line = if c.new.is_empty() { &c.old } else { &c.new };
            ui.add(egui::Label::new(egui::RichText::new(line.trim()).weak()).truncate());
        }
        ui.separator();
    }
    if let Some((c, accept)) = action {
        e.decide(&c, accept)?;
    } else if let Some((file, span, line)) = navigate {
        e.flush()?;
        e.block = None;
        e.switch(&file)?;
        if !e.pending
            && e.edition
                .as_ref()
                .is_some_and(|d| d.inputs.texts.get(&file) == Some(&e.draft))
        {
            e.jump = Some(span);
            if view != View::Source
                && let Ok((p, b)) = e.edition.as_ref().unwrap().forward(&file, line)
            {
                if e.page != p {
                    e.page = p;
                    e.load_page();
                }
                e.highlight = Some((p, b, Instant::now()));
            }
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
        if let Some(d) = &mut e.untitled {
            d.project_name.get_or_insert_with(|| "manuscript".into());
            d.blank = false;
        }
        Ok(())
    }
    pub fn pane(&mut self, ui: &mut egui::Ui, e: &mut Editor, view: &mut View) -> Result<()> {
        let path = e.root.join(".lowerleaf").join("reviews.json");
        if path.exists() {
            ensure!(
                path.canonicalize()?.starts_with(&e.root),
                "批注文件位于工程外"
            );
        }
        if self
            .checked
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(600))
        {
            self.load(&path)?;
        }
        if e.reviewing {
            egui::ScrollArea::vertical()
                .id_salt("suggestions")
                .max_height(ui.available_height() * 0.62)
                .auto_shrink([false, true])
                .show(ui, |ui| change_list(ui, e, *view, &mut self.diff))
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
        let mut add = false;
        if let Some(note) = &self.target {
            ui.small(format!("{} · L{}", note.file.display(), note.line));
            ui.add(egui::Label::new(&note.quote).truncate())
                .on_hover_text(&note.quote);
            let field = ui.add(
                egui::TextEdit::multiline(&mut self.comment)
                    .hint_text("写下批注…")
                    .desired_rows(2),
            );
            if std::mem::take(&mut self.focus_note) {
                field.request_focus();
            }
            ui.horizontal(|ui| {
                add = ui
                    .add_enabled(
                        !self.comment.trim().is_empty() && !e.conflict,
                        egui::Button::new("保存批注"),
                    )
                    .clicked();
                if ui.small_button("取消").clicked() {
                    self.target = None;
                    self.comment.clear();
                }
            });
        }
        ui.checkbox(&mut self.resolved, "显示已解决");
        let mut toggle = None;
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
                    if ui
                        .small_button(if note.resolved {
                            "重新打开"
                        } else {
                            "标为已解决"
                        })
                        .clicked()
                    {
                        toggle = Some(index);
                    }
                    ui.separator();
                }
            });
        if let Some(i) = jump {
            let n = &self.notes[i];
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
        if add || toggle.is_some() {
            if add {
                let mut note = self.target.clone().context("请先选择原文")?;
                note.comment = self.comment.trim().into();
                self.notes.push(note);
            }
            if let Some(i) = toggle {
                self.notes[i].resolved = !self.notes[i].resolved;
            }
            if let Err(err) = self.save(e, &path) {
                if add {
                    self.notes.pop();
                }
                if let Some(i) = toggle {
                    self.notes[i].resolved = !self.notes[i].resolved;
                }
                self.checked = None;
                return Err(err);
            }
            if add {
                self.comment.clear();
                self.target = None;
            }
        }
        Ok(())
    }
}
