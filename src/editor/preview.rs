use super::Editor;
use crate::{
    project,
    typeset::{Edition, Event, live, mapping},
};
use anyhow::Result;
use eframe::egui::{self, Context as Gui};
use std::{
    collections::HashMap,
    ops::Range,
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
};

struct PageRequest {
    revision: u64,
    generation: Option<u64>,
    page: usize,
    doc: Arc<Edition>,
    editing_on_page: bool,
}

struct Raster {
    page: usize,
    revision: u64,
    generation: Option<u64>,
    doc: Arc<Edition>,
    result: Result<egui::ColorImage>,
}

struct PageImage {
    pixels: Arc<egui::ColorImage>,
    texture: egui::TextureHandle,
}

impl PageImage {
    fn new(ctx: &Gui, image: egui::ColorImage) -> Self {
        let pixels = Arc::new(image);
        let texture = ctx.load_texture("proof", pixels.clone(), egui::TextureOptions::LINEAR);
        Self { pixels, texture }
    }
}

pub(super) struct PageRenderer {
    nearby: HashMap<usize, Option<PageImage>>,
    prefetching: bool,
    requests: mpsc::Sender<PageRequest>,
    results: mpsc::Receiver<Raster>,
}

impl PageRenderer {
    pub(super) fn start(ctx: &Gui) -> Self {
        let (raster_tx, raster_rx) = mpsc::channel();
        let (page_request, requests) = mpsc::channel::<PageRequest>();
        let (inspect_page, pending_inspections) = mpsc::channel::<(Arc<Edition>, usize)>();
        let repaint = ctx.clone();
        thread::spawn(move || {
            while let Ok((doc, page)) = pending_inspections.recv() {
                doc.inspect_paint(page);
                doc.prepare_excerpts(page, &repaint);
                repaint.request_repaint();
            }
        });
        let display = ctx.clone();
        thread::spawn(move || {
            let mut neighbour = None;
            while let Some(first) = neighbour.take().or_else(|| requests.recv().ok()) {
                let mut active = None;
                for request in std::iter::once(first).chain(requests.try_iter()) {
                    if request.generation.is_some() {
                        active = Some(request);
                    } else {
                        neighbour = Some(request);
                    }
                }
                // One Poppler writer for the page cache. When the reader scrolls
                // rapidly, skip queued pages that are no longer on screen.
                let PageRequest {
                    revision,
                    generation,
                    page,
                    doc,
                    editing_on_page,
                } = active.or_else(|| neighbour.take()).unwrap();
                let result = doc.raster(page, &AtomicBool::new(false));
                // An open field keeps its current proof while the replacement is checked.
                // Ordinary reading and page turns can display their raster immediately.
                if result.is_ok() && (editing_on_page || generation.is_none()) {
                    doc.inspect_paint(page);
                }
                let inspect = result.is_ok()
                    && (doc.pages[page].paint.get().is_none() || !doc.review_marks.is_empty());
                if raster_tx
                    .send(Raster {
                        page,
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
        Self {
            nearby: HashMap::new(),
            prefetching: false,
            requests: page_request,
            results: raster_rx,
        }
    }
}

impl Editor {
    pub(super) fn send_live(&mut self, file: &Path, text: &str) {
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
        self.renderer.nearby.clear();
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
    pub(super) fn project_change(
        &self,
        file: &Path,
        after: &str,
    ) -> Option<(Range<usize>, String)> {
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
    pub(super) fn poll_compiler(&mut self, ctx: &Gui) {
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
    }
    pub(super) fn poll_pages(&mut self, ctx: &Gui) {
        while let Ok(img) = self.renderer.results.try_recv() {
            let displayed = self
                .edition
                .as_ref()
                .is_some_and(|d| Arc::ptr_eq(d, &img.doc));
            let Some(generation) = img.generation else {
                self.renderer.prefetching = false;
                if displayed {
                    self.renderer.nearby.insert(
                        img.page,
                        img.result.ok().map(|image| PageImage::new(ctx, image)),
                    );
                }
                continue;
            };
            if generation != self.raster_gen {
                continue;
            }
            self.rendering = None;
            // Navigation through the last readable edition remains available during
            // a rebuild or after an error. Only a fresh build can clear its status.
            if displayed
                || (img.revision == self.worker.revision()
                    && self
                        .inputs
                        .as_ref()
                        .is_some_and(|input| Arc::ptr_eq(input, &img.doc.inputs)))
            {
                match img.result {
                    Ok(image) => {
                        if !displayed
                            && self.edition.is_some()
                            && (self.dirty()
                                || (self.page != img.page
                                    && (self.block.is_some() || self.inline.is_some())))
                        {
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
                        let image = PageImage::new(ctx, image);
                        self.page = img.page;
                        self.reading_page = self.reading_page.min(img.doc.pages.len() - 1);
                        self.proof = Some(image.pixels.clone());
                        self.texture = Some(image.texture.clone());
                        if !displayed {
                            self.display(img.doc);
                        }
                        self.renderer.nearby.insert(img.page, Some(image));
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
    }
    pub(super) fn poll_live(&mut self, ctx: &Gui) {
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
    pub(super) fn clear_preview(&mut self) {
        self.live_image = None;
        self.echo = None;
        if let Some(live) = &mut self.live {
            live.serial += 1;
        }
    }
    pub fn page_texture(&self, page: usize) -> Option<egui::TextureId> {
        if page == self.page
            && let Some(texture) = &self.texture
        {
            return Some(texture.id());
        }
        Some(self.renderer.nearby.get(&page)?.as_ref()?.texture.id())
    }

    pub fn prefetch_pages(&mut self, doc: &Arc<Edition>, visible: Range<usize>) {
        let nearby = visible.start.saturating_sub(1)..(visible.end + 1).min(doc.pages.len());
        self.renderer
            .nearby
            .retain(|&page, _| page == self.page || nearby.contains(&page));
        if !self.renderer.prefetching
            && let Some(page) = visible
                .chain(nearby)
                .find(|&page| page != self.page && !self.renderer.nearby.contains_key(&page))
        {
            self.renderer.prefetching = self
                .renderer
                .requests
                .send(PageRequest {
                    revision: self.worker.revision(),
                    generation: None,
                    page,
                    doc: doc.clone(),
                    editing_on_page: false,
                })
                .is_ok();
        }
    }

    pub fn activate_page(&mut self, page: usize) -> Result<()> {
        if page != self.page {
            anyhow::ensure!(
                !self.composing && !self.inline.as_ref().is_some_and(|i| i.composing),
                "请先完成当前输入"
            );
            self.apply()?;
            if self.block.is_some() {
                self.flush()?;
                self.block = None;
            }
            self.page = page;
            self.load_page();
        }
        Ok(())
    }

    pub fn reveal_page(&mut self, page: usize, bounds: Option<[f32; 4]>) -> Result<()> {
        self.activate_page(page)?;
        self.reading_page = self.page;
        self.highlight = bounds.map(|b| (page, b, std::time::Instant::now()));
        self.scroll_to_page = true;
        Ok(())
    }

    pub fn load_page(&mut self) {
        // A page turn can arrive after compilation, before its first texture.
        if let Some(doc) = self.rendering.clone().or_else(|| self.edition.clone()) {
            if self.edition.as_ref().is_some_and(|d| Arc::ptr_eq(d, &doc))
                && let Some(Some(image)) = self.renderer.nearby.get(&self.page)
            {
                self.texture = Some(image.texture.clone());
                self.proof = Some(image.pixels.clone());
                self.raster_gen += 1;
                self.rendering = None;
                self.raster_ready = true;
                self.clear_preview();
            } else {
                self.texture = None;
                self.raster(doc);
            }
        }
    }
    fn raster(&mut self, doc: Arc<Edition>) {
        self.clear_preview();
        self.raster_gen += 1;
        let generation = self.raster_gen;
        let revision = self.worker.revision();
        self.raster_ready = false;
        self.rendering = Some(doc.clone());
        let _ = self.renderer.requests.send(PageRequest {
            revision,
            generation: Some(generation),
            page: self.page.min(doc.pages.len() - 1),
            doc,
            editing_on_page: self.block.is_some()
                || self.inline.as_ref().is_some_and(|e| !e.docked),
        });
    }
}
