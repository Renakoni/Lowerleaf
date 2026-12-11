use crate::{
    draft::{Draft, Template},
    live, mapping, project,
    project::Inputs,
    revisions::{Change, Revisions},
    typeset::{Edition, Event, Hit, Worker},
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{self, Context as Gui, TextureHandle};
use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};

pub struct Inline {
    pub docked: bool,
    pub words: Range<usize>,
    pub text: String,
    pub caret: Option<(usize, usize, f32)>,
    pub composing: bool,
    pub range: Range<usize>,
    expected: String,
    pub printed: String,
    pub proof_text: String,
}
impl Inline {
    fn updated_words(
        &self,
        doc: &Edition,
        page: usize,
        file: &Path,
        draft: &str,
    ) -> Option<Range<usize>> {
        let source = doc.inputs.texts.get(file)?;
        if self.composing || source != draft || self.text.is_empty() {
            return None;
        }
        let page_data = doc.pages.get(page)?;
        let line = self.expected[..self.range.start]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let bytes = self.range.start
            ..(source
                .len()
                .checked_sub(self.expected.len() - self.range.end)?);
        let (i, first) = page_data.words.iter().enumerate().find_map(|(i, w)| {
            if !self.text.starts_with(&mapping::printed(&w.text)) {
                return None;
            }
            let r = mapping::locate(source, line, page_data, i)?;
            (r.start == bytes.start).then_some((i, r))
        })?;
        let hit = doc.hit(page, i).ok()?;
        if hit.file != file || hit.range.as_ref() != Some(&first) {
            return None;
        }
        let (words, span, _) = mapping::editable_run(source, line, page_data, i, first);
        let rendered = if words.len() == 1 {
            mapping::printed(&page_data.words[i].text)
        } else {
            source[span.clone()].to_owned()
        };
        (bytes == span && self.text == rendered).then_some(words)
    }
    pub fn draft_source(&self) -> String {
        let mut text = self.expected.clone();
        if self.text != self.printed {
            text.replace_range(self.range.clone(), &mapping::escape_text(&self.text));
        }
        text
    }
}

pub struct PaperBlock {
    pub range: Range<usize>,
    pub anchor: [f32; 3],
    pub font_size: f32,
    pub caret: Option<usize>,
    pub original: String,
}

impl PaperBlock {
    // PDF extractors often put the generated section number in its own block.
    // Include that adjacent box in the area replaced by the editable title.
    pub fn line_band(
        page: &mapping::Page,
        source: &str,
        n: usize,
        index: usize,
    ) -> Option<[f32; 3]> {
        let word = &page.words[index];
        let mut band = [word.bounds[0], word.bounds[1], word.bounds[3]];
        let mut owned = vec![false; page.words.len()];
        for (i, w) in page
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.block == word.block)
        {
            if mapping::locate(source, n, page, i).is_some() {
                owned[i] = true;
                band[0] = band[0].min(w.bounds[0]);
                band[1] = band[1].min(w.bounds[1]);
                band[2] = band[2].max(w.bounds[3]);
            }
        }
        if mapping::line_range(source, n)
            .is_some_and(|r| crate::blocks::title(&source[r]).is_some())
        {
            let height = word.bounds[3] - word.bounds[1];
            if let Some((i, w)) = page
                .words
                .iter()
                .enumerate()
                .filter(|(_, w)| {
                    w.bounds[2] <= band[0] + 0.5
                        && band[0] - w.bounds[2] < 4. * height
                        && (w.bounds[1] - band[1]).abs() < height * 0.45
                        && w.text.chars().all(|c| c.is_ascii_digit() || c == '.')
                })
                .max_by(|(_, a), (_, b)| a.bounds[2].total_cmp(&b.bounds[2]))
            {
                owned[i] = true;
                band[0] = w.bounds[0];
                band[1] = band[1].min(w.bounds[1]);
                band[2] = band[2].max(w.bounds[3]);
            }
        }
        let separate = page.words.iter().zip(owned).all(|(w, ours)| {
            let center = (w.bounds[1] + w.bounds[3]) * 0.5;
            ours || center < band[1] || center > band[2]
        });
        separate.then_some(band)
    }
    fn anchor_in(&self, doc: &Edition, page: usize, file: &Path, draft: &str) -> Option<[f32; 3]> {
        let source = doc.inputs.texts.get(file)?;
        if source != draft {
            return None;
        }
        let active = source.get(self.range.clone())?.trim_end();
        let n = source[..self.range.start]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        let end = n + active.bytes().filter(|b| *b == b'\n').count();
        let data = doc.pages.get(page)?;
        let band = |line| {
            let (i, _) = data
                .words
                .iter()
                .enumerate()
                .find(|(i, _)| mapping::locate(source, line, data, *i).is_some())?;
            let hit = doc.hit(page, i).ok()?;
            if hit.file != file || hit.line != line || hit.range.is_none() {
                return None;
            }
            Self::line_band(data, source, line, i)
        };
        let mut first = band(n)?;
        if end != n {
            first[2] = band(end)?[2];
        }
        Some(first)
    }
}

