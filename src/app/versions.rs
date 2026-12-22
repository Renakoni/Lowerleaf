use crate::i18n::{self, Text};
use crate::{
    app::{
        theme,
        toolbar::{self, Glyph},
    },
    editor::Editor,
    project::git::{self, History},
};
use anyhow::{Result, ensure};
use eframe::egui::{self, Align, AtomExt, FontId, Layout, RichText};
use std::{path::PathBuf, sync::mpsc, thread};

enum Reply {
    List(History),
    Changed,
    Diff(String, String, String),
    Cloned(PathBuf),
}

fn revision_diff(ui: &egui::Ui, text: &str) -> egui::text::LayoutJob {
    let colors = theme::colors(ui);
    let mut job = egui::text::LayoutJob::default();
    let mut in_hunk = false;
    for line in text.split_inclusive('\n') {
        let (ink, background) = match line.as_bytes()[0] {
            b'@' => {
                in_hunk = true;
                (colors.muted, colors.canvas)
            }
            b'-' if in_hunk => (colors.danger, colors.removed),
            b'+' if in_hunk => (colors.green, colors.added),
            _ if in_hunk => (colors.ink, egui::Color32::TRANSPARENT),
            _ => (colors.muted, egui::Color32::TRANSPARENT),
        };
        let mut style = egui::TextFormat::simple(FontId::monospace(13.), ink);
        style.background = background;
        style.line_height = Some(20.);
        job.append(line, 0., style);
    }
    job
}

