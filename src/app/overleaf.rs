//! The header starts an independent process. Only that empty window can
//! become an editor after a download; saving uses the current editor.
mod view;
use super::{App, Next, dialogs::dialog, theme};
use crate::{
    i18n::Text,
    platform::windows::overleaf::{self as browser, Account, Project},
    project::{
        draft::Draft,
        overleaf::{self, Upload},
    },
};
use anyhow::{Context, Result};
use eframe::egui::{self, Context as Gui};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub(super) fn open_projects() -> Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .arg("--overleaf")
        .spawn()
        .context(Text::NewWindowFailed.get())?;
    Ok(())
}

#[derive(Default)]
pub(super) struct AccountDisplay {
    pub current: Option<Account>,
    checked: Option<std::time::Instant>,
}

impl AccountDisplay {
    pub fn refresh(&mut self) {
        self.checked = Some(std::time::Instant::now());
        self.current = Account::cached();
    }

    // Only active account views watch for changes from another process. No
    // web requests are needed to share a sign-in or sign-out across windows.
    pub fn changed(&mut self, ctx: &Gui) -> bool {
        let interval = std::time::Duration::from_secs(2);
        let focused = ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)));
        if !focused
            && let Some(last) = self.checked
            && last.elapsed() < interval
        {
            ctx.request_repaint_after(interval.saturating_sub(last.elapsed()));
            return false;
        }
        ctx.request_repaint_after(interval);
        let previous = self.current.take();
        self.refresh();
        previous != self.current
    }
}

#[derive(Clone)]
struct Source {
    root: PathBuf,
    main: PathBuf,
    title: String,
}

impl Source {
    fn confirm(self, list: impl FnOnce() -> Result<Option<Vec<Project>>>) -> Result<Screen> {
        let upload = overleaf::prepare(&self.root, &self.main, self.title)?;
        let target = if let Some(id) = &upload.id {
            let Some(rows) = list()? else {
                return Ok(Screen::SignIn);
            };
            Some(
                rows.into_iter()
                    .find(|p| p.id == *id)
                    .context(Text::CloudTargetMissing.get())?,
            )
        } else {
            None
        };
        Ok(Screen::Confirm(upload, target))
    }
}

enum Activity {
    Message(Text),
    Opening {
        name: String,
        progress: Arc<Mutex<browser::OpenProgress>>,
    },
}

struct Job {
    activity: Activity,
    result: mpsc::Receiver<Result<Screen>>,
}

type Task = Box<dyn FnOnce(&mut browser::Session) + Send>;

struct Worker {
    send: mpsc::Sender<Task>,
    cancel: Arc<AtomicBool>,
}

impl Worker {
    fn new() -> Self {
        let (send, requests) = mpsc::channel::<Task>();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            while let Ok(first) = requests.recv() {
                let mut session = browser::Session::new(stop.clone());
                first(&mut session);
                // Release browser resources while a window sits idle.
                while let Ok(task) = requests.recv_timeout(std::time::Duration::from_secs(45)) {
                    task(&mut session);
                }
            }
        });
        Self { send, cancel }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
enum Screen {
    #[default]
    Start,
    Working(Job),
    List(Vec<Project>),
    Confirm(Upload, Option<Project>),
    SignIn,
    Error(String),
    Opened(Box<Draft>),
    Saved(String),
}

enum Action {
    Refresh,
    SignIn,
    SignOut,
    Open(Project),
    Save,
    Close,
}

#[derive(Default)]
pub(super) struct Projects {
    source: Option<Source>,
    account: AccountDisplay,
    screen: Screen,
    worker: Option<Worker>,
    search: String,
    selected: usize,
    composing: bool,
}

impl Projects {
    pub(super) fn uploading(&self) -> bool {
        matches!(
            &self.screen,
            Screen::Working(Job {
                activity: Activity::Message(Text::UploadingProject),
                ..
            })
        )
    }

    fn work(
        &mut self,
        ctx: &Gui,
        activity: Activity,
        task: impl FnOnce(&mut browser::Session) -> Result<Screen> + Send + 'static,
    ) {
        let (tx, result) = mpsc::channel();
        self.screen = Screen::Working(Job { activity, result });
        let ctx = ctx.clone();
        let worker = self.worker.get_or_insert_with(Worker::new);
        let _ = worker.send.send(Box::new(move |session| {
            let _ = tx.send(task(session));
            ctx.request_repaint();
        }));
    }

    fn load(&mut self, ctx: &Gui, login: bool) {
        self.selected = 0;
        self.composing = false;
        let source = self.source.clone();
        let label = if login {
            Text::SignInWindow
        } else if source.is_some() {
            Text::PreparingUpload
        } else {
            Text::LoadingProjects
        };
        self.work(ctx, Activity::Message(label), move |session| {
            if login {
                session.sign_in()?;
            }
            match source {
                Some(local) => local.confirm(|| session.list()),
                None => Ok(session.list()?.map_or(Screen::SignIn, Screen::List)),
            }
        });
    }

    fn poll(&mut self) {
        if let Screen::Working(job) = &self.screen {
            self.screen = match job.result.try_recv() {
                Ok(Ok(next)) => next,
                Ok(Err(e)) => Screen::Error(format!("{e:#}")),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => Screen::Error(Text::WorkerStopped.get().into()),
            };
            self.account.refresh();
        }
    }

