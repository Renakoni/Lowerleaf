use crate::i18n::{self, Text};
mod commands;
#[cfg(test)]
mod compilation_tests;
mod convert;
mod dialogs;
mod editing;
mod eps;
mod export;
mod frame;
mod groups;
pub(crate) mod insert;
#[cfg(target_os = "macos")]
mod mac_menu;
mod menus;
mod navigator;
#[cfg(windows)]
mod overleaf;
mod paper;
mod preferences;
mod recent;
mod resource;
mod review;
mod scroll;
mod settings;
mod source;
mod symbols;
mod theme;
mod toolbar;
mod tools;
#[cfg(test)]
mod typst_tests;
mod versions;
mod writing;

use self::{
    editing::{View, active_widget_id, block_id, editing_id, writing_id},
    insert::Target,
    preferences::Zoom,
    settings::Settings,
};
use crate::{
    editor::Editor,
    project::draft::{self, Draft, Template},
    tex::Format,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, Key};
pub(crate) use preferences::Preferences;
use std::path::PathBuf;
pub(crate) use theme::fonts;

pub(crate) enum Next {
    New(Template),
    Open(PathBuf),
    Folder(PathBuf),
    Import(PathBuf),
    Template(String, Option<String>),
    #[cfg(windows)]
    Projects,
    #[cfg(windows)]
    Cloud(Box<Draft>),
    Close,
}

enum Info {
    Count(usize, usize),
    Properties(&'static str),
}
pub struct App {
    #[cfg(target_os = "macos")]
    mac_menu: mac_menu::Menu,
    pub(crate) editor: Option<Editor>,
    view: View,
    groups: groups::Groups,
    document_regions: [egui::Rect; 2],
    source_position: Option<(usize, usize)>,
    resources: resource::Viewer,
    focus: bool,
    format: Option<Format>,
    zoom: Zoom,
    zoom_target: PathBuf,
    target_zooms: std::collections::BTreeMap<PathBuf, Zoom>,
    presentation: Option<paper::Presentation>,
    tools: tools::Tools,
    message: Option<String>,
    nav: navigator::Navigator,
    versions: versions::Versions,
    blank_start: bool,
    menu_open: bool,
    prefs: Preferences,
    bindings: Vec<menus::Binding>,
    recent: Vec<PathBuf>,
    file_menu_open: bool,
    form: Option<insert::PaperForm>,
    paper_table: Option<insert::PaperTable>,
    symbols: symbols::Palette,
    settings: Option<Settings>,
    convert: Option<convert::Convert>,
    eps: Option<eps::Batch>,
    info: Option<Info>,
    edit_key: Option<(egui::Id, Key)>,
    proof_history: Option<(PathBuf, String)>,
    pdf_task: Option<std::sync::mpsc::Receiver<Result<String>>>,
    next: Option<Next>,
    gallery: Option<Box<dialogs::templates::Library>>,
    #[cfg(windows)]
    overleaf: Option<overleaf::Projects>,
    close_pending: bool,
    closing: bool,
    title: String,
    queued_keys: Vec<egui::Event>,
}

impl App {
    #[cfg(test)]
    pub fn start(ctx: &Gui, entry: Option<PathBuf>) -> Self {
        Self::with_preferences(entry.map(Self::open_action), Preferences::load())(ctx)
    }