#[derive(Default)]
pub struct Versions {
    loaded: Option<(PathBuf, u16)>,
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
            Err(_) => Err(anyhow::anyhow!(Text::GitStopped.get())),
        };
        self.task = None;
        match result {
            Ok(Reply::List(data)) => self.data = data,
            Ok(Reply::Changed) => {
                self.loaded = None;
                self.diff = None;
                self.note = Text::Completed.get().into();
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
            let modal = crate::app::dialogs::dialog(ctx, "clone-project").show(ctx, |ui| {
                ui.set_width(430.);
                ui.heading(if self.connect {
                    Text::ConnectGit.get()
                } else {
                    Text::CloneTitle.get()
                });
                ui.add_space(9.);
                ui.label(Text::RepoUrl.get());
                ui.add(
                    egui::TextEdit::singleline(&mut self.url)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(9, 7)),
                );
                ui.label(RichText::new(Text::OverleafGit.get()).color(theme::colors(ui).muted));
                if !self.note.is_empty() {
                    ui.label(&self.note);
                }
                ui.add_space(14.);
                theme::actions(ui, |ui| {
                    if self.connect {
                        connect = theme::primary(ui, Text::ConnectOrigin.get(), 138.).clicked();
                    } else if theme::primary(ui, Text::ChooseLocation.get(), 154.).clicked() {
                        target = rfd::FileDialog::new()
                            .set_title(Text::CloneToFolder.get())
                            .set_file_name("manuscript")
                            .save_file();
                    }
                    if ui
                        .add_sized([86., 34.], egui::Button::new(Text::Cancel.get()))
                        .clicked()
                    {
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
                    ensure!(!path.exists(), Text::ChooseNewFolder.get());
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
            let modal = crate::app::dialogs::dialog(ctx, "revision-diff").show(ctx, |ui| {
                ui.set_width(ctx.screen_rect().width().min(700.) - 68.);
                ui.label(theme::title(Text::DiffTitle.get(), 18.));
                let file = format!("{} · {}", e.file.display(), &hash[..8]);
                ui.add(
                    egui::Label::new(RichText::new(&file).color(theme::colors(ui).muted))
                        .truncate(),
                )
                .on_hover_text(&file);
                ui.add_space(8.);
                egui::Frame::new()
                    .inner_margin(12)
                    .fill(theme::colors(ui).chrome)
                    .corner_radius(8)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::both()
                            .max_height(ctx.screen_rect().height() * 0.44)
                            .show(ui, |ui| {
                                if text.is_empty() {
                                    ui.label(Text::SameFile.get());
                                } else {
                                    ui.add(egui::Label::new(revision_diff(ui, text)).extend());
                                }
                            });
                    });
                ui.add_space(12.);
                theme::actions(ui, |ui| {
                    restore = ui
                        .add_enabled_ui(!text.is_empty() && !e.conflict, |ui| {
                            theme::filled(
                                ui,
                                Text::RestoreRevision.get(),
                                198.,
                                theme::colors(ui).danger,
                            )
                            .clicked()
                        })
                        .inner;
                    close = ui
                        .add_sized([86., 34.], egui::Button::new(Text::Close.get()))
                        .clicked();
                });
            });
            if restore {
                e.flush()?;
                ensure!(&e.base == before, Text::RecheckDiff.get());
                let mut old = git::file_at(&e.root, &e.file, &hash)?;
                if before.contains("\r\n") && !before.replace("\r\n", "").contains('\n') {
                    old = old.replace("\r\n", "\n").replace('\n', "\r\n");
                }
                e.write_text(&e.file.clone(), before, &old)?;
                e.reload()?;
                self.note = Text::RestoredRevision.get().into();
            }
            if close || restore || modal.should_close() {
                self.diff = None;
            }
        }
        if self.busy() {
            crate::app::dialogs::dialog(ctx, "git-working").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(Text::GitRunning.get());
                });
            });
        }
        Ok(())
    }
    pub fn modal_open(&self) -> bool {
        self.clone_form || self.diff.is_some() || self.busy()
    }
    pub fn pane(&mut self, ui: &mut egui::Ui, e: &mut Editor, limit: u16) -> Result<()> {
        let colors = theme::colors(ui);
        let root = e.root.clone();
        let file = e.file.clone();
        let ctx = ui.ctx().clone();
        if self
            .loaded
            .as_ref()
            .is_none_or(|(f, n)| f != &file || *n != limit)
            && !self.busy()
        {
            self.loaded = Some((file.clone(), limit));
            self.data = Default::default();
            let (r, f) = (root.clone(), file.clone());
            self.spawn(&ctx, move || Ok(Reply::List(git::history(&r, &f, limit)?)));
        }
        ui.horizontal(|ui| {
            ui.label(theme::title(Text::History.get(), 14.));
            if self.data.repo {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if toolbar::icon_button(ui, Glyph::RefreshCw, Text::Refresh.get()).clicked() {
                        self.loaded = None;
                    }
                });
            }
        });
        ui.horizontal(|ui| {
            let (icon, ink) = toolbar::file_icon(ui, &e.file);
            ui.label(toolbar::glyph(icon, 16.).color(ink));
            let label = e.file.to_string_lossy();
            ui.add(egui::Label::new(label.as_ref()).truncate())
                .on_hover_text(label.as_ref());
        });
        ui.separator();
        if !self.note.is_empty() {
            ui.label(&self.note);
        }
        if self.busy() {
            return Ok(());
        }
        if !self.data.repo {
            let init = ui
                .vertical_centered(|ui| {
                    ui.add_space((ui.available_height() * 0.11).min(70.));
                    ui.label(toolbar::glyph(Glyph::GitBranch, 34.).color(colors.muted));
                    ui.add_space(6.);
                    let message = if e.untitled.is_some() {
                        Text::SaveForHistory
                    } else {
                        Text::NoRepository
                    };
                    ui.label(RichText::new(message.get()).color(colors.muted));
                    ui.add_space(9.);
                    let width = ui.available_width().min(170.);
                    let init = ui
                        .add_enabled_ui(e.untitled.is_none(), |ui| {
                            theme::primary(ui, Text::InitGit.get(), width)
                                .on_hover_text(root.display().to_string())
                                .clicked()
                        })
                        .inner;
                    if ui
                        .add_sized([width, 34.], egui::Button::new(Text::CloneMenu.get()))
                        .clicked()
                    {
                        self.clone_form();
                    }
                    init
                })
                .inner;
            if init {
                let r = root.clone();
                self.spawn(&ctx, move || {
                    git::init(&r)?;
                    Ok(Reply::Changed)
                });
            }
            return Ok(());
        }
        ui.horizontal(|ui| {
            ui.label(toolbar::glyph(Glyph::GitBranch, 16.).color(colors.green));
            ui.add(egui::Label::new(i18n::branch(&self.data.branch)).truncate())
                .on_hover_text(&self.data.branch);
        });
        if !self.data.remote && ui.button(Text::ConnectRemote.get()).clicked() {
            self.clone_form = true;
            self.connect = true;
            self.note.clear();
        }

        ui.add_space(6.);
        ui.add(
            egui::TextEdit::singleline(&mut self.message)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(8, 7))
                .hint_text(Text::CommitMessage.get()),
        );
        let commit = if e.reviewing {
            Text::CommitReview
        } else {
            Text::CommitFile
        };
        if ui
            .add_enabled_ui(!self.message.trim().is_empty() && !e.conflict, |ui| {
                theme::primary(ui, commit.get(), ui.available_width()).clicked()
            })
            .inner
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
            ui.spacing_mut().button_padding.x = 7.;
            ui.spacing_mut().item_spacing.x = 5.;
            for (label, pull) in [(Text::Pull.get(), true), (Text::Push.get(), false)] {
                if ui
                    .add_enabled(
                        self.data.remote && !self.busy() && !e.conflict,
                        egui::Button::new((
                            toolbar::glyph(
                                if pull {
                                    Glyph::ArrowDown
                                } else {
                                    Glyph::ArrowUp
                                },
                                15.,
                            ),
                            label,
                        )),
                    )
                    .on_hover_text(Text::Upstream.get())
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
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            if self.data.commits.is_empty() {
                ui.weak(Text::NoCommits.get());
            }
            let mut selected = None;
            for rev in &self.data.commits {
                if ui
                    .add(
                        egui::Button::new((
                            toolbar::glyph(Glyph::GitCommitHorizontal, 16.).color(colors.green),
                            rev.title.as_str().atom_shrink(true),
                        ))
                        .frame_when_inactive(false)
                        .truncate(),
                    )
                    .on_hover_text(&rev.title)
                    .clicked()
                {
                    selected = Some(rev.hash.clone());
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("{}  ·  {}", rev.date, &rev.hash[..8]))
                            .size(12.5)
                            .color(colors.muted),
                    )
                    .truncate(),
                );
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