    fn act(&mut self, ctx: &Gui, action: Action) {
        match action {
            Action::SignIn => self.load(ctx, true),
            Action::SignOut => self.work(ctx, Activity::Message(Text::SigningOut), |session| {
                session.sign_out()?;
                Ok(Screen::SignIn)
            }),
            Action::Refresh => self.load(ctx, false),
            Action::Open(project) => {
                let progress = Arc::new(Mutex::new(browser::OpenProgress::Waiting));
                let activity = Activity::Opening {
                    name: project.name.clone(),
                    progress: progress.clone(),
                };
                self.work(ctx, activity, move |session| {
                    let draft =
                        session.open(project, |update| *progress.lock().unwrap() = update)?;
                    Ok(draft.map_or(Screen::SignIn, Screen::Opened))
                });
            }
            Action::Save => {
                if let Screen::Confirm(upload, target) = std::mem::take(&mut self.screen) {
                    let local = self.source.as_mut().unwrap();
                    local.title = upload.title.clone();
                    let root = local.root.clone();
                    let activity = Activity::Message(Text::UploadingProject);
                    self.work(ctx, activity, move |session| {
                        let Some(id) = session.save(&upload)? else {
                            return Ok(Screen::SignIn);
                        };
                        if upload.id.is_none() {
                            overleaf::remember(&root, &id).context(Text::OriginFailed.get())?;
                        }
                        Ok(Screen::Saved(
                            target.map_or(upload.title, |project| project.name),
                        ))
                    });
                }
            }
            Action::Close => (),
        }
    }
}

impl App {
    pub(super) fn save_to_overleaf(&mut self) -> Result<()> {
        let e = self.editor.as_mut().context(Text::NoDocument.get())?;
        e.flush()?;
        let title = if let Some(draft) = &e.untitled {
            draft
                .project_name
                .clone()
                .unwrap_or_else(|| Text::Untitled.get().into())
        } else {
            let name = if e.main == std::path::Path::new("main.tex") {
                e.root.file_name()
            } else {
                e.main.file_stem()
            };
            overleaf::folder_name(&name.unwrap_or_default().to_string_lossy())
        };
        self.overleaf = Some(Projects {
            source: Some(Source {
                root: e.root.clone(),
                main: e.main.clone(),
                title,
            }),
            ..Default::default()
        });
        Ok(())
    }

    pub(super) fn overleaf_projects(&mut self, ctx: &Gui) {
        let mut window = self.overleaf.take().unwrap();
        let picker = window.source.is_none();
        if picker && self.editor.is_some() {
            self.record(open_projects());
            return;
        }
        if matches!(window.screen, Screen::Start) {
            if picker {
                ctx.send_viewport_cmd(egui::ViewportCommand::Title("Overleaf · Lowerleaf".into()));
            }
            window.load(ctx, false);
        }
        window.poll();
        if matches!(
            window.screen,
            Screen::List(_) | Screen::SignIn | Screen::Confirm(..) | Screen::Error(_)
        ) && window.account.changed(ctx)
        {
            window.search.clear();
            if window.account.current.as_ref().is_some_and(|a| a.signed_in) {
                window.load(ctx, false);
            } else {
                window.screen = Screen::SignIn;
            }
        }
        // Yield the shared login profile to another window without ever
        // cancelling an in-flight download or a confirmed save.
        if matches!(window.screen, Screen::Error(_) | Screen::SignIn)
            || (matches!(window.screen, Screen::List(_) | Screen::Confirm(..))
                && !ctx.input(|i| i.focused))
        {
            window.worker = None;
        }
        if self.close_pending && matches!(window.screen, Screen::Error(_) | Screen::SignIn) {
            self.close_pending = false;
        }
        match window.screen {
            Screen::Opened(draft) => match self.perform(Next::Cloud(draft), ctx) {
                Ok(()) => {
                    let size = egui::vec2(1400., 840.);
                    let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(size);
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
                        size.min(monitor * 0.9),
                    ));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.request_repaint();
                    return;
                }
                Err(e) => window.screen = Screen::Error(format!("{e:#}")),
            },
            Screen::Saved(name) => {
                if let Some(e) = &mut self.editor {
                    if let Some(d) = &mut e.untitled {
                        d.project_name = Some(overleaf::folder_name(&name));
                    }
                    e.status = Text::OverleafSaved.get().into();
                    super::dialogs::save_notice(
                        ctx,
                        format!("{} · {name}", Text::OverleafSaved.get()),
                        self.prefs.notice_seconds,
                    );
                }
                self.focus = true;
                return;
            }
            _ => (),
        }
        let language = self.prefs.language;
        let action = if picker {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .inner_margin(24)
                        .fill(theme::current(ctx).panel),
                )
                .show(ctx, |ui| window.show(ui, language))
                .inner
        } else {
            let modal = dialog(ctx, "overleaf-save").show(ctx, |ui| {
                ui.set_width(440.);
                window.show(ui, language)
            });
            if modal.should_close() && !window.uploading() {
                Some(Action::Close)
            } else {
                modal.inner
            }
        };
        match action {
            Some(Action::Close) => {
                if picker {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                self.focus = true;
                return;
            }
            Some(action) => {
                window.act(ctx, action);
                ctx.request_repaint();
            }
            None => (),
        }
        self.overleaf = Some(window)
    }
}
