use crate::{
    editor::Editor,
    mapping, project,
    workspace::{View, editing_id},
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

#[derive(Serialize, Deserialize)]
struct Note {
    file: PathBuf,
    line: usize,
    quote: String,
    comment: String,
    resolved: bool,
}
#[derive(Default)]
pub struct Review {
    notes: Vec<Note>,
    disk: Option<String>,
    checked: Option<Instant>,
    comment: String,
    resolved: bool,
}
fn location(note: &Note, text: &str) -> Option<(usize, std::ops::Range<usize>)> {
    if let Some(r) = mapping::line_range(text, note.line)
        && text[r.clone()].trim() == note.quote
    {
        return Some((note.line, r));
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
impl Review {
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
        let pos = egui::TextEdit::load_state(ui.ctx(), editing_id(e, View::Source))
            .and_then(|s| s.cursor.char_range())
            .map_or(0, |c| c.primary.index);
        let line = e
            .draft
            .replace("\r\n", "\n")
            .chars()
            .take(pos)
            .filter(|c| *c == '\n')
            .count()
            + 1;
        let quote = e
            .draft
            .lines()
            .nth(line - 1)
            .unwrap_or("")
            .trim()
            .to_owned();
        ui.label(egui::RichText::new("工程批注").strong());
        ui.small(format!("{} · 第 {line} 行", e.file.display()));
        ui.add(
            egui::TextEdit::multiline(&mut self.comment)
                .hint_text("为这行原文添加批注")
                .desired_rows(2),
        );
        let add = ui
            .add_enabled(
                *view != View::Proof
                    && !quote.is_empty()
                    && !self.comment.trim().is_empty()
                    && !e.conflict,
                egui::Button::new("添加批注"),
            )
            .on_hover_text("在源码中选择原文，再添加批注")
            .clicked();
        ui.separator();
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
            if *view == View::Proof {
                *view = View::Split;
            }
            if let Some((_, range)) = location(n, &e.draft) {
                e.jump = Some(range);
            } else {
                anyhow::bail!("已打开文件。批注原文已改变或出现多次，无法唯一定位");
            }
        }
        if add || toggle.is_some() {
            if add {
                self.notes.push(Note {
                    file: e.file.clone(),
                    line,
                    quote,
                    comment: self.comment.trim().into(),
                    resolved: false,
                });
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
            }
        }
        Ok(())
    }
}
