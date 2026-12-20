mod compilation;
mod export;
mod paper;
mod patches;
mod preview;
mod typst;

use crate::i18n::{self, Text};
use crate::{
    project::{
        self, Inputs,
        draft::{Draft, Template},
        revisions::{Change, Revisions},
    },
    typeset::{Edition, Worker, live},
};
use anyhow::{Context, Result, ensure};
use eframe::egui::{self, Context as Gui, TextureHandle};
use paper::NextCaret;
pub use paper::{Inline, PaperBlock};
use preview::PageRenderer;
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

type ParagraphImage = ([f32; 4], [f32; 4], preview::Patch);
const SAVE_DELAY: Duration = Duration::from_millis(320);

fn wake_after(ctx: &Gui, delay: Duration) {
    // egui subtracts one frame from a delayed repaint.
    let frame = Duration::from_secs_f32(ctx.input(|i| i.predicted_dt));
    ctx.request_repaint_after(delay + frame);
}

pub struct Editor {
    pub reviewing: bool,
    pub revisions: Revisions,
    pub edit_epoch: u64,
    pub selected_change: Option<String>,
    pub accepted_text: String,
    pub root: PathBuf,
    pub file: PathBuf,
    pub base: String,
    pub draft: String,
    pub conflict: bool,
    pub inline: Option<Inline>,
    pub block: Option<PaperBlock>,
    pub paper_cursor: bool,
    pub paper_splice: bool,
    pub jump: Option<Range<usize>>,
    next_caret: Option<NextCaret>,
    pub compilation: compilation::Compilation,
    changed: Option<Instant>,
    pub composing: bool,
    disk_check: Instant,
    pub untitled: Option<Draft>,
    session: Session,
}

// A proof owns the complete result pipeline, including in-flight requests.
// The writable buffer and project (including an unsaved draft) stay in Editor.
pub struct Session {
    pub main: PathBuf,
    clean_revision: Option<u64>,
    pub inputs: Option<Arc<Inputs>>,
    catalog: std::cell::RefCell<(std::sync::Weak<Inputs>, project::targets::Catalog)>,
    pub typst: typst::State,
    pub edition: Option<Arc<Edition>>,
    pub page: usize,
    pub reading_page: usize,
    pub paper_back: Vec<(usize, [f32; 2])>,
    pub sync_source: bool,
    pub scroll_to_page: bool,
    pub texture: Option<TextureHandle>,
    pub first_page: Option<TextureHandle>,
    pub first_page_size: egui::Vec2,
    proof: Option<Arc<egui::ColorImage>>,
    pub paper_selection: Option<String>,
    pub highlight: Option<(usize, [f32; 4], Instant)>,
    pub pending: bool,
    pub eps_progress: Option<(usize, usize)>,
    pub error: Option<String>,
    pub compile_log: crate::typeset::log::CompileLog,
    pub status: String,
    pub echo: Option<(Range<usize>, String)>,
    pub live_image: Option<ParagraphImage>,
    prior_image: Option<ParagraphImage>,
    live: Option<live::Live>,
    live_attempted: bool,
    live_texts: std::collections::BTreeMap<PathBuf, String>,
    deferred: Option<Arc<Edition>>,
    rendering: Option<Arc<Edition>>,
    pub raster_ready: bool,
    worker: Worker,
    raster_gen: u64,
    renderer: PageRenderer,
    requested: bool,
}

impl std::ops::Deref for Editor {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.session
    }
}
impl std::ops::DerefMut for Editor {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.session
    }
}

impl Session {
    fn start(
        root: &Path,
        main: PathBuf,
        compilation: &compilation::Compilation,
        reviewing: bool,
    ) -> Self {
        let ctx = &compilation.ctx;
        let worker = Worker::start(
            root.to_owned(),
            main.clone(),
            ctx.clone(),
            compilation.automatic(&main),
            reviewing,
            false,
            compilation.external.clone(),
        );
        Self::with_worker(main, worker, ctx)
    }
    fn with_worker(main: PathBuf, worker: Worker, ctx: &Gui) -> Self {
        let renderer = PageRenderer::start(ctx);
        Self {
            main,
            clean_revision: None,
            inputs: None,
            catalog: Default::default(),
            edition: None,
            typst: Default::default(),
            page: 0,
            reading_page: 0,
            paper_back: Vec::new(),
            sync_source: false,
            scroll_to_page: true,
            texture: None,
            first_page: None,
            first_page_size: egui::Vec2::ZERO,
            proof: None,
            paper_selection: None,
            highlight: None,
            pending: true,
            eps_progress: None,
            error: None,
            compile_log: Default::default(),
            status: String::new(),
            echo: None,
            live_image: None,
            prior_image: None,
            live: None,
            live_attempted: false,
            live_texts: Default::default(),
            deferred: None,
            rendering: None,
            raster_ready: false,
            worker,
            raster_gen: 0,
            renderer,
            requested: false,
        }
    }
}

