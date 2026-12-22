//! The editable buffer belongs to the project. Each preview owns its compilation
//! and page state. Only two previews can be on screen at the same time.
use super::{Editor, Session, typst};
use crate::i18n::Text;
use crate::{
    project::{
        self, Inputs,
        compile_prefs::CompilePrefs,
        targets::{self, Catalog},
    },
    typeset::{Edition, Worker, log::CompileLog},
};
use anyhow::{Result, ensure};
use eframe::egui::Context;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

struct Cached {
    back: Vec<(usize, [f32; 2])>,
    error: Option<String>,
    page: usize,
    edition: Option<Arc<Edition>>,
    typst: typst::State,
    log: CompileLog,
}

pub struct Compilation {
    pub(super) ctx: Context,
    pub external: project::external::External,
    prefs: CompilePrefs,
    other: Option<Session>,
    pub comparing: bool,
    recorded: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    cache: BTreeMap<PathBuf, Cached>,
}

impl Compilation {
    pub(super) fn prepare(
        root: &Path,
        main: &Path,
        file: &Path,
        base: &str,
        init_typst: bool,
    ) -> impl FnOnce(&Context) -> (Self, Worker) + use<> {
        let prefs = CompilePrefs::load(root);
        let external = project::external::External::default();
        if !file.as_os_str().is_empty() {
            external.local(file, base);
        }
        let repaint = crate::typeset::Repaint::default();
        let worker = Worker::start(
            root.to_owned(),
            main.to_owned(),
            repaint.clone(),
            !init_typst && automatic(&prefs, main),
            false,
            false,
            external.clone(),
        );
        move |ctx| {
            repaint.attach(ctx.clone());
            // The first online use can resolve transitive dependencies during
            // the actual build. Reopening the local template stays offline.
            if init_typst && let Some(client) = &worker.typst {
                client.init_template();
                worker.set_automatic(true);
                worker.refresh();
            }
            (
                Self {
                    ctx: ctx.clone(),
                    external,
                    prefs,
                    other: None,
                    comparing: false,
                    recorded: Default::default(),
                    cache: Default::default(),
                },
                worker,
            )
        }
    }
    pub(super) fn automatic(&self, path: &Path) -> bool {
        automatic(&self.prefs, path)
    }
    pub(super) fn clear_cache(&mut self) {
        self.other = None;
        self.cache.clear()
    }
    pub(super) fn record(&mut self, main: &Path, files: BTreeSet<PathBuf>) {
        self.recorded.insert(main.to_owned(), files);
    }
}

fn automatic(prefs: &CompilePrefs, path: &Path) -> bool {
    targets::manuscript(path) && !prefs.manual.contains(path)
}

impl Editor {
    pub fn automatic(&self) -> bool {
        self.worker.automatic()
    }
    pub fn has_target(&self) -> bool {
        targets::manuscript(&self.main)
    }
    pub fn external_pending(&self) -> bool {
        self.compilation.external.pending()
    }

    pub fn load_external(&mut self) -> Result<()> {
        ensure!(!self.composing, Text::FinishInput.get());
        if !self.conflict {
            self.flush()?;
        }
        if self.has_target() && !self.root.join(&self.main).is_file() {
            // An external rename can remove the entry point itself. Reopen
            // the project only after the user has accepted the disk version.
            let mut next = Self::open(&self.root, &self.compilation.ctx)?;
            if self.reviewing && next.has_target() && !next.is_typst() {
                next.set_review(true)?;
            }
            if let Some(mut draft) = self.untitled.take() {
                draft.entry = next.root.join(&next.main);
                next.untitled = Some(draft);
            }
            *self = next;
            return Ok(());
        }
        // Accept all chapters at the click, not at a later compiler wake.
        let texts = Inputs::read(&self.root, &self.main)?.texts;
        let file = if texts.contains_key(&self.file) {
            &self.file
        } else {
            &self.main
        };
        let raw = texts.get(file).cloned().unwrap_or_default();
        self.reload_buffer(file.clone(), raw)?;
        // This adopts every chapter, including those in background tabs.
        self.edit_epoch = super::new_edit_epoch();
        self.next_caret = None;
        self.jump = None;
        self.paper_selection = None;
        self.selected_change = None;
        self.compilation.external.adopt(texts);
        self.worker.saved(self.reading_page);
        if let Some(other) = &mut self.compilation.other {
            other.pending = true;
            other.worker.saved(other.reading_page);
        }
        Ok(())
    }

