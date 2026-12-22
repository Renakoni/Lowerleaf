use super::{Dialog, Navigator, Tab, theme, toolbar};
use crate::i18n::Text;
use crate::{app::editing::View, editor::Editor, project};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, AtomExt};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

fn destination(root: &Path, name: &str) -> Result<PathBuf> {
    let p = Path::new(name.trim());
    ensure!(
        !p.as_os_str().is_empty()
            && p.components().all(|c| {
                let Component::Normal(name) = c else {
                    return false;
                };
                name.to_str().is_some_and(|s| {
                    project::files::valid_name(s)
                        && ![".git", ".lowerleaf", "target", "node_modules"]
                            .iter()
                            .any(|v| s.eq_ignore_ascii_case(v))
                })
            }),
        Text::ProjectRelative.get()
    );
    let target = root.join(p);
    let parent = target.parent().context(Text::FolderMissing.get())?;
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .context(Text::ProjectMissing.get())?;
    ensure!(
        existing.canonicalize()?.starts_with(root),
        Text::OutsideProject.get()
    );
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()?.starts_with(root),
        Text::OutsideProject.get()
    );
    Ok(target)
}

impl Navigator {
    pub fn dialogs(&mut self, ctx: &egui::Context, e: &mut Editor, view: &mut View) -> Result<()> {
        if matches!(self.dialog, Some(Dialog::QuickOpen { .. })) {
            self.update(e);
        }
        let Some(dialog) = &mut self.dialog else {
            return Ok(());
        };
        let mut ok = false;
        let mut close = false;
        let mut picked = None;
        let modal = crate::app::dialogs::dialog(ctx, "project-action").show(ctx, |ui| {
            ui.set_width(458.);
            match dialog {
                Dialog::Replace(batch) => batch.confirm(ui, &self.search),
                Dialog::QuickOpen {
                    query,
                    selected,
                    focus,
                } => {
                    ui.heading(Text::QuickOpenTitle.get());
                    ui.add_space(6.);
                    let field = toolbar::search(ui, query, Text::PathHint);
                    ui.add_space(6.);
                    if std::mem::take(focus) {
                        field.request_focus();
                    }
                    if field.changed() {
                        *selected = 0;
                    }
                    let needle = query.trim().replace('\\', "/").to_lowercase();
                    let files: Vec<_> = e
                        .inputs
                        .iter()
                        .flat_map(|i| i.paths())
                        .chain(&self.extra)
                        .filter(|p| {
                            p.to_string_lossy()
                                .replace('\\', "/")
                                .to_lowercase()
                                .contains(&needle)
                        })
                        .collect();
                    *selected = (*selected).min(files.len().saturating_sub(1));
                    let mut moved = field.changed();
                    if !e.composing
                        && !ui.input(|i| i.events.iter().any(|v| matches!(v, egui::Event::Ime(_))))
                    {
                        ui.input_mut(|i| {
                            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                                *selected = (*selected + 1).min(files.len().saturating_sub(1));
                                moved = true;
                            }
                            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                                *selected = selected.saturating_sub(1);
                                moved = true;
                            }
                            if i.key_pressed(egui::Key::Enter) {
                                picked = files.get(*selected).map(|p| (*p).clone());
                            }
                        });
                    }
                    if files.is_empty() {
                        ui.weak(Text::NoMatches.get());
                    }
                    egui::ScrollArea::vertical()
                        .max_height(260.)
                        .show(ui, |ui| {
                            for (i, p) in files.iter().enumerate() {
                                let (icon, ink) = toolbar::file_icon(ui, p);
                                let name = p.display().to_string();
                                let row = ui
                                    .add(
                                        egui::Button::selectable(
                                            i == *selected,
                                            (
                                                toolbar::glyph(icon, 16.).color(ink),
                                                name.as_str().atom_shrink(true),
                                            ),
                                        )
                                        .min_size(egui::vec2(ui.available_width(), 34.))
                                        .truncate(),
                                    )
                                    .on_hover_text(name);
                                if i == *selected && moved {
                                    row.scroll_to_me(None);
                                }
                                if row.clicked() {
                                    picked = Some((*p).clone());
                                }
                            }
                        });
                }
                Dialog::New(name) | Dialog::Import(_, name) => {
                    ui.heading(Text::AddProjectFile.get());
                    ui.add_space(8.);
                    ui.label(Text::RelativePath.get());
                    let hint = if e.is_typst() {
                        "sections/methods.typ"
                    } else {
                        "sections/methods.tex"
                    };
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .hint_text(hint)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(9, 7)),
                    );
                }
                Dialog::Folder(name) => {
                    ui.heading(Text::NewProjectFolder.get());
                    ui.add_space(8.);
                    ui.label(Text::RelativePath.get());
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .desired_width(f32::INFINITY)
                            .margin(egui::Margin::symmetric(9, 7)),
                    );
                }
            }
            let action = match dialog {
                Dialog::Replace(_) => Some(Text::ReplaceAll),
                Dialog::New(_) | Dialog::Import(..) => Some(Text::Add),
                Dialog::Folder(_) => Some(Text::Create),
                Dialog::QuickOpen { .. } => None,
            };
            ui.add_space(15.);
            theme::actions(ui, |ui| {
                if let Some(action) = action {
                    ok = theme::primary(ui, action.get(), 108.).clicked();
                }
                let label = if action.is_some() {
                    Text::Cancel
                } else {
                    Text::Close
                };
                close = ui
                    .add_sized([86., 34.], egui::Button::new(label.get()))
                    .clicked();
            });
        });
        if let Some(p) = picked {
            self.dialog = None;
            return self.open(ctx, e, view, &p, None);
        }
        if ok {
            match self.dialog.as_ref().unwrap() {
                Dialog::Replace(batch) => {
                    let result = batch.apply(ctx, e);
                    self.dialog = None;
                    self.search.focus = true;
                    return result;
                }
                Dialog::New(name) | Dialog::Import(_, name) => {
                    let rel = Path::new(name.trim());
                    let import = matches!(self.dialog, Some(Dialog::Import(..)));
                    let mixed = e
                        .inputs
                        .as_ref()
                        .is_some_and(|i| i.texts.keys().any(|p| project::is_typst(p)));
                    let kind = project::files::Kind::in_project(
                        rel,
                        if mixed { Path::new("") } else { &e.main },
                    );
                    ensure!(
                        kind == project::files::Kind::Source
                            || import && (kind.is_input() || kind == project::files::Kind::Artwork),
                        Text::FileType.get()
                    );
                    e.flush()?;
                    let target = destination(&e.root, name)?;
                    ensure!(!target.exists(), Text::AlreadyExists.get());
                    let mut temp = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
                    if let Some(Dialog::Import(src, _)) = &self.dialog {
                        io::copy(&mut fs::File::open(src)?, &mut temp)?;
                    }
                    temp.persist_noclobber(&target)?;
                    if let Some(d) = &mut e.untitled {
                        d.project_name.get_or_insert_with(|| "manuscript".into());
                        d.blank = false;
                    }
                    let file = target.strip_prefix(&e.root)?;
                    if kind == project::files::Kind::Source
                        && project::files::read_source(&target).is_ok()
                    {
                        e.block = None;
                        e.switch(file)?;
                        e.compilation.external.local(file, &e.base);
                        self.requested = Some(crate::app::groups::Tab::File(file.into()));
                        if *view == View::Proof {
                            *view = View::Split;
                        }
                    } else {
                        self.requested = Some(crate::app::groups::Tab::Resource(file.into()));
                    }
                    e.project_changed();
                }
                Dialog::Folder(name) => {
                    let p = destination(&e.root, name)?;
                    fs::create_dir(&p)?;
                    if let Some(d) = &mut e.untitled {
                        d.project_name.get_or_insert_with(|| "manuscript".into());
                        d.blank = false;
                    }
                    e.project_changed();
                    self.tab = Tab::Files;
                }
                _ => {}
            }
        }
        if ok || close || modal.should_close() {
            self.dialog = None;
        }
        Ok(())
    }
}