impl Editor {
    pub fn open(path: &Path, ctx: &Gui) -> Result<Self> {
        Self::open_in(path, None, ctx)
    }
    pub fn open_in(path: &Path, project_root: Option<&Path>, ctx: &Gui) -> Result<Self> {
        Ok(Self::prepare(path, project_root)?(ctx))
    }
    pub fn prepare(
        path: &Path,
        project_root: Option<&Path>,
    ) -> Result<impl FnOnce(&Gui) -> Self + use<>> {
        let path = path
            .canonicalize()
            .with_context(|| i18n::not_found(path.display()))?;
        let (root, main, file, base) = if path.is_dir() {
            if project_root.is_none() {
                let entry = project::draft::choose_main(&path)?;
                if entry != path {
                    return Self::prepare(&entry, Some(&path));
                }
            }
            let inputs = Inputs::read(&path, Path::new(""))?;
            let (file, base) = inputs.texts.into_iter().next().unwrap_or_default();
            (path, PathBuf::new(), file, base)
        } else {
            let base = fs::read_to_string(&path).context(Text::ReadSourceFailed.get())?;
            let folder = path.parent().context(Text::NoProjectFolder.get())?;
            let mut entry = path.clone();
            if project_root.is_none() && project::is_tex(&path) {
                if let Some(root) = project::targets::tex_root(&base) {
                    entry = folder
                        .join(root)
                        .canonicalize()
                        .context(Text::NoRoot.get())?;
                } else if !base.contains("\\documentclass")
                    && let Some(parent) = folder
                        .ancestors()
                        .take(4)
                        .map(|p| p.join("main.tex"))
                        .find(|p| p.is_file())
                {
                    entry = parent.canonicalize()?;
                }
            }
            let root = project_root
                .unwrap_or(entry.parent().context(Text::NoProjectFolder.get())?)
                .canonicalize()?;
            let main = entry.strip_prefix(&root)?.to_owned();
            let file = path
                .strip_prefix(&root)
                .context(Text::ChapterOutside.get())?
                .to_owned();
            (root, main, file, base)
        };
        let attach = compilation::Compilation::prepare(&root, &main, &file, &base);
        Ok(move |ctx| {
            let (compilation, worker) = attach(ctx);
            let session = Session::with_worker(main, worker, ctx);
            Self {
                session,
                reviewing: false,
                revisions: Revisions::default(),
                edit_epoch: 0,
                selected_change: None,
                accepted_text: String::new(),
                root,
                file,
                base: base.clone(),
                draft: base,
                conflict: false,
                inline: None,
                block: None,
                paper_cursor: false,
                paper_splice: false,
                jump: None,
                next_caret: None,
                compilation,
                changed: None,
                composing: false,
                disk_check: Instant::now(),
                untitled: None,
            }
        })
    }
    #[cfg(test)]
    pub fn from_draft(draft: Draft, ctx: &Gui) -> Result<Self> {
        let mut e = Self::open_in(&draft.entry, Some(&draft.root), ctx)?;
        e.untitled = Some(draft);
        Ok(e)
    }
    pub fn needs_name(&self) -> bool {
        self.untitled
            .as_ref()
            .is_some_and(|d| !d.blank || self.draft != Template::Blank.source())
    }
    pub fn flush(&mut self) -> Result<()> {
        ensure!(!self.conflict, Text::ResolveDisk.get());
        if self.inline.is_some() {
            self.apply()
        } else {
            self.save()
        }
    }
    pub fn manuscript_source(&self) -> bool {
        project::targets::manuscript(&self.file)
    }
    pub fn typst_source(&self) -> bool {
        project::is_typst(&self.file)
    }
    pub fn dirty(&self) -> bool {
        self.base != self.draft
    }
    fn start_save_timer(&self) -> Instant {
        wake_after(&self.renderer.repaint, SAVE_DELAY);
        Instant::now()
    }
    pub fn edited(&mut self, preview_visible: bool) {
        #[cfg(windows)]
        if self.changed.is_none()
            && self.dirty()
            && let Some(doc) = &self.edition
        {
            doc.park_navigation();
        }
        if !self.pending {
            self.clean_revision = self.error.is_none().then(|| self.worker.revision());
        }
        self.cancel_picture();
        if preview_visible {
            self.hold_opening();
        } else {
            self.clear_opening();
        }
        self.worker.editing();
        self.next_caret = None;
        let typing = self.changed.is_some();
        self.changed = Some(self.start_save_timer());
        self.pending = true;
        self.inline = None;
        if !self.automatic() || self.external_pending() {
            return;
        }
        if self.is_typst() {
            self.preview_typst();
            return;
        }
        if preview_visible {
            self.echo = self.project_change(&self.file, &self.draft);
            self.send_live(&self.file.clone(), &self.draft.clone());
            if typing {
                wake_after(&self.renderer.repaint, SAVE_DELAY / 2);
            } else if !self.composing {
                self.try_preview();
            }
        } else {
            self.clear_preview();
        }
        // Returning to the last disk text before autosave needs no new
        // request. A save, refresh or observed file change cancels this.
        if !self.dirty()
            && self.clean_revision == Some(self.worker.revision())
            && !self.reviewing
            && !self.conflict
            && self.error.is_none()
            && self.block.is_none()
            && self.deferred.is_none()
            && self.rendering.is_none()
            && let (Some(inputs), Some(doc)) = (&self.inputs, &self.edition)
            && Arc::ptr_eq(inputs, &doc.inputs)
            && inputs.texts.get(&self.file) == Some(&self.draft)
        {
            self.changed = None;
            self.pending = false;
            self.clear_preview();
            self.status = Text::Typeset.get().into();
        }
    }

