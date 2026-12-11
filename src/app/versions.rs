use crate::{
    editor::Editor,
    project::git::{self, History},
};
use anyhow::{Result, ensure};
use eframe::egui;
use std::{path::PathBuf, sync::mpsc, thread};

enum Reply {
    List(History),
    Changed,
    Diff(String, String, String),
    Cloned(PathBuf),
}
#[derive(Default)]
pub struct Versions {
    loaded: Option<PathBuf>,
    data: History,
    task: Option<mpsc::Receiver<Result<Reply>>>,
    note: String,
    message: String,
    diff: Option<(String, String, String)>,
    connect: bool,
    url: String,
    clone_form: bool,
}
impl Versions {
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    fn spawn(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Result<Reply> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.task = Some(rx);
        self.note.clear();
        thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }
    pub fn clone_form(&mut self) {
        self.note.clear();
        self.connect = false;
        self.clone_form = true;
    }
    pub fn poll(&mut self, e: &mut Editor) -> Option<PathBuf> {
        let result = match self.task.as_ref()?.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(anyhow::anyhow!("Git 任务已停止")),
        };
        self.task = None;
        match result {
            Ok(Reply::List(data)) => self.data = data,
            Ok(Reply::Changed) => {
                self.loaded = None;
                self.diff = None;
                self.note = "操作已完成".into();
            }
            Ok(Reply::Diff(hash, text, before)) => self.diff = Some((hash, text, before)),
            Ok(Reply::Cloned(p)) => {
                self.clone_form = false;
                self.url.clear();
                return Some(p);
            }
            Err(err) => {
                self.note = format!("{err:#}");
                e.status = self.note.clone();
            }
        }
        None
    }
    pub fn dialogs(&mut self, ctx: &egui::Context, e: &mut Editor) -> Result<()> {
        if self.clone_form {
            let mut target = None;
            let mut connect = false;
            let modal = egui::Modal::new("clone-project".into()).show(ctx, |ui| {
                ui.set_width(430.);
                ui.heading(if self.connect {
                    "连接 Git 远端"
                } else {
                    "从 Git 克隆工程"
                });
                ui.label("HTTPS 仓库地址");
                ui.text_edit_singleline(&mut self.url);
                ui.small("Overleaf 工程可使用其 Git 地址和系统 Git 已保存的凭据。");
                if !self.note.is_empty() {
                    ui.label(&self.note);
                }
                ui.horizontal(|ui| {
                    if self.connect {
                        connect = ui.button("连接为 origin").clicked();
                    } else if ui.button("选择保存位置…").clicked() {
                        target = rfd::FileDialog::new()
                            .set_title("将工程克隆到新文件夹")
                            .set_file_name("manuscript")
                            .save_file();
                    }
                    if ui.button("取消").clicked() {
                        self.clone_form = false;
                    }
                });
            });
            if modal.should_close() {
                self.clone_form = false;
            }
            if connect || target.is_some() {
                let url = match git::remote_url(&self.url) {
                    Ok(url) => url,
                    Err(err) => {
                        self.note = err.to_string();
                        return Ok(());
                    }
                };
                if connect {
                    let root = e.root.clone();
                    self.connect = false;
                    self.clone_form = false;
                    self.spawn(ctx, move || {
                        git::connect(&root, &url)?;
                        Ok(Reply::Changed)
                    });
                } else if let Some(path) = target {
                    ensure!(!path.exists(), "请选择尚不存在的文件夹");
                    self.spawn(ctx, move || {
                        git::clone(&url, &path)?;
                        Ok(Reply::Cloned(path))
                    });
                }
            }
        }
        if let Some((hash, text, before)) = &self.diff {
            let hash = hash.clone();
            let mut restore = false;
            let mut close = false;
            let modal = egui::Modal::new("revision-diff".into()).show(ctx, |ui| {
                ui.set_width(ctx.screen_rect().width().min(700.) - 68.);
                ui.heading(format!("{} · {}", e.file.display(), &hash[..8]));
                ui.label("所选版本与当前文件的差异");
                egui::ScrollArea::both()
                    .max_height(ctx.screen_rect().height() * 0.46)
                    .show(ui, |ui| {
                        ui.monospace(if text.is_empty() {
                            "文件内容相同"
                        } else {
                            text
                        });
                    });
                ui.horizontal(|ui| {
                    restore = ui
                        .add_enabled(
                            !text.is_empty() && !e.conflict,
                            egui::Button::new("用此版本替换当前文件"),
                        )
                        .clicked();
                    close = ui.button("关闭").clicked();
                });
            });
            if restore {
                e.flush()?;
                ensure!(
                    &e.base == before && e.current_text(&e.file)? == *before,
                    "文件已更新，请重新查看差异"
                );
                let mut old = git::file_at(&e.root, &e.file, &hash)?;
                if before.contains("\r\n") && !before.replace("\r\n", "").contains('\n') {
                    old = old.replace("\r\n", "\n").replace('\n', "\r\n");
                }
                e.write_text(&e.file.clone(), before, &old)?;
                e.reload()?;
                self.note = "已恢复到所选版本".into();
            }
            if close || restore || modal.should_close() {
                self.diff = None;
            }
        }
        if self.busy() {
            egui::Modal::new("git-working".into()).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在执行 Git 操作…");
                });
            });
        }
        Ok(())
    }
    pub fn modal_open(&self) -> bool {
        self.clone_form || self.diff.is_some() || self.busy()
    }
    pub fn pane(&mut self, ui: &mut egui::Ui, e: &mut Editor) -> Result<()> {
        let root = e.root.clone();
        let file = e.file.clone();
        let ctx = ui.ctx().clone();
        if self.loaded.as_ref() != Some(&file) && !self.busy() {
            self.loaded = Some(file.clone());
            self.data = Default::default();
            let (r, f) = (root.clone(), file.clone());
            self.spawn(&ctx, move || Ok(Reply::List(git::history(&r, &f)?)));
        }
        ui.strong("版本历史");
        ui.small(e.file.display().to_string());
        ui.separator();
        if !self.note.is_empty() {
            ui.label(&self.note);
        }
        if self.busy() {
            return Ok(());
        }
        if !self.data.repo {
            ui.label(if e.untitled.is_some() {
                "保存工程后即可建立版本历史。"
            } else {
                "此工程目录还没有 Git 仓库。"
            });
            if ui
                .add_enabled(
                    e.untitled.is_none(),
                    egui::Button::new("在此目录初始化 Git"),
                )
                .on_hover_text(root.display().to_string())
                .clicked()
            {
                let r = root.clone();
                self.spawn(&ctx, move || {
                    git::init(&r)?;
                    Ok(Reply::Changed)
                });
            }
            if ui.button("从 Git 克隆…").clicked() {
                self.clone_form();
            }
            return Ok(());
        }
        ui.label(format!("分支  {}", self.data.branch));
        if !self.data.remote && ui.button("连接远端…").clicked() {
            self.clone_form = true;
            self.connect = true;
            self.note.clear();
        }

        ui.add(egui::TextEdit::singleline(&mut self.message).hint_text("版本说明"));
        if ui
            .add_enabled(
                !self.message.trim().is_empty() && !e.conflict,
                egui::Button::new(if e.reviewing {
                    "提交当前文件和审阅意见"
                } else {
                    "提交当前文件"
                }),
            )
            .clicked()
        {
            e.flush()?;
            let msg = self.message.trim().to_owned();
            let mut paths = vec![file.clone()];
            if e.reviewing {
                paths.extend(
                    [
                        crate::project::revisions::FILE,
                        ".lowerleaf/reviews.json",
                        ".lowerleaf/project-id",
                    ]
                    .iter()
                    .map(PathBuf::from)
                    .filter(|p| root.join(p).is_file()),
                );
            }
            let r = root.clone();
            self.spawn(&ctx, move || {
                git::commit(&r, &paths, &msg)?;
                Ok(Reply::Changed)
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (label, pull) in [("拉取", true), ("推送", false)] {
                if ui
                    .add_enabled(
                        self.data.remote && !self.busy() && !e.conflict,
                        egui::Button::new(label),
                    )
                    .on_hover_text("使用当前分支跟踪的 Git 远端")
                    .clicked()
                {
                    if let Err(err) = e.flush() {
                        self.note = err.to_string();
                        return;
                    }
                    e.block = None;
                    let r = root.clone();
                    self.spawn(&ctx, move || {
                        git::sync(&r, pull)?;
                        Ok(Reply::Changed)
                    });
                }
            }
            if ui.button("刷新").clicked() {
                self.loaded = None;
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            if self.data.commits.is_empty() {
                ui.small("当前文件还没有提交记录。");
            }
            let mut selected = None;
            for rev in &self.data.commits {
                if ui.selectable_label(false, &rev.title).clicked() {
                    selected = Some(rev.hash.clone());
                }
                ui.small(format!("{}  ·  {}", rev.date, &rev.hash[..8]));
                ui.separator();
            }
            if let Some(hash) = selected {
                if let Err(err) = e.flush() {
                    self.note = err.to_string();
                    return;
                }
                let before = e.base.clone();
                self.spawn(&ctx, move || {
                    let diff = git::diff(&root, &file, &hash)?;
                    Ok(Reply::Diff(hash, diff, before))
                });
            }
        });
        Ok(())
    }
}
