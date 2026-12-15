mod export;
mod paper;
mod patches;
mod preview;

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

pub struct Editor {
    pub reviewing: bool,
    pub revisions: Revisions,
    pub edit_epoch: u64,
    pub selected_change: Option<String>,
    pub accepted_text: String,
    pub root: PathBuf,
    pub main: PathBuf,
    pub file: PathBuf,
    pub base: String,
    pub draft: String,
    pub conflict: bool,
    clean_revision: Option<u64>,
    pub inputs: Option<Arc<Inputs>>,
    pub edition: Option<Arc<Edition>>,
    pub page: usize,
    pub reading_page: usize,
    pub scroll_to_page: bool,
    pub texture: Option<TextureHandle>,
    pub first_page: Option<TextureHandle>,
    pub first_page_size: egui::Vec2,
    proof: Option<Arc<egui::ColorImage>>,
    pub inline: Option<Inline>,
    pub block: Option<PaperBlock>,
    pub paper_cursor: bool,
    pub jump: Option<Range<usize>>,
    pub highlight: Option<(usize, [f32; 4], Instant)>,
    next_caret: Option<NextCaret>,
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
    changed: Option<Instant>,
    pub composing: bool,
    disk_check: Instant,
    raster_gen: u64,
    renderer: PageRenderer,
    pub untitled: Option<Draft>,
}