    pub fn current_text(&self, file: &Path) -> Result<String> {
        if file.as_os_str().is_empty() {
            return Ok(String::new());
        }
        let text = fs::read_to_string(self.root.join(file))?;
        if self.reviewing {
            Ok(Revisions::load(&self.root)?.project(file, text))
        } else {
            Ok(text)
        }
    }
    fn project_text(&mut self, file: &Path, raw: String) -> Result<String> {
        if self.reviewing {
            self.revisions = Revisions::load(&self.root)?;
            self.accepted_text.clone_from(&raw);
            Ok(self.revisions.project(file, raw))
        } else {
            Ok(raw)
        }
    }
    pub fn current_inputs(&self) -> Result<Inputs> {
        Revisions::inputs(&self.root, &self.main, self.reviewing)
    }
    pub fn write_text(&mut self, file: &Path, expected: &str, next: &str) -> Result<()> {
        if self.reviewing {
            self.revisions = Revisions::edit(&self.root, file, expected, next)?;
            if let Some(d) = &mut self.untitled {
                d.project_name.get_or_insert_with(|| "manuscript".into());
                d.blank = false;
            }
            Ok(())
        } else {
            self.compilation
                .external
                .save(&self.root, file, expected, next)
        }
    }
    pub fn set_review(&mut self, active: bool) -> Result<()> {
        ensure!(!active || !self.is_typst(), Text::TypstNoReview.get());
        self.flush()?;
        let set = if active {
            Revisions::load(&self.root)?
        } else {
            Revisions::default()
        };
        let disk = self.compilation.external.accepted(&self.root, &self.file)?;
        self.accepted_text = if active { disk.clone() } else { String::new() };
        let text = set.project(&self.file, disk);
        let keep_page = !self.pending
            && self.error.is_none()
            && self.raster_ready
            && self.revisions.pending.is_empty()
            && set.pending.is_empty()
            && self.base == text;
        self.compilation.clear_cache();
        self.reviewing = active;
        self.clear_opening();
        self.revisions = set;
        self.edit_epoch += 1;
        self.selected_change = None;
        self.jump = None;
        self.next_caret = None;
        self.deferred = None;
        if !keep_page {
            self.rendering = None;
            self.inputs = None;
            self.edition = None;
            self.renderer.clear();
            self.texture = None;
            self.proof = None;
            self.raster_gen += 1;
            self.raster_ready = false;
        }
        self.block = None;
        self.live = None;
        self.live_attempted = false;
        self.clear_preview();
        self.base = text.clone();
        self.draft = text;
        self.error = None;
        self.pending = !keep_page;
        self.worker.set_review(active, !keep_page);
        if keep_page {
            self.resume_preview();
        }
        Ok(())
    }
    pub fn decide(&mut self, change: &Change, accept: bool) -> Result<()> {
        self.flush()?;
        self.revisions = Revisions::decide(&self.root, change, accept)?;
        if accept {
            self.compilation.external.local(
                &change.file,
                &fs::read_to_string(self.root.join(&change.file))?,
            );
        }
        self.edit_epoch += 1;
        self.selected_change = None;
        self.next_caret = None;
        self.jump = None;
        self.reload()?;
        self.status = if accept {
            Text::ChangeAccepted.get()
        } else {
            Text::ChangeRejected.get()
        }
        .into();
        Ok(())
    }
    // The native preview can start before save. Feed both the same bytes
    // without changing editor offsets while the user is composing.
    fn saved_newlines(&self, text: &str) -> Option<String> {
        let bare_lf = |s: &str| {
            s.match_indices('\n')
                .any(|(at, _)| !s[..at].ends_with('\r'))
        };
        (self.base.contains("\r\n") && bare_lf(text) && !bare_lf(&self.base))
            .then(|| text.replace("\r\n", "\n").replace('\n', "\r\n"))
    }

