use super::{Dialog, Navigator, Tab};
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
            && p.components().all(|c| matches!(c, Component::Normal(_)))
            && !p
                .components()
                .any(|c| c.as_os_str().to_str().is_some_and(|s| [
                    ".git",
                    ".lowerleaf",
                    "target",
                    "node_modules"
                ]
                .iter()
                .any(|v| s.eq_ignore_ascii_case(v))))
            && !name.contains([':', '*', '?', '"', '<', '>', '|']),
        "请输入工程内的相对文件名"
    );
    let target = root.join(p);
    let parent = target.parent().context("缺少文件夹")?;
    let existing = parent
        .ancestors()
        .find(|p| p.exists())
        .context("找不到工程目录")?;
    ensure!(
        existing.canonicalize()?.starts_with(root),
        "目标文件夹位于工程外"
    );
    fs::create_dir_all(parent)?;
    ensure!(
        parent.canonicalize()?.starts_with(root),
        "目标文件夹位于工程外"
    );
    Ok(target)
}

impl Navigator {
    pub fn dialogs(&mut self, ctx: &egui::Context, e: &mut Editor, view: &mut View) -> Result<()> {
        let Some(dialog) = &mut self.dialog else {
            return Ok(());
        };
        let mut ok = false;
        let mut close = false;
        let mut picked = None;
        let modal = egui::Modal::new("project-action".into()).show(ctx, |ui| {
            ui.set_width(420.);
            match dialog {
                Dialog::QuickOpen {
                    query,
                    selected,
                    focus,
                } => {
                    ui.heading("快速打开工程文件");
                    let field = ui.add(
                        egui::TextEdit::singleline(query)
                            .desired_width(f32::INFINITY)
                            .hint_text("输入文件名或相对路径"),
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
                        ui.weak("没有匹配的工程文件");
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
                    ui.heading("添加工程文件");
                    ui.label("相对路径");
                    ui.add(egui::TextEdit::singleline(name).hint_text("sections/methods.tex"));
                    ok = ui.button("添加").clicked();
                }
                Dialog::Asset(p, img) => {
                    ui.heading(p.file_name().unwrap_or_default().to_string_lossy());
                    ui.label(p.display().to_string());
                    if let Some(im) = img {
                        ui.add(
                            egui::Image::new(&*im)
                                .max_width(410.)
                                .max_height(320.)
                                .maintain_aspect_ratio(true),
                        );
                    }
                    if ui.button("在文件夹中显示").clicked() {
                        ok = true;
                    }
                }
                Dialog::Folder(name) => {
                    ui.heading("新建工程文件夹");
                    ui.label("相对路径");
                    ui.text_edit_singleline(name);
                    ok = ui.button("创建").clicked();
                }
                Dialog::Master(p) => {
                    ui.heading("更改编译主文件");
                    ui.label(p.display().to_string());
                    ok = ui.button("使用此文件重新排版").clicked();
                }
            }
            if ui.button("关闭").clicked() {
                close = true;
            }
        });
        if let Some(p) = picked {
            self.dialog = None;
            return self.open(ctx, e, view, &p, None);
        }
        if ok {
            match self.dialog.as_ref().unwrap() {
                Dialog::Asset(p, _) => {
                    project::reveal(&e.root.join(p))?;
                    return Ok(());
                }
                Dialog::New(name) | Dialog::Import(_, name) => {
                    let rel = Path::new(name.trim());
                    let import = matches!(self.dialog, Some(Dialog::Import(..)));
                    ensure!(
                        project::editable(rel) || import && project::asset(rel),
                        "请选择支持的工程源文件或资源类型"
                    );
                    e.flush()?;
                    let target = destination(&e.root, name)?;
                    ensure!(!target.exists(), "同名文件已存在");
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
                    if project::editable(file) && fs::read_to_string(&target).is_ok() {
                        e.flush()?;
                        e.block = None;
                        e.switch(file)?;
                        if *view == View::Proof {
                            *view = View::Split;
                        }
                    }
                    e.refresh()?;
                }
                Dialog::Folder(name) => {
                    let p = destination(&e.root, name)?;
                    fs::create_dir(&p)?;
                    if let Some(d) = &mut e.untitled {
                        d.project_name.get_or_insert_with(|| "manuscript".into());
                        d.blank = false;
                    }
                    e.refresh()?;
                    self.tab = Tab::Files;
                }
                Dialog::Master(file) => {
                    e.flush()?;
                    let entry = e.root.join(file);
                    let mut next = Editor::open_in(&entry, Some(&e.root), ctx)?;
                    ensure!(next.main == *file, "此文件指向另一个编译主文件");
                    crate::project::draft::remember_main(&e.root, file)?;
                    next.untitled = e.untitled.take();
                    if let Some(d) = &mut next.untitled {
                        d.entry = entry;
                    }
                    if e.reviewing {
                        next.set_review(true)?;
                    }
                    *e = next;
                    *self = Self::default();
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