struct PageRequest {
    revision: u64,
    generation: u64,
    page: usize,
    doc: Arc<Edition>,
    editing_on_page: bool,
}

struct Raster {
    revision: u64,
    generation: u64,
    doc: Arc<Edition>,
    result: Result<egui::ColorImage>,
}

struct NextCaret {
    file: PathBuf,
    source: String,
    bytes: Range<usize>,
    printed: String,
    fraction: f32,
}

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
    pub inputs: Option<Arc<Inputs>>,
    pub edition: Option<Arc<Edition>>,
    pub page: usize,
    pub texture: Option<TextureHandle>,
    pub first_page: Option<TextureHandle>,
    proof: Option<Arc<egui::ColorImage>>,
    pub inline: Option<Inline>,
    pub block: Option<PaperBlock>,
    pub paper_cursor: bool,
    pub jump: Option<Range<usize>>,
    pub highlight: Option<(usize, [f32; 4], Instant)>,
    next_caret: Option<NextCaret>,
    pub pending: bool,
    pub error: Option<String>,
    pub status: String,
    pub echo: Option<(Range<usize>, String)>,
    pub live_image: Option<([f32; 4], [f32; 4], TextureHandle)>,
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
    page_request: mpsc::Sender<PageRequest>,
    raster_rx: mpsc::Receiver<Raster>,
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
        let (raster_tx, raster_rx) = mpsc::channel();
        let (page_request, requests) = mpsc::channel::<PageRequest>();
        let (inspect_page, pending_inspections) = mpsc::channel::<(Arc<Edition>, usize)>();
        let repaint = ctx.clone();
        thread::spawn(move || {
            while let Ok(first) = pending_inspections.recv() {
                let (doc, page) = pending_inspections.try_iter().last().unwrap_or(first);
                doc.inspect_paint(page);
                doc.prepare_excerpts(page, &repaint);
                repaint.request_repaint();
            }
        });
        let display = ctx.clone();
        thread::spawn(move || {
            while let Ok(first) = requests.recv() {
                // One Poppler writer for the page cache. When the reader scrolls
                // rapidly, skip queued pages that are no longer on screen.
                let PageRequest {
                    revision,
                    generation,
                    page,
                    doc,
                    editing_on_page,
                } = requests.try_iter().last().unwrap_or(first);
                let result = doc.raster(page, &AtomicBool::new(false));
                // An open field keeps its current proof while the replacement is checked.
                // Ordinary reading and page turns can display their raster immediately.
                if result.is_ok() && editing_on_page {
                    doc.inspect_paint(page);
                }
                let inspect = result.is_ok()
                    && (doc.pages[page].paint.get().is_none() || !doc.review_marks.is_empty());
                if raster_tx
                    .send(Raster {
                        revision,
                        generation,
                        doc: doc.clone(),
                        result,
                    })
                    .is_err()
                {
                    break;
                }
                display.request_repaint();
                if inspect {
                    let _ = inspect_page.send((doc, page));
                }
            }
        });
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
            inputs: None,
            edition: None,
            page: 0,
            texture: None,
            first_page: None,
            proof: None,
            inline: None,
            block: None,
            paper_cursor: false,
            jump: None,
            highlight: None,
            next_caret: None,
            pending: true,
            error: None,
            status: String::new(),
            echo: None,
            live_image: None,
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
            page_request,
            raster_rx,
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
    }
    fn send_live(&mut self, file: &Path, text: &str) {
        if !project::is_tex(file) {
            return;
        }
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if self.live_texts.get(file).is_some_and(|last| last == text) {
            return;
        }
        self.live_image = None;
        // A changed preamble or an unsupported script is picked up by the full build.
        if text.contains("ctex")
            || text.contains("luatexja")
            || text.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c))
        {
            self.live = None;
            self.live_attempted = false;
            return;
        }
        let target = self
            .edition
            .as_ref()
            .filter(|_| self.raster_ready && !self.conflict && file == self.file)
            .and_then(|doc| live::target(doc, file, text, self.page, self.proof.as_deref()?));
        live.edit(file, text, target);
        self.live_texts.insert(file.into(), text.into());
    }
    fn install(&mut self, doc: Arc<Edition>, ctx: &Gui) {
        if self.block.is_some() && self.page >= doc.pages.len() {
            self.deferred = Some(doc);
            return;
        }
        if !self.reviewing && !self.live_attempted && live::eligible(&doc.inputs, &self.main) {
            self.live_attempted = true;
            self.live = live::Live::start(&self.root, &self.main, ctx.clone());
            if self.live.is_some() {
                self.live_texts = doc.inputs.texts.clone();
            }
        }
        self.page = self.page.min(doc.pages.len() - 1);
        self.raster(doc);
    }
    fn display(&mut self, doc: Arc<Edition>) {
        self.first_page = None;
        self.pending = self.dirty()
            || doc.inputs.texts.get(&self.file) != Some(&self.base)
            || self
                .inputs
                .as_deref()
                .is_some_and(|inputs| inputs != &*doc.inputs);
        self.edition = Some(doc);
        if !self.pending {
            self.echo = None;
            self.live_image = None;
        }
        self.error = None;
        self.status = "排版已更新".into();
    }
    // Echo a single literal edit on the last proof while TeX computes line breaks.
    // Only a unique, previously located word on the displayed page is eligible.
    fn project_change(&self, file: &Path, after: &str) -> Option<(Range<usize>, String)> {
        if !self.raster_ready || self.conflict {
            return None;
        }
        let doc = self.edition.as_ref()?;
        let before = doc.inputs.texts.get(file)?;
        let (old, new) = mapping::changed_bytes(before, after);
        if old.is_empty() && new.is_empty() {
            return None;
        }
        // The same sentence may occur on a different page or in another file.
        let line = before[..old.start].bytes().filter(|&b| b == b'\n').count() + 1;
        if !doc.contains_source_line(self.page, file, line) {
            return None;
        }
        let (index, range) = mapping::edited_word(before, old.clone(), doc.pages.get(self.page)?)?;
        let p = &doc.pages[self.page];
        if p.paint
            .get()
            .is_some_and(|paint| !paint.allows(p.words[index].bounds))
        {
            return None;
        }
        let mut text = before[range.clone()].to_owned();
        text.replace_range(old.start - range.start..old.end - range.start, &after[new]);
        (!text.contains(['\\', '{', '}', '\n', '\r', '$', '%'])).then_some((index..index + 1, text))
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
                if self.dirty() || self.inline.is_some() || self.block.is_some() {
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
        while let Ok((revision, event)) = self.worker.events.try_recv() {
            if revision != self.worker.revision() {
                continue;
            }
            match event {
                Event::Changed(inputs) => {
                    self.first_page = None;
                    if self.file != self.main && !inputs.texts.contains_key(&self.file) {
                        if self.dirty() || self.block.is_some() || self.inline.is_some() {
                            self.conflict = true;
                            self.changed = None;
                        } else if let Err(err) = self.switch(&self.main.clone()) {
                            self.status = err.to_string();
                        }
                    }
                    self.deferred = None;
                    self.rendering = None;
                    if let Some(old) = &self.inputs
                        && (!old.same_dependencies(&inputs)
                            || old.texts[&self.main].split("\\begin{document}").next()
                                != inputs.texts[&self.main].split("\\begin{document}").next())
                    {
                        self.live = None;
                        self.live_attempted = false;
                        self.live_image = None;
                    }
                    if self.live.is_some() {
                        for (file, text) in &inputs.texts {
                            if file != &self.file || !self.dirty() {
                                self.send_live(file, text);
                            }
                        }
                    }
                    self.inputs = Some(inputs);
                    self.pending = true;
                    self.error = None;
                }
                Event::FirstPage(image) => {
                    if self.edition.is_none() && !self.dirty() && !self.conflict {
                        self.first_page = Some(ctx.load_texture(
                            "first-pass-cover",
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                Event::Built(doc) => {
                    if (self.dirty() && self.edition.is_some())
                        || (self.inline.is_some() && self.page >= doc.pages.len())
                    {
                        self.deferred = Some(doc);
                    } else {
                        self.install(doc, ctx);
                    }
                }
                Event::Error(error) => {
                    self.first_page = None;
                    self.next_caret = None;
                    self.deferred = None;
                    self.clear_preview();
                    self.pending = false;
                    self.error = Some(error);
                    self.status = if self.edition.is_some() {
                        "保留上次成功的页面"
                    } else {
                        "无法完成排版预览"
                    }
                    .into();
                    if self.texture.is_none() {
                        self.rendering = None;
                        self.load_page();
                    }
                }
            }
        }
        while let Ok(img) = self.raster_rx.try_recv() {
            if img.generation != self.raster_gen {
                continue;
            }
            self.rendering = None;
            // Navigation through the last readable edition remains available during
            // a rebuild or after an error. Only a fresh build can clear its status.
            let displayed = self
                .edition
                .as_ref()
                .is_some_and(|d| Arc::ptr_eq(d, &img.doc));
            if displayed
                || (img.revision == self.worker.revision()
                    && self
                        .inputs
                        .as_ref()
                        .is_some_and(|input| Arc::ptr_eq(input, &img.doc.inputs)))
            {
                match img.result {
                    Ok(image) => {
                        if self.dirty() && !displayed && self.edition.is_some() {
                            self.deferred = Some(img.doc);
                            continue;
                        }
                        if let Some(block) = &mut self.block {
                            if let Some(at) =
                                block.anchor_in(&img.doc, self.page, &self.file, &self.draft)
                                && img.doc.pages[self.page].allows_block(at)
                            {
                                block.anchor = at;
                            } else {
                                self.deferred = Some(img.doc);
                                self.raster_ready = true;
                                continue;
                            }
                        }
                        if let Some(edit) = &mut self.inline {
                            let Some(words) =
                                edit.updated_words(&img.doc, self.page, &self.file, &self.draft)
                            else {
                                self.deferred = Some(img.doc);
                                self.status = "结束本行编辑后更新排版".into();
                                continue;
                            };
                            edit.docked |= img.doc.pages[self.page]
                                .input_right(words.clone())
                                .is_none();
                            edit.words = words;
                            edit.proof_text.clone_from(&edit.text);
                        }
                        let image = Arc::new(image);
                        self.proof = Some(image.clone());
                        self.texture =
                            Some(ctx.load_texture("proof", image, egui::TextureOptions::LINEAR));
                        if !displayed {
                            self.display(img.doc);
                        }
                    }
                    Err(e) => {
                        self.first_page = None;
                        self.error = Some(format!(
                            "PDF 已生成，无法绘制第 {} 页：{e:#}",
                            self.page + 1
                        ));
                    }
                }
                self.raster_ready = true;
            }
        }
        if self.inline.is_none()
            && self.block.is_none()
            && !self.dirty()
            && let Some(doc) = self.deferred.take()
            && doc.inputs.texts.get(&self.file) == Some(&self.base)
        {
            self.install(doc, ctx);
        }
        if self.raster_ready
            && !self.pending
            && self.inline.is_none()
            && !self.conflict
            && let Some(next) = self.next_caret.take()
            && let Err(error) = self.resume_caret(next)
        {
            self.status = error.to_string();
        }
        if let Some(live) = &self.live {
            while let Ok((id, frame)) = live.frames.try_recv() {
                if id == live.serial
                    && self.pending
                    && self.raster_ready
                    && !self.conflict
                    && self.inline.is_none()
                    && self
                        .edition
                        .as_ref()
                        .and_then(|d| d.pages[self.page].paint.get())
                        .is_some_and(|paint| paint.allows(frame.old) && paint.allows(frame.new))
                {
                    self.live_image = Some((
                        frame.old,
                        frame.new,
                        ctx.load_texture("live-tex", frame.image, egui::TextureOptions::LINEAR),
                    ));
                    self.status = "段落已排版，正在更新全篇".into();
                }
            }
        }
    }
    fn clear_preview(&mut self) {
        self.live_image = None;
        self.echo = None;
        if let Some(live) = &mut self.live {
            live.serial += 1;
        }
    }
    pub fn load_page(&mut self) {
        // A page turn can arrive after compilation, before its first texture.
        if let Some(doc) = self.rendering.clone().or_else(|| self.edition.clone()) {
            self.page = self.page.min(doc.pages.len() - 1);
            self.texture = None;
            self.raster(doc);
        }
    }
    fn raster(&mut self, doc: Arc<Edition>) {
        self.clear_preview();
        self.raster_gen += 1;
        let generation = self.raster_gen;
        let revision = self.worker.revision();
        self.raster_ready = false;
        self.rendering = Some(doc.clone());
        let _ = self.page_request.send(PageRequest {
            revision,
            generation,
            page: self.page,
            doc,
            editing_on_page: self.block.is_some()
                || self.inline.as_ref().is_some_and(|e| !e.docked),
        });
    }
    pub fn select(&mut self, index: usize, fraction: f32) -> Result<bool> {
        self.next_caret = None;
        self.save()?;
        let doc = self.edition.clone().context("尚无排版结果")?;
        ensure!(
            self.raster_ready && !self.pending && self.error.is_none(),
            "正在等待与磁盘一致的排版"
        );
        ensure!(
            self.current_inputs()? == *doc.inputs,
            "工程已在外部更新，请等待新版排版"
        );
        let Hit {
            file, line, range, ..
        } = doc.hit(self.page, index)?;
        self.switch(&file)?;
        ensure!(
            doc.inputs.texts[&file] == self.base && self.current_text(&file)? == self.base,
            "源文件已变更，待页面更新后重新选择"
        );
        self.jump = range
            .clone()
            .or_else(|| mapping::line_range(&self.base, line).map(|r| r.start..r.start));
        self.status = format!("{} · 第 {line} 行", file.display());
        if let Some(range) = range {
            let page = &doc.pages[self.page];
            let (words, range, offset) =
                mapping::editable_run(&self.base, line, page, index, range);
            let word = mapping::printed(&page.words[index].text);
            let printed = if words.len() == 1 {
                word.clone()
            } else {
                self.base[range.clone()].to_owned()
            };
            // The inline field can extend to the next word. Keep decorated text
            // editable above the page without erasing its colour, rules or pictures.
            let docked = page.input_right(words.clone()).is_none();
            self.inline = Some(Inline {
                docked,
                words,
                text: printed.clone(),
                proof_text: printed.clone(),
                printed,
                caret: Some((offset, word.chars().count(), fraction)),
                composing: false,
                range,
                expected: self.base.clone(),
            });
            Ok(true)
        } else {
            self.status
                .push_str(" · 已定位源码行，请点击源码选择具体插入位置");
            Ok(false)
        }
    }
    pub fn move_caret(&mut self, index: usize, fraction: f32) -> Result<bool> {
        if self.inline.is_none() {
            return self.select(index, fraction);
        }
        let doc = self.edition.clone().context("等待页面更新")?;
        self.apply()?;
        if !self.pending && self.raster_ready {
            return self.select(index, fraction);
        }
        let hit = doc.hit(self.page, index)?;
        let Some(bytes) = hit.range else {
            self.switch(&hit.file)?;
            self.jump = mapping::line_range(&self.draft, hit.line);
            return Ok(false);
        };
        let before = &doc.inputs.texts[&hit.file];
        let source = self.current_text(&hit.file)?;
        // Translate an unchanged prefix or suffix across the edit that just committed.
        // Recheck these bytes against the incoming PDF before restoring the cursor.
        let start = match (
            source.starts_with(&before[..bytes.end]),
            source.ends_with(&before[bytes.start..]),
        ) {
            (true, true) if source.len() != before.len() => return Ok(true),
            (true, _) => bytes.start,
            (_, true) => source.len() - (before.len() - bytes.start),
            _ => return Ok(true),
        };
        self.next_caret = Some(NextCaret {
            file: hit.file,
            source,
            bytes: start..start + bytes.len(),
            printed: doc.pages[self.page].words[index].text.clone(),
            fraction,
        });
        self.status = "正在定位下一处光标".into();
        Ok(true)
    }
    fn resume_caret(&mut self, next: NextCaret) -> Result<()> {
        let doc = self.edition.as_ref().context("等待页面更新")?;
        if doc.inputs.texts.get(&next.file) != Some(&next.source) {
            return Ok(());
        }
        let line = next.source[..next.bytes.start]
            .bytes()
            .filter(|&b| b == b'\n')
            .count()
            + 1;
        let page = &doc.pages[self.page];
        for (i, _) in page
            .words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.text == next.printed)
        {
            if mapping::locate(&next.source, line, page, i) == Some(next.bytes.clone()) {
                let hit = doc.hit(self.page, i)?;
                if hit.file == next.file && hit.range == Some(next.bytes.clone()) {
                    self.select(i, next.fraction)?;
                    break;
                }
            }
        }
        Ok(())
    }
    pub fn inline_changed(&mut self) {
        let Some(edit) = &self.inline else { return };
        self.worker.editing();
        self.draft = edit.draft_source();
        self.changed = (!edit.composing).then(Instant::now);
        self.pending |= self.dirty();
        self.status = "正在编辑页面正文".into();
    }
    pub fn cancel_inline(&mut self) -> Result<()> {
        ensure!(
            !self.conflict && self.current_text(&self.file)? == self.base,
            "磁盘内容已改变，已保留页面输入"
        );
        if let Some(edit) = &mut self.inline {
            edit.text.clone_from(&edit.printed);
            self.inline_changed();
            self.apply()?;
        }
        Ok(())
    }
    pub fn apply(&mut self) -> Result<()> {
        let Some(edit) = self.inline.as_ref() else {
            return Ok(());
        };
        if self.conflict || self.current_text(&self.file)? != self.base {
            self.conflict = true;
            bail!("源码已改变。页面输入已保留，可复制后载入磁盘版本。");
        }
        self.draft = edit.draft_source();
        let echo = (edit.text != edit.proof_text).then(|| (edit.words.clone(), edit.text.clone()));
        self.save()?;
        self.echo = echo;
        // A quick undo can restore the displayed version before a disk poll observes the edit.
        if self
            .edition
            .as_ref()
            .is_some_and(|doc| doc.inputs.texts.get(&self.file) == Some(&self.base))
            && self
                .inputs
                .as_ref()
                .is_some_and(|i| i.texts.get(&self.file) == Some(&self.base))
        {
            self.pending = false;
        }
        self.inline = None;
        self.send_live(&self.file.clone(), &self.draft.clone());
        self.status = if self.reviewing {
            "页面修改已保存为建议"
        } else {
            "页面修改已写回源文件"
        }
        .into();
        Ok(())
    }
    pub fn refresh(&mut self) -> Result<()> {
        self.apply()?;
        self.save()?;
        self.worker.refresh();
        self.pending = true;
        Ok(())
    }
    pub fn export(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
            "请选择 .pdf 文件"
        );
        let doc = self.edition.as_ref().context("等待首次排版完成")?;
        ensure!(
            !self.dirty()
                && !self.conflict
                && !self.pending
                && self.inline.is_none()
                && self.error.is_none(),
            "等待当前稿件完成排版后再导出"
        );
        ensure!(
            Inputs::read(&self.root, &self.main)? == *doc.inputs,
            "工程已改变，等待最新排版后再导出"
        );
        Self::copy_output(&doc.pdf, path)
    }
    pub fn export_page_png(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            "请选择 .png 文件"
        );
        let doc = self.edition.as_ref().context("等待首次排版完成")?;
        ensure!(
            self.raster_ready
                && self.texture.is_some()
                && !self.dirty()
                && !self.conflict
                && !self.pending
                && self.error.is_none()
                && self.inline.is_none()
                && self.current_inputs()? == *doc.inputs,
            "等待当前页面完成排版后再导出"
        );
        Self::copy_output(&doc.raster_path(self.page, "page"), path)
    }
    pub fn export_accepted(root: &Path, main: &Path, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pdf")),
            "请选择 .pdf 文件"
        );
        let inputs = Arc::new(Inputs::read(root, main)?);
        let doc = crate::typeset::Compiler::new()?.compile(
            root,
            main,
            inputs.clone(),
            &AtomicBool::new(false),
        )?;
        ensure!(
            Inputs::read(root, main)? == *inputs,
            "正式稿在导出期间已更新，请重试"
        );
        Self::copy_output(&doc.pdf, path)
    }
    fn copy_output(source: &Path, path: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("无输出目录")?)?;
        std::io::copy(&mut fs::File::open(source)?, &mut tmp)?;
        tmp.persist(path)?;
        Ok(())
    }
}
