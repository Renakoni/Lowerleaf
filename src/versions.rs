use crate::{editor::Editor, typeset::command};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

fn git(root: &Path, args: &[&OsStr]) -> Result<String> {
    let out = command("git")
        .arg("--no-pager")
        .arg("--literal-pathspecs")
        .args(args)
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_HTTP_LOW_SPEED_LIMIT", "1")
        .env("GIT_HTTP_LOW_SPEED_TIME", "45")
        .output()
        .context("无法启动 Git，请检查 PATH")?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(if out.stderr.is_empty() {
            &out.stdout
        } else {
            &out.stderr
        })
        .trim()
    );
    String::from_utf8(out.stdout).context("Git 输出不是 UTF-8")
}
fn remote_url(value: &str) -> Result<String> {
    let url = value.trim();
    let authority = url
        .strip_prefix("https://")
        .and_then(|v| v.split_once('/'))
        .filter(|(_, p)| !p.is_empty())
        .map(|(host, _)| host)
        .context("请输入完整的 HTTPS Git 仓库地址")?;
    let host = authority.strip_prefix("git@").unwrap_or(authority);
    ensure!(
        !host.is_empty()
            && !host.contains('@')
            && !url.contains(['?', '#', '\\'])
            && !url.chars().any(char::is_whitespace),
        "请输入仓库地址，访问令牌由系统 Git 凭据管理器保存"
    );
    Ok(url.into())
}
fn repository(root: &Path) -> Result<bool> {
    if !root.join(".git").exists() {
        return Ok(false);
    }
    let top = git(root, &["rev-parse".as_ref(), "--show-toplevel".as_ref()])?;
    Ok(Path::new(top.trim()).canonicalize()? == root)
}
struct Revision {
    hash: String,
    date: String,
    title: String,
}
#[derive(Default)]
struct History {
    repo: bool,
    branch: String,
    remote: bool,
    commits: Vec<Revision>,
}
fn history(root: &Path, file: &Path) -> Result<History> {
    if !repository(root)? {
        return Ok(History::default());
    }
    let branch = git(
        root,
        &[
            "rev-parse".as_ref(),
            "--abbrev-ref".as_ref(),
            "HEAD".as_ref(),
        ],
    )
    .or_else(|_| {
        git(
            root,
            &["symbolic-ref".as_ref(), "--short".as_ref(), "HEAD".as_ref()],
        )
    })?;
    let remote = !git(root, &["remote".as_ref()])?.trim().is_empty();
    let commits = if git(
        root,
        &["rev-parse".as_ref(), "--verify".as_ref(), "HEAD".as_ref()],
    )
    .is_ok()
    {
        git(
            root,
            &[
                "log".as_ref(),
                "-80".as_ref(),
                "--format=%H%x09%as%x09%s".as_ref(),
                "--".as_ref(),
                file.as_os_str(),
            ],
        )?
        .lines()
        .filter_map(|l| {
            let mut fields = l.splitn(3, '\t');
            Some(Revision {
                hash: fields.next()?.into(),
                date: fields.next()?.into(),
                title: fields.next()?.into(),
            })
        })
        .collect()
    } else {
        Vec::new()
    };
    Ok(History {
        repo: true,
        branch: branch.trim().into(),
        remote,
        commits,
    })
}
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
                let url = match remote_url(&self.url) {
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
                        git(
                            &root,
                            &[
                                "remote".as_ref(),
                                "add".as_ref(),
                                "origin".as_ref(),
                                url.as_ref(),
                            ],
                        )?;
                        Ok(Reply::Changed)
                    });
                } else if let Some(path) = target {
                    ensure!(!path.exists(), "请选择尚不存在的文件夹");
                    self.spawn(ctx, move || {
                        let parent = path.parent().context("缺少保存目录")?;
                        let staging = tempfile::tempdir_in(parent)?;
                        let dest = staging.path().join("checkout");
                        git(
                            parent,
                            &[
                                "clone".as_ref(),
                                "--".as_ref(),
                                url.as_ref(),
                                dest.as_os_str(),
                            ],
                        )?;
                        fs::rename(dest, &path)?;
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
                let spec = format!("{}:{}", hash, e.file.to_string_lossy().replace('\\', "/"));
                ensure!(
                    &e.base == before && e.current_text(&e.file)? == *before,
                    "文件已更新，请重新查看差异"
                );
                let mut old = git(&e.root, &["show".as_ref(), spec.as_ref()])?;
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
            self.spawn(&ctx, move || Ok(Reply::List(history(&r, &f)?)));
        }
        ui.heading("版本历史");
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
                    git(&r, &["init".as_ref()])?;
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
                        crate::revisions::FILE,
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
                let mut add = vec!["add".as_ref(), "--".as_ref()];
                add.extend(paths.iter().map(|p| p.as_os_str()));
                git(&r, &add)?;
                let mut commit = vec![
                    "commit".as_ref(),
                    "--only".as_ref(),
                    "-m".as_ref(),
                    msg.as_ref(),
                    "--".as_ref(),
                ];
                commit.extend(paths.iter().map(|p| p.as_os_str()));
                git(&r, &commit)?;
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
                        if git(
                            &r,
                            &[
                                "rev-parse".as_ref(),
                                "--verify".as_ref(),
                                "@{upstream}".as_ref(),
                            ],
                        )
                        .is_ok()
                        {
                            if pull {
                                git(&r, &["pull".as_ref(), "--ff-only".as_ref()])?;
                            } else {
                                git(&r, &["push".as_ref()])?;
                            }
                        } else {
                            let remotes = git(&r, &["remote".as_ref()])?;
                            let mut names = remotes.lines();
                            let remote = names.next().context("工程尚未连接到 Git 远端")?;
                            ensure!(
                                names.next().is_none(),
                                "存在多个远端，请先在 Git 中设置此分支的上游"
                            );
                            let branch = git(
                                &r,
                                &["symbolic-ref".as_ref(), "--short".as_ref(), "HEAD".as_ref()],
                            )?;
                            if pull {
                                git(
                                    &r,
                                    &[
                                        "pull".as_ref(),
                                        "--ff-only".as_ref(),
                                        "--".as_ref(),
                                        remote.as_ref(),
                                        branch.trim().as_ref(),
                                    ],
                                )?;
                            } else {
                                git(
                                    &r,
                                    &[
                                        "push".as_ref(),
                                        "-u".as_ref(),
                                        "--".as_ref(),
                                        remote.as_ref(),
                                        "HEAD".as_ref(),
                                    ],
                                )?;
                            }
                        }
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
                    let diff = git(
                        &root,
                        &[
                            "diff".as_ref(),
                            "--no-ext-diff".as_ref(),
                            "--ignore-cr-at-eol".as_ref(),
                            "--no-color".as_ref(),
                            hash.as_ref(),
                            "--".as_ref(),
                            file.as_os_str(),
                        ],
                    )?;
                    Ok(Reply::Diff(hash, diff, before))
                });
            }
        });
        Ok(())
    }
}