    pub fn save(&mut self) -> Result<()> {
        self.save_draft(false)
    }
    fn save_draft(&mut self, automatic: bool) -> Result<()> {
        ensure!(!self.composing, Text::FinishCurrentInput.get());
        if !self.dirty() {
            if self.changed.take().is_some() && self.pending {
                // Undo before autosave can return exactly to disk without a file event.
                self.submit_saved_preview();
                self.worker.saved(self.page);
            }
            return Ok(());
        }
        if let Some(text) = self.saved_newlines(&self.draft) {
            self.draft = text;
        }
        let result = if self.reviewing {
            self.write_text(&self.file.clone(), &self.base.clone(), &self.draft.clone())
        } else {
            self.compilation
                .external
                .save(&self.root, &self.file, &self.base, &self.draft)
        };
        if let Err(err) = result {
            self.clear_preview();
            self.conflict = true;
            self.changed = None;
            return Err(err);
        }
        self.base = self.draft.clone();
        if self
            .worker
            .typst
            .as_ref()
            .is_some_and(|client| client.committed(&self.file, &self.draft, automatic))
        {
            self.changed = None;
            self.conflict = false;
            return Ok(());
        }
        self.submit_saved_preview();
        self.worker.saved(self.page);
        self.changed = None;
        self.conflict = false;
        self.pending = true;
        self.status = if self.automatic() {
            Text::SavedCompiling.get()
        } else {
            Text::SavedWaiting.get()
        }
        .into();
        Ok(())
    }
    pub fn switch(&mut self, file: &Path) -> Result<()> {
        if self.file == file {
            return Ok(());
        }
        ensure!(self.inline.is_none(), Text::FinishPage.get());
        self.save()?;
        let raw = self.compilation.external.accepted(&self.root, file)?;
        let text = self.project_text(file, raw)?;
        self.block = None;
        self.paper_cursor = false;
        self.clear_preview();
        self.file = file.into();
        self.base = text.clone();
        self.draft = text;
        self.jump = None;
        self.conflict = false;
        self.changed = None;
        self.warm_focus();
        Ok(())
    }
    pub fn reload(&mut self) -> Result<()> {
        let raw = self.compilation.external.accepted(&self.root, &self.file)?;
        self.reload_buffer(self.file.clone(), raw)?;
        self.worker.saved(self.reading_page);
        Ok(())
    }
    fn reload_buffer(&mut self, file: PathBuf, raw: String) -> Result<()> {
        let text = self.project_text(&file, raw)?;
        self.file = file;
        self.base = text.clone();
        self.draft = text;
        self.conflict = false;
        self.inline = None;
        self.block = None;
        self.clear_preview();
        self.changed = None;
        self.error = None;
        self.status = Text::LoadedDisk.get().into();
        self.pending = true;
        Ok(())
    }

