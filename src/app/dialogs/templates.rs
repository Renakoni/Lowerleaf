//! Template browsing, previews and creation share one modal. Catalog requests
//! are disposable. A confirmed write finishes before the window can close.
mod catalog;
mod install;
mod preview;
mod view;

use super::{App, save_notice};
use crate::{
    app::menus::Command,
    i18n::Text,
    project::{
        self,
        templates::{self, Entry},
    },
};
use anyhow::Result;
use catalog::{Origin, Page, Row};
use eframe::egui::{Context, TextureHandle};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};

#[derive(Clone, Copy, Default, PartialEq)]
enum Source {
    #[default]
    Local,
    #[cfg(windows)]
    Overleaf,
    Universe,
}

struct Job<T> {
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<T>>,
}

impl<T: Send + 'static> Job<T> {
    fn start(
        ctx: &Context,
        task: impl FnOnce(Arc<AtomicBool>) -> Result<T> + Send + 'static,
    ) -> Self {
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        std::thread::spawn(move || {
            let _ = tx.send(task(cancel));
            ctx.request_repaint();
        });
        Self { stop, rx }
    }

    fn poll(slot: &mut Option<Self>) -> Option<Result<T>> {
        let result = match slot.as_ref()?.rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err(anyhow::anyhow!(Text::WorkerStopped.get())),
        };
        slot.take();
        Some(result)
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Shelf {
    query: String,
    category: usize,
    number: u32,
    page: Option<Page>,
    visible: Vec<usize>,
    selected: usize,
    scroll: bool,
}

impl Shelf {
    fn selected(&self) -> Option<&Row> {
        self.page
            .as_ref()?
            .rows
            .get(*self.visible.get(self.selected)?)
    }

    fn filter(&mut self, source: Source) {
        self.visible.clear();
        self.selected = 0;
        self.scroll = true;
        let Some(page) = &self.page else {
            return;
        };
        let search = self.query.trim().to_lowercase();
        for (index, row) in page.rows.iter().enumerate() {
            let matches = match source {
                Source::Local => {
                    self.category == 0 || project::is_typst(&row.entry.main) == (self.category == 2)
                }
                Source::Universe => {
                    self.category == 0
                        || row
                            .categories
                            .iter()
                            .any(|tag| tag == CATEGORIES[self.category].2)
                }
                #[cfg(windows)]
                Source::Overleaf => true,
            };
            #[cfg(windows)]
            let online = source == Source::Overleaf;
            #[cfg(not(windows))]
            let online = false;
            if matches
                && (online
                    || search
                        .split_whitespace()
                        .all(|word| row.search.contains(word)))
            {
                self.visible.push(index);
            }
        }
    }
}

const CATEGORIES: &[(Text, &str, &str)] = &[
    (Text::AllTemplates, "", ""),
    (Text::Journals, "academic-journal", "paper"),
    (Text::Theses, "thesis", "thesis"),
    (Text::Slides, "presentation", "presentation"),
    (Text::Resumes, "cv", "cv"),
    (Text::Posters, "poster", "poster"),
    (Text::Books, "book", "book"),
];

enum Form {
    Save { name: String, focus: bool },
    Remove(Entry),
}

enum Done {
    Use(install::Outcome),
    Saved(String),
    Removed,
    #[cfg(windows)]
    Login,
}

enum Cover {
    Image(TextureHandle),
    Text(String),
    Failed,
}

#[derive(Default)]
pub(in crate::app) struct Library {
    source: Source,
    shelves: [Shelf; 3],
    listing: Option<Job<Page>>,
    preview: Option<Job<preview::Preview>>,
    action: Option<Job<Done>>,
    #[cfg(windows)]
    progress: Arc<std::sync::atomic::AtomicU64>,
    label: Option<Text>,
    error: Option<String>,
    form: Option<Form>,
    direct: bool,
    key: String,
    #[cfg(windows)]
    resume: bool,
    changed: Option<Instant>,
    cover: Option<Cover>,
    zoom: bool,
    #[cfg(windows)]
    account: crate::app::overleaf::AccountDisplay,
}