impl Editor {
    pub fn open(path: &Path, ctx: &Gui) -> Result<Self> {
        Self::open_in(path, None, ctx)
    }
    pub fn open_in(path: &Path, project_root: Option<&Path>, ctx: &Gui) -> Result<Self> {
        let path = if path.is_dir() {
            path.join("main.tex")
        } else {
            path.into()
        };
        let path = path
            .canonicalize()
            .with_context(|| format!("找不到 {}", path.display()))?;
        let base = fs::read_to_string(&path).context("无法读取 UTF-8 的 LaTeX 源稿")?;
        let folder = path.parent().context("无工程目录")?;
        let mut entry = path.clone();
        if let Some(root) = base.lines().take(12).find_map(|l| {
            let (key, val) = l.split_once('=')?;
            key.trim()
                .replace(' ', "")
                .eq_ignore_ascii_case("%!texroot")
                .then_some(val.trim())
        }) {
            entry = folder
                .join(root)
                .canonicalize()
                .context("找不到 % !TeX root 指定的主文件")?;
        } else if !base.contains("\\documentclass")
            && let Some(parent) = folder
                .ancestors()
                .take(4)
                .map(|p| p.join("main.tex"))
                .find(|p| p.is_file())
        {
            entry = parent.canonicalize()?;
        }
        let root = project_root
            .unwrap_or(entry.parent().context("无工程目录")?)
            .canonicalize()?;
        let main = entry.strip_prefix(&root)?.to_owned();
        let file = path
            .strip_prefix(&root)
            .context("章节位于工程目录以外")?
            .to_owned();
        let worker = Worker::start(root.clone(), main.clone(), ctx.clone());
        let renderer = PageRenderer::start(ctx);
        Ok(Self {
            reviewing: false,
            revisions: Revisions::default(),
            edit_epoch: 0,
            selected_change: None,
            accepted_text: String::new(),
            root,
            main,
            file,
            base: base.clone(),
            draft: base,
            conflict: false,
            clean_revision: None,
            inputs: None,
            edition: None,
            page: 0,
            reading_page: 0,
            scroll_to_page: true,
            texture: None,
            first_page: None,
            first_page_size: egui::Vec2::ZERO,
            proof: None,
            inline: None,
            block: None,
            paper_cursor: false,
            jump: None,
            highlight: None,
            next_caret: None,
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
            changed: None,
            composing: false,
            disk_check: Instant::now(),
            raster_gen: 0,
            renderer,
            untitled: None,
        })
    }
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
        self.apply()?;
        ensure!(!self.conflict, "请先处理磁盘上的修改");
        self.save()
    }
    pub fn dirty(&self) -> bool {
        self.base != self.draft
    }
    pub fn edited(&mut self, preview_visible: bool) {
        if !self.pending {
            self.clean_revision = self.error.is_none().then(|| self.worker.revision());
        }
        self.cancel_picture();
        self.first_page = None;
        self.worker.editing();
        self.next_caret = None;
        self.changed = Some(Instant::now());
        self.pending = true;
        self.inline = None;
        if preview_visible {
            self.echo = self.project_change(&self.file, &self.draft);
            self.send_live(&self.file.clone(), &self.draft.clone());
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
            self.status = "排版已更新".into();
        }
    }

    pub fn current_text(&self, file: &Path) -> Result<String> {
        let text = fs::read_to_string(self.root.join(file))?;
        if self.reviewing {
            Ok(Revisions::load(&self.root)?.project(file, text))
        } else {
            Ok(text)
        }
    }
    fn load_file(&mut self, file: &Path) -> Result<String> {
        let raw = fs::read_to_string(self.root.join(file))?;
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
            project::save(&self.root.join(file), expected, next)
        }
    }
    pub fn set_review(&mut self, active: bool) -> Result<()> {
        self.flush()?;
        let set = if active {
            Revisions::load(&self.root)?
        } else {
            Revisions::default()
        };
        let disk = fs::read_to_string(self.root.join(&self.file))?;
        self.accepted_text = if active { disk.clone() } else { String::new() };
        let text = set.project(&self.file, disk);
        let keep_page = !self.pending
            && self.error.is_none()
            && self.raster_ready
            && self.revisions.pending.is_empty()
            && set.pending.is_empty()
            && self.base == text;
        self.reviewing = active;
        self.first_page = None;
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
        Ok(())
    }
    pub fn decide(&mut self, change: &Change, accept: bool) -> Result<()> {
        self.flush()?;
        self.revisions = Revisions::decide(&self.root, change, accept)?;
        self.edit_epoch += 1;
        self.selected_change = None;
        self.next_caret = None;
        self.jump = None;
        self.reload()?;
        self.status = if accept {
            "已接受段落修改"
        } else {
            "已拒绝段落修改"
        }
        .into();
        Ok(())
    }
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty() {
            if self.changed.take().is_some() && self.pending {
                // Undo before autosave can return exactly to disk without a file event.
                self.worker.saved();
            }
            return Ok(());
        }
        if self.base.contains("\r\n") && !self.base.replace("\r\n", "").contains('\n') {
            self.draft = self.draft.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        let result = if self.reviewing {
            self.write_text(&self.file.clone(), &self.base.clone(), &self.draft.clone())
        } else {
            project::save(&self.root.join(&self.file), &self.base, &self.draft)
        };
        if let Err(err) = result {
            self.conflict = true;
            self.changed = None;
            return Err(err);
        }
        self.base = self.draft.clone();
        self.submit_saved_preview();
        self.worker.saved();
        self.changed = None;
        self.conflict = false;
        self.pending = true;
        self.status = "已保存，正在排版".into();
        Ok(())
    }
    pub fn switch(&mut self, file: &Path) -> Result<()> {
        if self.file == file {
            return Ok(());
        }
        ensure!(self.inline.is_none(), "请先提交或取消页面文字");
        self.save()?;
        let text = self.load_file(file)?;
        self.block = None;
        self.paper_cursor = false;
        self.clear_preview();
        self.file = file.into();
        self.base = text.clone();
        self.draft = text;
        self.jump = None;
        self.conflict = false;
        self.changed = None;
        Ok(())
    }
    pub fn reload(&mut self) -> Result<()> {
        let file = if self.file != self.main && !self.root.join(&self.file).try_exists()? {
            self.main.clone()
        } else {
            self.file.clone()
        };
        let text = self.load_file(&file)?;
        self.file = file;
        self.base = text.clone();
        self.draft = text;
        self.conflict = false;
        self.inline = None;
        self.block = None;
        self.clear_preview();
        self.changed = None;
        self.error = None;
        self.status = "已载入磁盘版本".into();
        self.pending = true;
        self.worker.refresh();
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
        self.sync_disk(composing || self.composing);
        self.poll_compiler(ctx);
        self.poll_pages(ctx);
        self.poll_live(ctx);
    }

    fn sync_disk(&mut self, composing: bool) {
        if self.disk_check.elapsed() >= Duration::from_millis(350) {
            self.disk_check = Instant::now();
            if self.reviewing
                && let Ok(set) = Revisions::load(&self.root)
            {
                self.revisions = set;
            }
            if let Ok(raw) = fs::read_to_string(self.root.join(&self.file))
                && let text = {
                    if self.reviewing {
                        self.accepted_text.clone_from(&raw);
                    }
                    self.revisions.project(&self.file, raw)
                }
                && text != self.base
            {
                if composing || self.dirty() || self.inline.is_some() || self.block.is_some() {
                    self.conflict = true;
                    self.changed = None;
                } else {
                    self.echo = self.project_change(&self.file, &text);
                    self.send_live(&self.file.clone(), &text);
                    self.base = text.clone();
                    self.draft = text;
                    self.pending = true;
                }
            }
        }
        if !self.conflict
            && !self.composing
            && self
                .changed
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(320))
        {
            if let Err(e) = self.save() {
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
            self.status = "正在转换 EPS 插图".into();
            self.worker.prepare_eps(files, inputs);
        }
    }
    pub fn refresh(&mut self) -> Result<()> {
        self.apply()?;
        self.save()?;
        self.worker.refresh();
        self.pending = true;
        Ok(())
    }
}