    pub fn compiling(&self) -> bool {
        (self.requested || self.pending && self.automatic())
            && !self.conflict
            && !self.external_pending()
    }
    // All entry points share the parsed project, but ownership still follows
    // the latest compiler dependencies, even when the file snapshot is unchanged.
    fn owner(&self, file: &Path) -> Option<PathBuf> {
        let inputs = self.inputs.as_ref()?;
        let snapshot = Arc::downgrade(inputs);
        let mut cache = self.catalog.borrow_mut();
        if !cache.0.ptr_eq(&snapshot) {
            let mut catalog = Catalog::read(inputs);
            if self.has_target() {
                catalog.entries.insert(self.main.clone());
            }
            *cache = (snapshot, catalog);
        }
        cache.1.follow(file, &self.main, &self.compilation.recorded)
    }
    // Formatting a source buffer must never update a different proof's preamble.
    pub fn tex_preamble(&self) -> Result<PathBuf> {
        if self.file == self.main
            || self
                .draft
                .lines()
                .any(|s| s.trim_start().starts_with(r"\documentclass"))
        {
            return Ok(self.file.clone());
        }
        let owner = self.owner(&self.file).unwrap_or_else(|| self.main.clone());
        ensure!(project::is_tex(&owner), Text::ChooseChapterOwner.get());
        Ok(owner)
    }
    pub fn save_compile_preferences(&self, root: &Path) -> Result<()> {
        self.compilation.prefs.save(root)
    }
    pub fn source_target(&self, file: &Path) -> PathBuf {
        if file == self.main || !targets::manuscript(file) {
            return self.main.clone();
        }
        // A newly created source can precede the filesystem watcher. Never
        // send that first explicit build to a different document.
        if !self
            .inputs
            .as_ref()
            .is_some_and(|i| i.texts.contains_key(file))
        {
            return file.to_owned();
        }
        self.owner(file).unwrap_or_else(|| {
            if self.has_target() && project::is_typst(file) == self.is_typst() {
                self.main.clone()
            } else {
                file.to_owned()
            }
        })
    }
    pub fn target_automatic(&self, path: &Path) -> bool {
        self.compilation.automatic(path)
    }
    fn save_preferences(&self) -> Result<()> {
        if self.untitled.is_none() {
            self.save_compile_preferences(&self.root)?;
        }
        Ok(())
    }
    pub fn select_target(&mut self, path: &Path) -> Result<()> {
        self.change_target(path)?;
        if self.compilation.prefs.last.as_deref() == Some(path) {
            return Ok(());
        }
        self.compilation.prefs.last = Some(path.to_owned());
        self.save_preferences()
    }
    fn change_target(&mut self, path: &Path) -> Result<()> {
        if path == self.main {
            return Ok(());
        }
        ensure!(
            targets::manuscript(path)
                && (path == self.file
                    || self
                        .inputs
                        .as_ref()
                        .is_some_and(|i| i.texts.contains_key(path)))
                && self.root.join(path).canonicalize()?.starts_with(&self.root),
            Text::TargetMissing.get()
        );
        if self.reviewing && project::is_typst(path) {
            self.set_review(false)?;
        } else {
            self.flush()?;
        }
        self.block = None;
        self.next_caret = None;
        self.clear_preview();
        self.paper_selection = None;
        self.sync_source = false;
        self.ensure_other(path);
        self.swap_sessions();
        if self.reviewing {
            self.compilation.other = None;
        }
        if let Some(d) = &mut self.untitled {
            d.entry = self.root.join(path);
        }
        Ok(())
    }

    // Discard renderer threads, workers and raster caches when a preview leaves
    // the screen. The last successful layout is still readable in manual mode.
    fn park_other(&mut self) {
        if let Some(mut session) = self.compilation.other.take()
            && !self.reviewing
            && targets::manuscript(&session.main)
        {
            session.typst.park();
            #[cfg(windows)]
            if let Some(doc) = &session.edition {
                doc.park_navigation();
            }
            self.compilation.cache.insert(
                session.main,
                Cached {
                    page: session.reading_page,
                    back: session.paper_back,
                    edition: session.edition,
                    typst: session.typst,
                    log: session.compile_log,
                    error: session.error,
                },
            );
        }
    }
    fn swap_sessions(&mut self) {
        std::mem::swap(&mut self.session, self.compilation.other.as_mut().unwrap());
    }
    fn ensure_other(&mut self, path: &Path) {
        if self
            .compilation
            .other
            .as_ref()
            .is_some_and(|s| s.main == path)
        {
            return;
        }
        self.park_other();
        let mut next = Session::start(
            &self.root,
            path.to_owned(),
            &self.compilation,
            self.reviewing,
        );
        next.inputs = self.inputs.clone().filter(|i| i.texts.contains_key(path));
        if let Some(prev) = self.compilation.cache.remove(path) {
            next.edition = prev.edition;
            next.typst = prev.typst;
            next.compile_log = prev.log;
            next.paper_back = prev.back;
            next.error = prev.error;
            next.page = prev.page;
            next.reading_page = prev.page;
            next.scroll_to_page = next.edition.is_none() && next.typst.proof.is_none();
        }
        self.compilation.other = Some(next);
        if self
            .compilation
            .other
            .as_ref()
            .is_some_and(|s| s.edition.is_some())
        {
            self.swap_sessions();
            self.load_page();
            self.swap_sessions();
        }
    }
    pub fn retain_proofs(&mut self, visible: Option<&Path>, open: impl Fn(&Path) -> bool) {
        if let Some(other) = &self.compilation.other
            && Some(other.main.as_path()) != visible
        {
            // One explicit build may finish after the user returns to another tab.
            if open(&other.main) && (other.requested || other.rendering.is_some()) {
                let path = other.main.clone();
                self.comparison(&path, |_| ());
            } else {
                self.park_other();
            }
        }
        self.compilation.cache.retain(|path, _| open(path));
    }