impl App {
    pub(in crate::app) fn show_templates(&mut self, save: bool) {
        let mut library = Library::default();
        library.reload(None);
        if save {
            library.direct = true;
            library.save_form(self);
        }
        self.gallery = Some(Box::new(library));
    }
}

impl Library {
    fn shelf(&self) -> &Shelf {
        &self.shelves[self.source as usize]
    }
    fn shelf_mut(&mut self) -> &mut Shelf {
        &mut self.shelves[self.source as usize]
    }

    pub(in crate::app) fn writing(&self) -> bool {
        #[cfg(windows)]
        if self.label == Some(Text::SignInWindow) {
            return false;
        }
        self.action.is_some()
    }

    fn reload(&mut self, selected: Option<String>) {
        self.source = Source::Local;
        self.listing = None;
        self.error = None;
        match templates::list() {
            Ok(entries) => {
                let shelf = self.shelf_mut();
                if selected.is_some() {
                    shelf.query.clear();
                    shelf.category = 0;
                }
                shelf.page = Some(Page {
                    rows: entries
                        .into_iter()
                        .map(|e| Row::new(e, Origin::Local))
                        .collect(),
                    next: false,
                });
                shelf.filter(Source::Local);
                if let Some(key) = selected
                    && let Some(pos) = shelf
                        .visible
                        .iter()
                        .position(|&i| shelf.page.as_ref().unwrap().rows[i].entry.key == key)
                {
                    shelf.selected = pos;
                }
            }
            Err(err) => self.error = Some(err.to_string()),
        }
    }

    fn load(&mut self, ctx: &Context, refresh: bool) {
        self.error = None;
        let source = self.source;
        let shelf = self.shelf_mut();
        shelf.page = None;
        shelf.visible.clear();
        self.listing = Some(match source {
            Source::Local => return self.reload(None),
            Source::Universe => Job::start(ctx, move |stop| catalog::universe(refresh, &stop)),
            #[cfg(windows)]
            Source::Overleaf => {
                let page = shelf.number + 1;
                let tag = CATEGORIES[shelf.category].1;
                let query = shelf.query.trim().to_owned();
                Job::start(ctx, move |stop| catalog::overleaf(tag, &query, page, stop))
            }
        });
    }

    fn select_source(&mut self, ctx: &Context, source: Source) {
        self.source = source;
        self.listing = None;
        self.preview = None;
        self.error = None;
        self.key.clear();
        if source == Source::Local || self.shelf().page.is_none() {
            self.load(ctx, false);
        }
    }

    fn save_form(&mut self, app: &App) {
        let Some(e) = app.editor.as_ref() else {
            return;
        };
        let title = match &e.untitled {
            Some(draft) => draft.project_name.clone().unwrap_or_default(),
            None if e
                .main
                .file_stem()
                .is_some_and(|stem| stem.eq_ignore_ascii_case("main")) =>
            {
                e.root
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            }
            None => e
                .main
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        };
        let mut name = title.clone();
        if let Some(page) = &self.shelf().page {
            for n in 1.. {
                if !page
                    .rows
                    .iter()
                    .any(|r| r.entry.title.eq_ignore_ascii_case(&name))
                {
                    break;
                }
                name = format!("{title} ({n})");
            }
        }
        self.error = None;
        self.form = Some(Form::Save { name, focus: true });
    }

    fn save(&mut self, ctx: &Context, app: &App, name: String) {
        let Some(e) = &app.editor else {
            return;
        };
        if !app.enabled(Command::SaveTemplate) {
            return;
        }
        let entry = Entry::local(name, e.main.clone());
        let root = e.root.clone();
        let edit = e.dirty().then(|| (e.file.clone(), e.draft.clone()));
        let pdf = if !e.proof_ready() {
            None
        } else {
            e.typst
                .proof
                .as_ref()
                .map(|p| p.pdf.path().to_owned())
                .or_else(|| e.edition.as_ref().map(|p| p.pdf.clone()))
        };
        self.start(ctx, Text::TemplateBusy, move |stop| {
            let tmp = tempfile::tempdir()?;
            let cover = tmp.path().join("cover.png");
            if let Some(pdf) = pdf {
                let _ = preview::snapshot(&pdf, &cover, &stop);
            }
            entry.save(&root, Some(&cover), edit)?;
            Ok(Done::Saved(entry.key))
        });
    }

