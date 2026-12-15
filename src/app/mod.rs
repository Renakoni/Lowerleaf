mod commands;
mod convert;
mod dialogs;
mod editing;
#[cfg(test)]
#[path = "../../research/bench/editor.rs"]
mod editor_bench;
mod eps;
mod export;
mod frame;
pub(crate) mod insert;
mod menus;
mod navigator;
mod paper;
mod preferences;
mod recent;
mod review;
mod settings;
mod source;
mod symbols;
mod theme;
mod toolbar;
mod tools;
mod versions;
mod writing;

use self::{
    editing::{View, active_widget_id, block_id, editing_id, writing_id},
    insert::Target,
    preferences::{Preferences, Zoom},
    settings::Settings,
};
use crate::{
    editor::Editor,
    project::draft::{self, Draft, Template},
    tex::Format,
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, Key};
use std::path::PathBuf;

enum Next {
    New(Template),
    Open(PathBuf),
    Folder(PathBuf),
    Import(PathBuf),
    Close,
}

enum Info {
    Shortcuts,
    Count(usize, usize, usize),
    Properties(&'static str),
}
pub struct App {
    pub(crate) editor: Option<Editor>,
    view: View,
    focus: bool,
    format: Option<Format>,
    zoom: Zoom,
    tools: tools::Tools,
    message: Option<String>,
    nav: navigator::Navigator,
    versions: versions::Versions,
    blank_start: bool,
    menu_open: bool,
    prefs: Preferences,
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
    gallery: bool,
    closing: bool,
    title: String,
    queued_keys: Vec<egui::Event>,
}

impl App {
    pub fn start(ctx: &Gui, entry: Option<PathBuf>) -> Self {
        let mut app = Self {
            editor: None,
            view: View::Source,
            focus: true,
            format: None,
            zoom: Zoom::Width,
            tools: Default::default(),
            message: None,
            nav: Default::default(),
            versions: Default::default(),
            blank_start: false,
            menu_open: false,
            prefs: Preferences::load(),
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
            gallery: false,
            closing: false,
            title: String::new(),
            queued_keys: Vec::new(),
        };
        let action = entry.map_or(Next::New(Template::Blank), Self::open_action);
        if let Err(e) = app.perform(action, ctx) {
            if app.editor.is_none() {
                let _ = app.perform(Next::New(Template::Blank), ctx);
            }
            app.message = Some(format!("{e:#}"));
        }
        app
    }
    fn open_action(path: PathBuf) -> Next {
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
        if !e.reviewing && e.root.join(crate::project::revisions::FILE).is_file() {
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
        self.editor = Some(e);
        self.view = view;
        self.focus = true;
        self.zoom = self.prefs.zoom;
        self.tools = Default::default();
        self.format = None;
    }
    fn perform(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        match action {
            Next::New(t) => self.install(
                Editor::from_draft(Draft::new(t)?, ctx)?,
                if t == Template::Blank {
                    View::Proof
                } else {
                    View::Split
                },
            ),
            Next::Open(path) => {
                self.install(Editor::open(&path, ctx)?, View::Split);
                self.remember(&path);
            }
            Next::Folder(root) => {
                let root = root.canonicalize()?;
                if let Some(p) = draft::choose_main(&root)? {
                    self.install(Editor::open_in(&p, Some(&root), ctx)?, View::Split);
                    self.remember(&root);
                }
            }
            Next::Import(path) => {
                if let Some(draft) = Draft::from_archive(&path)? {
                    self.install(Editor::from_draft(draft, ctx)?, View::Split);
                    self.remember(&path);
                }
            }
            Next::Close => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        Ok(())
    }
    fn remember(&mut self, path: &std::path::Path) {
        match recent::update(Some(path)) {
            Ok(entries) => self.recent = entries,
            Err(e) => self.message = Some(format!("无法更新最近打开记录 · {e}")),
        }
    }
    fn request(&mut self, action: Next, ctx: &Gui) -> Result<()> {
        if let Some(e) = &mut self.editor {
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
            self.message = Some(format!("{err:#}"));
        }
    }
    fn set_sidebar(&mut self, ctx: &Gui, open: bool) -> Result<()> {
        if open {
            self.nav.focus_panel();
        } else if let Some(e) = &self.editor
            && (!Target::on_paper(e, self.view, self.blank_start)
                || self.blank_start
                || e.inline.is_some()
                || e.block.is_some())
        {
            ctx.memory_mut(|m| m.request_focus(active_widget_id(e, self.blank_start)));
        }
        if self.prefs.sidebar != open {
            self.prefs.sidebar = open;
            self.prefs.save()?;
        }
        Ok(())
    }

    pub(crate) fn activity_bar(&mut self, ctx: &Gui) {
        if self.editor.is_some()
            && let Some(open) = self.nav.rail(ctx, self.prefs.sidebar, &mut self.tools)
        {
            let result = self.set_sidebar(ctx, open);
            self.record(result);
        }
    }
    fn save(&mut self, ctx: &Gui, as_new: bool) -> Result<bool> {
        let e = self.editor.as_mut().context("没有可保存的稿件")?;
        if !as_new && e.untitled.is_none() {
            e.flush()?;
            return Ok(true);
        }
        if e.reviewing {
            e.flush()?;
        }
        let is_project = e.untitled.as_ref().and_then(|d| d.project_name.as_deref());
        let picker = rfd::FileDialog::new();
        let target = if let Some(name) = is_project {
            picker
                .set_title("保存完整工程 · 输入新的文件夹名称")
                .set_file_name(name)
                .save_file()
        } else {
            let name = if e.untitled.is_some() {
                "未命名.tex".into()
            } else {
                e.file.file_name().unwrap_or_default().to_string_lossy()
            };
            let picker = if e.untitled.is_none() {
                picker.set_directory(&e.root)
            } else {
                picker
            };
            picker
                .set_title("保存源文件")
                .set_file_name(name.as_ref())
                .add_filter(
                    "源文件",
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
                "请选择工作区以外的保存位置"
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
                e.status = format!("已另存为 {}", target.display());
                if crate::project::is_tex(&target) {
                    self.remember(&target);
                }
                return Ok(true);
            }
            Editor::open(&target, ctx)?
        };
        if e.reviewing {
            next.set_review(true)?;
        }
        next.status = "已保存".into();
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
        let Some(package) = Draft::from_archive(zip)? else {
            return Ok(());
        };
        let e = self.editor.as_mut().context("请先打开接收意见的工程")?;
        e.flush()?;
        ensure!(
            package.root.join(".lowerleaf/project-id").is_file()
                && e.root.join(".lowerleaf/project-id").is_file()
                && draft::project_id(&e.root)? == draft::project_id(&package.root)?,
            "工程标识不同。请选择从当前工程导出的审阅 ZIP"
        );
        let other = crate::project::revisions::Revisions::load(&package.root)?;
        let changes = crate::project::revisions::Revisions::import(&e.root, &other)?;
        let notes = self.nav.import_notes(e, &package.root)?;
        e.set_review(true)?;
        self.nav.review();
        self.message = Some(format!("已导入 {changes} 条段落建议、{notes} 条批注"));
        Ok(())
    }

    pub fn inserting(&self) -> bool {
        self.form.is_some() || self.menu_open
    }
}
