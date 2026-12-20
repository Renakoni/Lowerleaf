use super::{Dialog, Navigator, Tab};
use crate::i18n::Text;
use crate::{app::editing::View, editor::Editor, project};
use anyhow::{Context, Result, ensure};
use eframe::egui;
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
        let modal = egui::Modal::new("project-action".into()).show(ctx, |ui| {
            ui.set_width(420.);
            match dialog {
                Dialog::Replace(batch) => ok = batch.confirm(ui, &self.search),
                Dialog::QuickOpen {
                    query,
                    selected,
                    focus,
                } => {
                    ui.heading(Text::QuickOpenTitle.get());
                    let field = ui.add(
                        egui::TextEdit::singleline(query)
                            .desired_width(f32::INFINITY)
                            .hint_text(Text::PathHint.get()),
                    );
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
                                let row =
                                    ui.selectable_label(i == *selected, p.display().to_string());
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
                    ui.label(Text::RelativePath.get());
                    ui.add(egui::TextEdit::singleline(name).hint_text(if e.is_typst() {
                        "sections/methods.typ"
                    } else {
                        "sections/methods.tex"
                    }));
                    ok = ui.button(Text::Add.get()).clicked();
                }
                Dialog::Folder(name) => {
                    ui.heading(Text::NewProjectFolder.get());
                    ui.label(Text::RelativePath.get());
                    ui.text_edit_singleline(name);
                    ok = ui.button(Text::Create.get()).clicked();
                }
            }
            if ui.button(Text::Close.get()).clicked() {
                close = true;
            }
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