    fn with_preferences(entry: Option<Next>, prefs: Preferences) -> impl FnOnce(&Gui) -> Self {
        prefs.language.activate();
        let mut app = Self {
            #[cfg(target_os = "macos")]
            mac_menu: Default::default(),
            editor: None,
            view: View::Source,
            groups: Default::default(),
            document_regions: [egui::Rect::NOTHING; 2],
            source_position: None,
            resources: Default::default(),
            focus: true,
            format: None,
            zoom: Zoom::Width,
            zoom_target: Default::default(),
            target_zooms: Default::default(),
            presentation: None,
            tools: Default::default(),
            message: None,
            nav: Default::default(),
            versions: Default::default(),
            blank_start: false,
            menu_open: false,
            bindings: menus::bindings(&prefs),
            prefs,
            recent: recent::load(),
            file_menu_open: false,
            form: None,
            paper_table: None,
            symbols: Default::default(),
            settings: None,
            convert: None,
            eps: None,
            info: None,
            edit_key: None,
            proof_history: None,
            pdf_task: None,
            next: None,
            gallery: None,
            #[cfg(windows)]
            overleaf: None,
            close_pending: false,
            closing: false,
            title: String::new(),
            queued_keys: Vec::new(),
        };
        let action = entry.unwrap_or(Next::New(Template::Blank));
        #[cfg(windows)]
        if matches!(action, Next::Projects) {
            app.overleaf = Some(overleaf::Projects::default());
        }
        let opening = Self::prepare(action);
        move |ctx| {
            if let Err(e) = opening.map(|attach| attach(&mut app, ctx)) {
                if app.editor.is_none() {
                    let _ = app.perform(Next::New(Template::Blank), ctx);
                }
                app.message = Some(format!("{e:#}"));
            }
            theme::configure(ctx);
            theme::apply(ctx, app.prefs.dark_mode);
            app
        }
    }
    pub(crate) fn open_action(path: PathBuf) -> Next {
        if path.is_dir() {
            return Next::Folder(path);
        }
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            Next::Import(path)
        } else {
            Next::Open(path)
        }
    }
    fn install(&mut self, mut e: Editor, view: View) {
        self.blank_start = view == View::Proof && e.untitled.as_ref().is_some_and(|d| d.blank);
        self.nav = Default::default();
        self.versions = Default::default();
        self.form = None;
        self.paper_table = None;
        self.settings = None;
        self.convert = None;
        self.eps = None;
        self.info = None;
        self.proof_history = None;
        self.edit_key = None;
        self.message = None;
        if !e.has_target() {
            self.prefs.sidebar = true;
        }
        if e.has_target()
            && !e.is_typst()
            && !e.reviewing
            && e.root.join(crate::project::revisions::FILE).is_file()
        {
            let result = crate::project::revisions::Revisions::load(&e.root).and_then(|set| {
                if !set.pending.is_empty() {
                    e.set_review(true)?;
                }
                Ok(())
            });
            self.record(result);
        }
        if e.reviewing {
            self.nav.review();
        }
        self.groups = Default::default();
        self.resources = Default::default();
        self.groups.preset(view, &e.file, &e.main);
        self.zoom_target = e.main.clone();
        self.target_zooms.clear();
        self.editor = Some(e);
        self.view = view;
        self.focus = true;
        self.zoom = self.prefs.zoom;
        self.tools = Default::default();
        self.format = None;
    }
    // At launch the compiler can work during window creation. Opening a
    // document in an existing window attaches it immediately.
    fn prepare(action: Next) -> Result<impl FnOnce(&mut Self, &Gui)> {
        let close = matches!(action, Next::Close);
        let init = matches!(&action, Next::Template(key, Some(arg)) if key.starts_with("typst-") && arg == "--init");
        let (draft, recent) = match action {
            Next::New(t) => (Some(Draft::new(t)?), None),
            Next::Open(path) => (None, Some(path)),
            Next::Folder(root) => (None, Some(root.canonicalize()?)),
            Next::Import(path) => (Some(Draft::from_archive(&path)?), Some(path)),
            Next::Template(key, origin) => {
                let id = origin.as_deref().filter(|_| !init);
                (Some(crate::project::templates::open(&key, id)?), None)
            }
            #[cfg(windows)]
            Next::Projects => (None, None),
            #[cfg(windows)]
            Next::Cloud(draft) => (Some(*draft), None),
            Next::Close => (None, None),
        };
        let pending = match (&draft, &recent) {
            (Some(d), _) => Some(Editor::prepare(&d.entry, Some(&d.root), init)?),
            (_, Some(path)) => Some(Editor::prepare(path, None, false)?),
            _ => None,
        };
        Ok(move |app: &mut Self, ctx: &Gui| {
            if let Some(attach) = pending {
                let mut editor = attach(ctx);
                let blank = draft.as_ref().is_some_and(|d| d.blank);
                editor.untitled = draft;
                let view = if editor.has_target() {
                    app.prefs.opening_view
                } else {
                    View::Split
                };
                if blank && view != View::Proof {
                    editor.jump = crate::tex::body(&editor.draft, false);
                }
                editor.paper_cursor = view == View::Proof && !blank;
                app.install(editor, view);
                if let Some(path) = recent {
                    app.remember(&path);
                }
            } else if close {
                app.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        })
    }
    fn perform(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        Self::prepare(action)?(self, ctx);
        Ok(())
    }
    fn remember(&mut self, path: &std::path::Path) {
        match recent::update(Some(path)) {
            Ok(entries) => self.recent = entries,
            Err(e) => self.message = Some(i18n::recent_error(e)),
        }
    }
    fn request(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        if let Some(e) = &mut self.editor {
            #[cfg(target_os = "macos")]
            if e.composing {
                crate::platform::macos::prompt_for_input();
                return Ok(());
            }
            if e.needs_name() {
                self.next = Some(action);
                return Ok(());
            }
            e.flush()?;
        }
        self.perform(action, ctx)
    }
    fn record(&mut self, result: Result<()>) {
        if let Err(err) = result {
            // The conflict bar already offers both recovery actions. A
            // second message would outlive the conflict after a reload.
            if self.editor.as_ref().is_some_and(|e| e.conflict)
                && matches!(
                    err.downcast_ref::<Text>(),
                    Some(Text::Conflict | Text::ResolveDisk)
                )
            {
                return;
            }
            self.message = Some(format!("{err:#}"));
        }
    }
    fn set_sidebar(&mut self, ctx: &Gui, open: bool) -> Result<()> {
        if open {
            self.nav.focus_panel();
        } else if let Some(e) = &self.editor
            && self.groups.resource.is_none()
            && (!Target::on_paper(e, self.view, self.blank_start)
                || self.blank_start
                || e.inline.is_some()
                || e.block.is_some())
        {
            ctx.memory_mut(|m| m.request_focus(active_widget_id(e, self.blank_start)));
        }
        if self.prefs.sidebar != open {
            self.prefs.sidebar = open;
            Preferences {
                sidebar: open,
                ..Preferences::load()
            }
            .save()?;
        }
        Ok(())
    }

    pub(crate) fn activity_bar(&mut self, ctx: &Gui) {
        if self.editor.is_none() {
            return;
        }
        let result = match self.nav.rail(
            ctx,
            self.prefs.sidebar,
            self.tools.open,
            self.gallery.is_some(),
        ) {
            Some(navigator::RailAction::Sidebar(open)) => self.set_sidebar(ctx, open),
            Some(navigator::RailAction::Templates) => self.run(menus::Command::Gallery, ctx),
            Some(navigator::RailAction::Settings) => {
                self.run(menus::Command::Settings(settings::Section::General), ctx)
            }
            Some(navigator::RailAction::Tools) => {
                self.tools.open = !self.tools.open;
                return;
            }
            None => return,
        };
        self.record(result);
    }
    fn save(&mut self, ctx: &Gui, as_new: bool) -> Result<bool> {
        let e = self.editor.as_mut().context(Text::NoDocument.get())?;
        if !as_new && e.untitled.is_none() {
            e.flush()?;
            if self.prefs.save_confirmation {
                dialogs::save_notice(ctx, Text::Saved.get().into(), self.prefs.notice_seconds);
            }
            return Ok(true);
        }
        if e.reviewing {
            e.flush()?;
        }
        let is_project = e.untitled.as_ref().and_then(|d| d.project_name.as_deref());
        let linked = is_project.is_some() && crate::project::overleaf::origin(&e.root)?.is_some();
        let picker = rfd::FileDialog::new();
        let target = if let Some(name) = is_project {
            if linked {
                picker
                    .set_title(format!("{} · {name}", Text::ChooseLocation.get()))
                    .pick_folder()
                    .map(|dir| crate::project::overleaf::available_folder(&dir, name))
                    .transpose()?
            } else {
                picker
                    .set_title(Text::SaveProjectAs.get())
                    .set_file_name(name)
                    .save_file()
            }
        } else {
            let name = e.file.file_name().unwrap_or_default().to_string_lossy();
            let picker = if e.untitled.is_none() {
                picker.set_directory(&e.root)
            } else {
                picker
            };
            picker
                .set_title(Text::SaveSource.get())
                .set_file_name(name.as_ref())
                .add_filter(
                    Text::SourceFile.get(),
                    &[e.file
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .unwrap_or("tex")],
                )
                .save_file()
        };
        let Some(mut target) = target else {
            self.focus = true;
            return Ok(false);
        };
        let renamed = linked
            && is_project
                .is_some_and(|name| target.file_name() != Some(std::ffi::OsStr::new(name)));
        let resume_blank = self.view == View::Proof
            && e.untitled.as_ref().is_some_and(|d| d.blank)
            && (self.blank_start || e.block.is_some());
        let id = if resume_blank {
            if let Some(b) = &e.block {
                block_id(e, b.range.start)
            } else {
                writing_id(e)
            }
        } else {
            editing_id(e)
        };
        let cursor = egui::TextEdit::load_state(ctx, id);
        let mut next = if let Some(d) = &e.untitled
            && d.project_name.is_some()
        {
            e.flush()?;
            let path = e.untitled.as_ref().unwrap().save_project(&target)?;
            e.save_compile_preferences(&target.canonicalize()?)?;
            let mut saved = Editor::open_in(&path, Some(&target), ctx)?;
            saved.switch(&e.file)?;
            saved
        } else {
            if target.extension().is_none() {
                target.set_extension(
                    e.file
                        .extension()
                        .unwrap_or_else(|| std::ffi::OsStr::new("tex")),
                );
            }
            if target.canonicalize().ok().as_ref() == Some(&e.root.join(&e.file)) {
                e.flush()?;
                return Ok(true);
            }
            ensure!(
                e.untitled.as_ref().is_none_or(|d| target
                    .parent()
                    .and_then(|p| p.canonicalize().ok())
                    .is_none_or(|p| !p.starts_with(&d.root))),
                Text::OutsideWorkspace.get()
            );
            let text = if e.reviewing {
                std::fs::read_to_string(e.root.join(&e.file))?
            } else {
                e.inline
                    .as_ref()
                    .map_or_else(|| e.draft.clone(), |edit| edit.draft_source())
            };
            draft::write_source(&target, &text)?;
            if e.untitled.is_none() && e.file != e.main {
                e.status = i18n::saved_as(target.display());
                if crate::project::is_tex(&target) || crate::project::is_typst(&target) {
                    self.remember(&target);
                }
                return Ok(true);
            }
            Editor::open(&target, ctx)?
        };
        if e.reviewing {
            next.set_review(true)?;
        }
        next.status = Text::Saved.get().into();
        if renamed {
            dialogs::save_notice(
                ctx,
                format!(
                    "{} {}",
                    Text::FolderRenamed.get(),
                    target.file_name().unwrap_or_default().to_string_lossy()
                ),
                self.prefs.notice_seconds,
            );
        }
        let view = self.view;
        self.install(next, view);
        self.remember(&target);
        self.blank_start = resume_blank;
        if let (Some(state), Some(e)) = (cursor, &self.editor) {
            state.store(
                ctx,
                if resume_blank {
                    writing_id(e)
                } else {
                    editing_id(e)
                },
            );
        }
        Ok(true)
    }
    pub(crate) fn import_review(&mut self, zip: &std::path::Path) -> Result<()> {
        let package = Draft::from_archive(zip)?;
        let e = self
            .editor
            .as_mut()
            .context(Text::OpenReviewProject.get())?;
        e.flush()?;
        ensure!(
            package.root.join(".lowerleaf/project-id").is_file()
                && e.root.join(".lowerleaf/project-id").is_file()
                && draft::project_id(&e.root)? == draft::project_id(&package.root)?,
            Text::WrongProject.get()
        );
        let other = crate::project::revisions::Revisions::load(&package.root)?;
        let changes = crate::project::revisions::Revisions::import(&e.root, &other)?;
        let notes = self.nav.import_notes(e, &package.root)?;
        e.set_review(true)?;
        self.nav.review();
        self.message = Some(i18n::reviews_imported(changes, notes));
        Ok(())
    }

    pub fn inserting(&self) -> bool {
        self.form.is_some() || self.menu_open
    }
}