    // Only the focused pane handles edits. The second pane still needs to
    // drain its own result channels and request pages as the reader scrolls.
    pub fn comparison<T>(&mut self, path: &Path, draw: impl FnOnce(&mut Self) -> T) -> T {
        self.ensure_other(path);
        self.swap_sessions();
        let ctx = self.compilation.ctx.clone();
        self.compilation.comparing = true;
        let caret = self.next_caret.take();
        let block = self.block.take();
        let inline = self.inline.take();
        self.poll_compiler(&ctx);
        self.poll_pages(&ctx);
        let result = draw(self);
        self.next_caret = caret;
        self.block = block;
        self.inline = inline;
        self.compilation.comparing = false;
        self.swap_sessions();
        result
    }

    fn stop_live(&mut self) {
        self.live = None;
        self.live_attempted = false;
        self.live_texts.clear();
        self.clear_preview();
        self.renderer.clear();
    }
    fn restart(&mut self, fresh: bool) {
        self.stop_live();
        self.error = None;
        self.status.clear();
        self.pending = true;
        self.requested = false;
        self.typst.detach();
        self.worker = Worker::start(
            self.root.clone(),
            self.main.clone(),
            self.compilation.ctx.clone(),
            self.compilation.automatic(&self.main),
            self.reviewing,
            fresh,
            self.compilation.external.clone(),
        );
    }

    pub fn set_automatic(&mut self, automatic: bool) -> Result<()> {
        if automatic == self.automatic() || !self.has_target() {
            return Ok(());
        }
        if automatic {
            // Refresh also commits pending text. A conflict must leave manual mode intact.
            self.refresh()?;
            self.compilation.prefs.manual.remove(&self.session.main);
            self.worker.set_automatic(true);
        } else {
            let busy = self.compiling();
            self.compilation.prefs.manual.insert(self.main.clone());
            self.worker.set_automatic(false);
            if busy {
                self.cancel_build();
            } else {
                self.stop_live();
            }
        }
        self.save_preferences()
    }
    fn cancel_build(&mut self) {
        self.clear_opening();
        self.eps_progress = None;
        self.rendering = None;
        self.deferred = None;
        self.raster_gen += 1;
        self.restart(false);
        if self.edition.is_some() && self.texture.is_none() {
            self.load_page();
        }
    }
    pub fn rebuild(&mut self) -> Result<()> {
        self.flush()?;
        self.clear_opening();
        self.deferred = None;
        self.rendering = None;
        self.raster_gen += 1;
        self.restart(true);
        if !self.automatic() {
            self.refresh()?
        }
        Ok(())
    }

    pub(super) fn observed(&mut self, inputs: Arc<Inputs>) {
        self.requested = false;
        self.typst.loading = None;
        let proof = self
            .edition
            .as_ref()
            .filter(|d| !d.provisional)
            .map(|d| &d.inputs)
            .or_else(|| self.typst.proof.as_ref().map(|p| &p.inputs));
        let identical = proof.is_some_and(|p| **p == *inputs);
        let unchanged = identical
            || self
                .typst
                .proof
                .as_ref()
                .is_some_and(|p| p.matches(&inputs));
        self.inputs = Some(if identical {
            proof.unwrap().clone()
        } else {
            inputs
        });
        self.pending = !unchanged || self.dirty();
        if !self.pending {
            self.error = None;
        }
        self.status = if self.pending {
            Text::SavedManual.get()
        } else {
            Text::Updated.get()
        }
        .into();
    }
}