    pub fn tick(&mut self, ctx: &Gui) {
        let composing = self.composing;
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    egui::Event::Ime(egui::ImeEvent::Preedit(text)) => {
                        self.composing = !text.is_empty()
                    }
                    egui::Event::Ime(egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled)
                    | egui::Event::WindowFocused(false) => self.composing = false,
                    _ => {}
                }
            }
        });
        if let Some(edit) = &mut self.inline {
            edit.composing = self.composing;
        }
        self.sync_disk(ctx, composing || self.composing);
        self.poll_compiler(ctx);
        if self.is_typst() && self.automatic() && !self.external_pending() {
            self.preview_typst();
        }
        self.poll_pages(ctx);
        self.poll_live(ctx);
    }

    fn sync_disk(&mut self, ctx: &Gui, composing: bool) {
        if self.conflict {
            return;
        }
        // The project scanner handles ordinary sources. Review proposals
        // live outside its input set and can change independently.
        if self.reviewing && !self.external_pending() {
            let interval = Duration::from_millis(350);
            if self.disk_check.elapsed() >= interval {
                self.disk_check = Instant::now();
                if let Ok(set) = Revisions::load(&self.root) {
                    self.revisions = set;
                    if self
                        .revisions
                        .project(&self.file, self.accepted_text.clone())
                        != self.base
                    {
                        self.compilation.external.notice(&self.file);
                    }
                }
            }
            wake_after(ctx, interval.saturating_sub(self.disk_check.elapsed()));
        }
        if (composing || self.dirty() || self.inline.is_some() || self.block.is_some())
            && self.compilation.external.file().as_ref() == Some(&self.file)
        {
            self.clear_preview();
            self.conflict = true;
            self.changed = None;
            return;
        }
        if !self.composing
            && let Some(t) = self.changed
        {
            // TextEdit consumes the commit after tick. Save the new draft on
            // its own timer, or resume the expired timer next frame on cancel.
            if composing {
                ctx.request_repaint();
                return;
            }
            let left = SAVE_DELAY.saturating_sub(t.elapsed());
            if !left.is_zero() {
                // While typing, coalesce requests during the first half
                // of autosave. A parked engine can use the remainder.
                if left <= SAVE_DELAY / 2 {
                    self.try_preview();
                }
                wake_after(ctx, left);
                return;
            }
            if let Err(e) = self.save_draft(true) {
                self.error = Some(format!("{e:#}"));
            }
            self.changed = None;
        }
    }

    pub fn prepare_eps(&mut self, file: PathBuf) {
        self.prepare_figures(vec![file]);
    }
    pub fn prepare_figures(&mut self, files: Vec<PathBuf>) {
        if let Some(inputs) = self.inputs.clone() {
            self.pending = true;
            self.error = None;
            self.status = Text::ConvertingEps.get().into();
            self.requested = true;
            self.worker.prepare_eps(files, inputs);
        }
    }
    pub fn project_changed(&mut self) {
        self.worker.saved(self.reading_page);
        self.pending = true;
    }
    pub fn refresh(&mut self) -> Result<()> {
        ensure!(!self.external_pending(), Text::LoadExternalFirst.get());
        if !self.has_target() {
            if project::targets::manuscript(&self.file) {
                self.select_target(&self.file.clone())?;
                if self.automatic() {
                    return Ok(());
                }
            } else {
                anyhow::bail!(Text::ChooseDocument.get())
            }
        }
        self.flush()?;
        self.requested = true;
        self.worker.refresh();
        self.pending = true;
        Ok(())
    }
}

#[test]
fn flushing_during_ime_preedit_never_saves_composition_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.typ");
    fs::write(&path, "Original")?;
    let mut e = Editor::open(&path, &Gui::default())?;
    e.draft.push_str(" han");
    e.composing = true;
    e.edited(false);
    assert!(e.flush().is_err());
    assert_eq!(fs::read_to_string(&path)?, "Original");
    e.composing = false;
    e.draft = "Original 汉".into();
    e.flush()?;
    assert_eq!(fs::read_to_string(&path)?, "Original 汉");
    Ok(())
}

