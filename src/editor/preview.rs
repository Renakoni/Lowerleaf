use super::Editor;
use crate::{
    project,
    typeset::{Edition, Event, live, mapping},
};
use anyhow::Result;
use eframe::egui::{self, Context as Gui};
use std::{
    ops::Range,
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
};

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

pub(super) struct PageRenderer {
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
        Self {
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
        let _ = self.renderer.requests.send(PageRequest {
            revision,
            generation,
            page: self.page,
            doc,
            editing_on_page: self.block.is_some()
                || self.inline.as_ref().is_some_and(|e| !e.docked),
        });
    }
}