    fn start(
        &mut self,
        ctx: &Context,
        label: Text,
        task: impl FnOnce(Arc<AtomicBool>) -> Result<Done> + Send + 'static,
    ) {
        self.error = None;
        self.label = Some(label);
        self.action = Some(Job::start(ctx, task));
    }

    #[cfg(windows)]
    fn refresh_pending(&mut self) {
        self.resume = self.key.starts_with("overleaf-")
            && install::pending(&self.key).is_ok_and(|p| p.is_file());
    }

    #[cfg(windows)]
    fn login(&mut self, ctx: &Context) {
        self.start(ctx, Text::SignInWindow, |stop| {
            let mut session = crate::platform::windows::overleaf::Session::new(stop);
            session.sign_in()?;
            session.refresh_account()?;
            Ok(Done::Login)
        });
    }

    fn poll(&mut self, ctx: &Context, app: &App) -> bool {
        if let Some(result) = Job::poll(&mut self.listing) {
            match result {
                Ok(page) => {
                    let source = self.source;
                    let shelf = self.shelf_mut();
                    shelf.page = Some(page);
                    shelf.filter(source);
                }
                Err(err) => self.error = Some(err.to_string()),
            }
        }
        let cancelled = self
            .action
            .as_ref()
            .is_some_and(|j| j.stop.load(Ordering::Relaxed));
        if let Some(result) = Job::poll(&mut self.action) {
            self.label = None;
            #[cfg(windows)]
            self.progress.store(0, Ordering::Relaxed);
            match result {
                Ok(Done::Use(install::Outcome::Opened)) => return false,
                Ok(Done::Saved(key)) => {
                    self.form = None;
                    save_notice(
                        ctx,
                        Text::TemplateSaved.get().to_owned(),
                        app.prefs.notice_seconds,
                    );
                    if self.direct {
                        return false;
                    }
                    self.reload(Some(key));
                }
                Ok(Done::Removed) => {
                    self.form = None;
                    self.reload(None);
                }
                #[cfg(windows)]
                Ok(Done::Login | Done::Use(install::Outcome::SignIn)) => self.account.refresh(),
                Err(e) => {
                    #[cfg(windows)]
                    self.refresh_pending();
                    self.error = (!cancelled).then(|| e.to_string());
                }
            }
        }
        true
    }

    fn preview(&mut self, ctx: &Context) {
        let key = self.shelf().selected().map_or("", |row| &row.entry.key);
        if self.key != key {
            self.key = key.to_owned();
            #[cfg(windows)]
            self.refresh_pending();
            if !self.key.is_empty() {
                self.error = None;
            }
            self.preview = None;
            self.cover = None;
            self.zoom = false;
            self.changed = Some(Instant::now());
        }
        if self.key.is_empty() {
            return;
        }
        if let Some(start) = self.changed {
            let delay = std::time::Duration::from_millis(if self.source == Source::Local {
                0
            } else {
                220
            });
            if let Some(left) = delay.checked_sub(start.elapsed()) {
                ctx.request_repaint_after(left);
                return;
            }
            self.changed = None;
            let row = self.shelf().selected().unwrap().clone();
            self.preview = Some(Job::start(ctx, move |stop| preview::load(&row, &stop)));
        }
        if let Some(result) = Job::poll(&mut self.preview) {
            self.cover = Some(match result {
                Ok(preview::Preview::Paper(page)) => {
                    Cover::Image(ctx.load_texture("template", page, Default::default()))
                }
                Ok(preview::Preview::Source(text)) => Cover::Text(text),
                Err(_) => self.cover.take().unwrap_or(Cover::Failed),
            });
        }
    }
}