#[test]
fn expired_autosave_waits_for_the_ime_widget() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.typ");
    fs::write(&path, "Original")?;
    let ctx = Gui::default();
    let mut e = Editor::open(&path, &ctx)?;
    e.draft.push_str(" 正文");
    e.edited(false);
    e.changed = Some(Instant::now() - SAVE_DELAY);
    // Composition ended this frame. The widget has not applied the commit yet.
    e.sync_disk(&ctx, true);
    assert_eq!(fs::read_to_string(&path)?, "Original");
    // Even a cancellation with no further edits must still save the draft.
    e.sync_disk(&ctx, false);
    assert_eq!(fs::read_to_string(&path)?, "Original 正文");
    Ok(())
}

#[test]
fn external_edits_wait_for_confirmation_and_preserve_an_unsaved_draft() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.tex");
    fs::write(&path, "Original")?;
    let ctx = Gui::default();
    let mut e = Editor::open(&path, &ctx)?;
    for text in ["One", "Two", "Newest"] {
        fs::write(&path, text)?;
        e.compilation
            .external
            .read(&e.root, &e.main, || ctx.request_repaint())?;
        e.sync_disk(&ctx, false);
        assert_eq!(e.draft, "Original");
        assert!(e.external_pending() && !e.compiling());
        assert!(e.refresh().is_err());
    }
    e.load_external()?;
    assert_eq!(e.draft, "Newest");
    assert!(!e.external_pending());

    e.draft.push_str(" local");
    e.edited(false);
    fs::write(&path, "Agent")?;
    e.compilation
        .external
        .read(&e.root, &e.main, || ctx.request_repaint())?;
    e.sync_disk(&ctx, false);
    assert!(e.conflict && e.flush().is_err());
    assert_eq!(e.draft, "Newest local");
    assert_eq!(fs::read_to_string(&path)?, "Agent");
    e.load_external()?;
    assert_eq!(e.draft, "Agent");
    assert!(!e.conflict && !e.external_pending());
    Ok(())
}

#[test]
fn switching_tabs_before_the_directory_scan_uses_the_accepted_chapter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let chapter = Path::new("chapter.tex");
    let main = dir.path().join("main.tex");
    fs::write(&main, r"\documentclass{article}\input{chapter}")?;
    fs::write(dir.path().join(chapter), "Outside")?;
    let mut e = Editor::open(&main, &Gui::default())?;
    // Keep the accepted snapshot independent of the directory watcher's timing.
    e.compilation.external = Default::default();
    e.compilation.external.local(chapter, "Before");
    e.switch(chapter)?;
    assert_eq!(e.draft, "Before");
    assert_eq!(fs::read_to_string(dir.path().join(chapter))?, "Outside");
    Ok(())
}

#[test]
fn autosave_commits_the_same_typst_draft_after_a_windows_newline() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("main.typ");
    fs::write(&path, "One\r\nTwo")?;
    let ctx = Gui::default();
    let mut e = Editor::open(&path, &ctx)?;
    e.draft.push_str("\nThree");
    e.edited(true);
    e.changed = Some(Instant::now() - Duration::from_millis(100));
    e.preview_typst();
    let draft = e.worker.revision();
    assert!(draft > 0);
    e.save()?;
    assert_eq!(fs::read_to_string(path)?, "One\r\nTwo\r\nThree");
    assert_eq!(e.worker.revision(), draft, "redundant build after autosave");
    Ok(())
}

#[test]
fn confirming_changes_does_not_accept_a_later_chapter_save() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = dir.path().join("main.tex");
    let chapter = Path::new("part.tex");
    fs::write(&main, r"\documentclass{article}\input{part}")?;
    fs::write(dir.path().join(chapter), "Before")?;
    let mut e = Editor::open(&main, &Gui::default())?;
    // Simulate a busy worker: its scan runs after the second external save.
    e.compilation.external = Default::default();
    let external = e.compilation.external.clone();
    external.read(&e.root, &e.main, || {})?;
    fs::write(dir.path().join(chapter), "First")?;
    external.notice(chapter);
    e.load_external()?;
    fs::write(dir.path().join(chapter), "Second")?;
    external.read(&e.root, &e.main, || {})?;
    e.switch(chapter)?;
    assert_eq!(e.draft, "First");
    assert!(e.external_pending());
    e.load_external()?;
    assert_eq!(e.draft, "Second");
    fs::remove_file(dir.path().join(chapter))?;
    external.notice(chapter);
    e.load_external()?;
    assert_eq!(e.file, e.main);
    assert!(!e.external_pending());
    Ok(())
}
