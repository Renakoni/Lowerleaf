mod han;
mod patch;
use super::Editor;
use crate::{
    project,
    typeset::{Edition, Event, live, mapping},
};
use anyhow::Result;
use eframe::egui::{self, Context as Gui};
pub(crate) use patch::Patch;
use std::{
    collections::HashMap,
    ops::Range,
    path::Path,
    sync::{Arc, Weak, atomic::AtomicBool, mpsc},
    thread,
};

struct PageRequest {
    revision: u64,
    generation: Option<u64>,
    page: usize,
    doc: Arc<Edition>,
    editing_on_page: bool,
    base: Weak<egui::ColorImage>,
}

struct Raster {
    page: usize,
    revision: u64,
    generation: Option<u64>,
    doc: Arc<Edition>,
    result: Result<Prepared>,
}

// Compare and extract the changed pixels on the renderer thread. The view
// may have changed pages before the result arrives, so remember the exact base.
struct Prepared {
    base: Weak<egui::ColorImage>,
    image: egui::ColorImage,
    patches: Option<Vec<([usize; 2], egui::ColorImage)>>,
}

impl Prepared {
    fn new(base: Weak<egui::ColorImage>, image: egui::ColorImage) -> Self {
        let patches = base
            .upgrade()
            .and_then(|old| super::patches::between(&old, &image))
            .map(|rects| {
                rects
                    .into_iter()
                    .map(|r| {
                        (
                            [r.left() as usize, r.top() as usize],
                            image.region(&r, None),
                        )
                    })
                    .collect()
            });
        Self {
            base,
            image,
            patches,
        }
    }
}

struct PageImage {
    pixels: Arc<egui::ColorImage>,
    texture: egui::TextureHandle,
}

impl PageImage {
    fn update(ctx: &Gui, old: Option<Self>, prepared: Prepared) -> Self {
        let Prepared {
            image,
            patches,
            base,
        } = prepared;
        if let (Some(mut old), Some(plan)) = (old, patches)
            && base.ptr_eq(&Arc::downgrade(&old.pixels))
        {
            if plan.is_empty() {
                return old;
            }
            for (at, pixels) in plan {
                old.texture
                    .set_partial(at, pixels, egui::TextureOptions::LINEAR);
            }
            old.pixels = Arc::new(image);
            return old;
        }
        let pixels = Arc::new(image);
        let texture = ctx.load_texture("proof", pixels.clone(), egui::TextureOptions::LINEAR);
        Self { pixels, texture }
    }
}

struct Picture {
    frames: mpsc::Receiver<(Arc<project::Inputs>, live::Frame)>,
    shown: Option<Arc<project::Inputs>>,
}

// A previous page is a temporary display for an exact source reversal.
// The current edition keeps its own texture base, hit tests and export.
struct PriorPage {
    file: std::path::PathBuf,
    text: String,
    page: usize,
    pixels: Arc<egui::ColorImage>,
}

pub(super) struct PageRenderer {
    prior: Option<PriorPage>,
    han: Option<han::Pending>,
    caption: Option<crate::typeset::caption::Warm>,
    standby: Option<Arc<crate::typeset::standby::Warm>>,
    restore: Option<mpsc::Receiver<live::Frame>>,
    repaint: Gui,
    nearby: HashMap<usize, Option<PageImage>>,
    previous: HashMap<usize, PageImage>,
    prefetching: bool,
    retry_after_inspection: bool,
    picture: Option<Picture>,
    requests: mpsc::Sender<PageRequest>,
    results: mpsc::Receiver<Raster>,
}

impl PageRenderer {
    fn base(&self, page: usize) -> Weak<egui::ColorImage> {
        self.nearby
            .get(&page)
            .and_then(Option::as_ref)
            .or_else(|| self.previous.get(&page))
            .map(|p| Arc::downgrade(&p.pixels))
            .unwrap_or_default()
    }

    pub(super) fn clear(&mut self) {
        self.nearby.clear();
        self.previous.clear();
        self.prior = None;
        self.restore = None;
        self.han = None;
    }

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
                    base,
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
                        result: result.map(|image| Prepared::new(base, image)),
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
            previous: HashMap::new(),
            prefetching: false,
            retry_after_inspection: false,
            picture: None,
            prior: None,
            restore: None,
            han: None,
            caption: None,
            standby: None,
            repaint: ctx.clone(),
            requests: page_request,
            results: raster_rx,
        }
    }
}

// The patch contains the exact proof pixels, including any material TeX
// drew over the picture. Keep the CPU proof unchanged for undo.
fn picture_patch(
    old: &egui::ColorImage,
    new: &egui::ColorImage,
    [w, h]: [f32; 2],
) -> Option<live::Frame> {
    let delta = super::patches::between(old, new)?
        .into_iter()
        .reduce(egui::Rect::union)?;
    let area = delta.expand(1.).intersect(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(new.width() as f32, new.height() as f32),
    ));
    let sx = w / new.width() as f32;
    let sy = h / new.height() as f32;
    let bounds = [
        area.left() * sx,
        area.top() * sy,
        area.right() * sx,
        area.bottom() * sy,
    ];
    Some(live::Frame {
        old: bounds,
        new: bounds,
        image: new.region(&area, None),
        band: None,
        backed: false,
        verified_rules: Vec::new(),
    })
}

impl Editor {
    // Replacing a page leaves its proof and texture together until display().
    // Navigation clears the texture. A pending replacement may serve as a
    // base only when this source is the sole change to the displayed project.
    fn live_base(&self) -> bool {
        // A source change can alter a printed hash elsewhere on the page.
        self.texture.is_some()
            && self
                .edition
                .as_ref()
                .is_some_and(|doc| !doc.reads_file_details)
            && (self.raster_ready
                || self
                    .edition
                    .as_ref()
                    .zip(self.inputs.as_ref())
                    .is_some_and(|(doc, inputs)| {
                        doc.inputs.same_dependencies(inputs)
                            && doc.inputs.texts.iter().all(|(p, t)| {
                                if p != &self.file {
                                    return inputs.texts.get(p) == Some(t);
                                }
                                p != &self.main
                                    || t.split("\\begin{document}").next()
                                        == inputs.texts[p].split("\\begin{document}").next()
                            })
                    }))
    }

    fn remember(&self, doc: &Edition, page: usize) -> Option<PriorPage> {
        let old = self.edition.as_ref()?;
        let text = old.inputs.texts.get(&self.file)?;
        if self.reviewing
            || page != self.page
            || old.reads_file_details
            || old.auxiliary.is_none()
            || old.auxiliary != doc.auxiliary
            || text.len() > 1_048_576
            || old.pages.get(page)?.size != doc.pages.get(page)?.size
            || !project::is_tex(&self.file)
            || doc.inputs.texts.get(&self.file)? == text
            || old.inputs.dirs != doc.inputs.dirs
            || old
                .inputs
                .texts
                .get(&self.main)?
                .split_once(r"\begin{document}")?
                .0
                != doc
                    .inputs
                    .texts
                    .get(&self.main)?
                    .split_once(r"\begin{document}")?
                    .0
            || !old.inputs.same_dependencies(&doc.inputs)
            || old
                .inputs
                .texts
                .iter()
                .any(|(path, s)| path != &self.file && doc.inputs.texts.get(path) != Some(s))
        {
            return None;
        }
        Some(PriorPage {
            file: self.file.clone(),
            text: text.clone(),
            page,
            pixels: self.renderer.nearby.get(&page)?.as_ref()?.pixels.clone(),
        })
    }

    fn reverse_edit(&self, file: &Path, text: &str) -> Option<mpsc::Receiver<live::Frame>> {
        let prior = self.renderer.prior.as_ref()?;
        if self.reviewing
            || !self.dirty()
            || self.error.is_some()
            || !self.raster_ready
            || self.block.is_some()
            || self.inline.is_some()
            || prior.page != self.page
            || file != prior.file
            || prior.text != text
        {
            return None;
        }
        let doc = self.edition.as_ref()?;
        let base = self.proof.as_ref()?;
        if !Arc::ptr_eq(self.inputs.as_ref()?, &doc.inputs) || base.size != prior.pixels.size {
            return None;
        }
        // A file notification can still be queued. Verify the on-disk
        // project off the UI thread before exposing historical pixels.
        let (root, main) = (self.root.clone(), self.main.clone());
        let old = doc.inputs.clone();
        let (base, pixels) = (base.clone(), prior.pixels.clone());
        let size = doc.pages[self.page].size;
        let repaint = self.renderer.repaint.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            if project::Inputs::read(&root, &main).is_ok_and(|now| now == *old)
                && let Some(frame) = picture_patch(&base, &pixels, size)
                && tx.send(frame).is_ok()
            {
                repaint.request_repaint();
            }
        });
        Some(rx)
    }

    pub(super) fn send_live(&mut self, file: &Path, text: &str) {
        if !project::is_tex(file) {
            return;
        }
        if self.live.is_some() && self.live_texts.get(file).is_some_and(|last| last == text) {
            return;
        }
        // Input can arrive after poll_live but before the paper is drawn.
        // An unsubmitted reply must not outlive the text it belongs to.
        let skipped = self.live_image.as_ref().is_some_and(|v| !v.2.presented());
        if skipped {
            self.live_image = None;
        }
        let visible = !self.conflict && file == self.file && self.live_base();
        let restore = visible.then(|| self.reverse_edit(file, text)).flatten();
        if visible && restore.is_none() && self.dirty() && self.renderer.han.is_none() {
            self.renderer.han = self.han_edit(file, text);
        }
        // Leave the last uploaded ink in place while checking the same
        // page. A cancelled job cannot extend this deadline indefinitely.
        let checking = restore.is_some() || (visible && self.renderer.han.is_some());
        if checking {
            if let Some(mut last) = self.live_image.take() {
                last.2.hold = Some(std::time::Instant::now());
                self.prior_image = Some(last);
            } else if skipped
                && let Some(at) = self.prior_image.as_mut().and_then(|v| v.2.hold.as_mut())
            {
                // The preceding edit was verified, but no draw intervened.
                // Give this edit its own grace period. Failed jobs cannot renew it.
                *at = std::time::Instant::now();
            }
        } else if self.live.is_none() {
            self.prior_image = None;
        }
        if let Some(rx) = restore {
            if let Some(live) = self.live.as_mut() {
                live.edit(file, text, None);
                self.live_texts.insert(file.into(), text.into());
            }
            self.renderer.retry_after_inspection = false;
            self.renderer.restore = Some(rx);
            return;
        }
        let Some(live) = self.live.as_mut() else {
            self.live_image = None;
            return;
        };
        self.renderer.retry_after_inspection = false;
        // A changed preamble or an unsupported script is picked up by the full build.
        if !live.stock()
            && (text.contains("ctex")
                || text.contains("luatexja")
                || text.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c)))
        {
            self.live = None;
            self.live_attempted = false;
            if !checking {
                self.live_image = None;
                self.prior_image = None;
            }
            return;
        }
        let target = self.edition.as_ref().filter(|_| visible).and_then(|doc| {
            if live.stock() && doc.pages.get(self.page)?.paint.get().is_none() {
                self.renderer.retry_after_inspection = true;
                return None;
            }
            live::target(doc, file, text, self.page, self.proof.as_ref()?, live)
        });
        if !checking {
            let held = self.prior_image.take();
            let mut last = self
                .live_image
                .take()
                .or_else(|| held.filter(|v| v.2.hold.is_some()));
            if let Some((_, _, patch)) = &mut last
                && patch.hold.is_some()
            {
                patch.hold = Some(std::time::Instant::now());
            }
            self.prior_image = last.filter(|(old, _, patch)| {
                if patch.hold.is_some() {
                    return visible
                        && self.raster_ready
                        && !self.reviewing
                        && self
                            .edition
                            .as_ref()
                            .is_some_and(|doc| live.can_repage(&self.main, doc, (file, text)));
                }
                target.as_ref().is_some_and(|t| t.covers(*old))
            });
        }
        live.edit(file, text, target);
        self.live_texts.insert(file.into(), text.into());
    }
    fn install(&mut self, doc: Arc<Edition>, ctx: &Gui) {
        if self.block.is_some() && self.page >= doc.pages.len() {
            self.deferred = Some(doc);
            return;
        }
        self.start_live(&doc.inputs, ctx);
        if let Some(live) = &mut self.live {
            live.match_fonts(&doc, &self.root, &self.main, ctx);
        }
        self.raster(doc);
    }
    fn start_live(&mut self, inputs: &project::Inputs, ctx: &Gui) {
        if !self.reviewing && !self.live_attempted {
            self.live_attempted = true;
            self.live = live::Live::start(&self.root, &self.main, inputs, ctx.clone());
            if self.live.is_some() {
                self.live_texts = inputs.texts.clone();
            }
        }
    }
    fn display(&mut self, doc: Arc<Edition>) {
        self.first_page = None;
        self.pending = self.dirty()
            || doc.inputs.texts.get(&self.file) != Some(&self.base)
            || self
                .inputs
                .as_deref()
                .is_some_and(|inputs| inputs != &*doc.inputs);
        // Keep adjacent pages visible during rasterization, without using old
        // pixels for hit testing or editing the new edition.
        for (page, image) in self.renderer.nearby.drain() {
            if let Some(image) = image
                && page != self.page
            {
                self.renderer.previous.insert(page, image);
            }
        }
        self.renderer.standby = if !self.reviewing
            && !self.pending
            && self.live.as_ref().is_none_or(|l| !l.has_page_worker())
        {
            crate::typeset::standby::Warm::start(&doc, &self.root, &self.main)
        } else {
            None
        };
        self.edition = Some(doc);
        self.cancel_picture();
        self.prior_image = None;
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
            self.eps_progress = None;
            match event {
                Event::Converting(progress) => self.eps_progress = progress,
                Event::Changed(inputs, picture) => {
                    // A verified second replacement can arrive before the
                    // compiler finishes the earlier, superseded revision.
                    if self
                        .renderer
                        .picture
                        .as_ref()
                        .and_then(|p| p.shown.as_deref())
                        == Some(&inputs)
                    {
                        self.inputs = Some(inputs);
                        continue;
                    }
                    // Two exports of the same file can arrive before a full
                    // build completes. Keep only ink actually drawn on this
                    // page, until the next proof replaces it in the same paint.
                    let held = picture.as_ref().and_then(|next| {
                        self.renderer.picture.as_ref()?;
                        let file = inputs.replaced_picture(&next.base)?;
                        if self.inputs.as_ref()?.replaced_picture(&next.base) != Some(file) {
                            return None;
                        }
                        self.live_image
                            .take()
                            .filter(|v| v.2.presented())
                            .or_else(|| self.prior_image.take())
                    });
                    let own_save = self.renderer.han.is_some()
                        && self.edition.as_ref().is_some_and(|doc| {
                            doc.inputs.matches_edit(&inputs, &self.file, &self.draft)
                        });
                    if !own_save {
                        if self.renderer.han.is_some() {
                            self.live_image = None;
                        }
                        self.cancel_picture();
                    }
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
                    if self.renderer.prior.is_some()
                        && let Some(old) = &self.inputs
                        && (old.dirs != inputs.dirs
                            || !old.same_dependencies(&inputs)
                            || old
                                .texts
                                .iter()
                                .any(|(p, s)| p != &self.file && inputs.texts.get(p) != Some(s)))
                    {
                        self.renderer.prior = None;
                        self.clear_preview();
                    }
                    if let Some(old) = &self.inputs
                        && (!old.same_dependencies(&inputs)
                            || old.driver(&self.main) != inputs.driver(&self.main)
                            || old.texts[&self.main].split("\\begin{document}").next()
                                != inputs.texts[&self.main].split("\\begin{document}").next())
                    {
                        if picture.is_none() || !self.live.as_ref().is_some_and(live::Live::stock) {
                            self.live = None;
                            self.live_attempted = false;
                        }
                        self.clear_preview();
                    }
                    if !self.reviewing {
                        crate::typeset::caption::Warm::prepare(
                            &mut self.renderer.caption,
                            &inputs.texts[&self.main],
                            inputs.driver(&self.main),
                        );
                    }
                    // A stock worker only needs a fixed profile. Warm its fonts during
                    // the initial full build, without loading a second copy of the project.
                    if !self.live_attempted && !live::use_rtex(&inputs, &self.main) {
                        self.start_live(&inputs, ctx);
                    }
                    if self.live.is_some() {
                        for (file, text) in &inputs.texts {
                            if file != &self.file || !self.dirty() {
                                self.send_live(file, text);
                            }
                        }
                    }
                    if let Some(change) = picture
                        && !self.dirty()
                        && !self.conflict
                        && self.inline.is_none()
                        && self.block.is_none()
                        && self.raster_ready
                        && !self.reviewing
                        && let (Some(doc), Some(old)) = (self.edition.clone(), self.proof.clone())
                        && Arc::ptr_eq(&doc.inputs, &change.base)
                    {
                        let (tx, rx) = mpsc::channel();
                        let page = self.page;
                        let repaint = ctx.clone();
                        let (root, main, snapshot) =
                            (self.root.clone(), self.main.clone(), inputs.clone());
                        let reflow = self
                            .live
                            .as_ref()
                            .and_then(|live| live.reflow(&doc, page, &root, &main, &snapshot));
                        self.prior_image = held;
                        self.renderer.picture = Some(Picture {
                            frames: rx,
                            shown: None,
                        });
                        thread::spawn(move || {
                            if let Ok((latest, image)) =
                                change.current(&doc, page, &old, (&root, &main), snapshot, reflow)
                                && let Some(frame) =
                                    picture_patch(&old, &image, doc.pages[page].size)
                                && tx.send((latest, frame)).is_ok()
                            {
                                repaint.request_repaint();
                            }
                        });
                    }
                    self.inputs = Some(inputs);
                    self.pending = true;
                    self.error = None;
                }
                Event::FirstPage((image, size)) => {
                    if self.edition.is_none() && !self.dirty() && !self.conflict {
                        self.first_page_size = size.into();
                        self.first_page = Some(ctx.load_texture(
                            "first-pass-cover",
                            image,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                }
                Event::Built(doc, log) => {
                    self.compile_log = log;
                    if (self.dirty() && self.edition.is_some())
                        || (self.inline.is_some() && self.page >= doc.pages.len())
                    {
                        self.deferred = Some(doc);
                    } else {
                        self.install(doc, ctx);
                    }
                }
                Event::Error(error, log) => {
                    self.compile_log = log;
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
                    let old = self.renderer.previous.remove(&img.page);
                    self.renderer.nearby.insert(
                        img.page,
                        img.result
                            .ok()
                            .map(|image| PageImage::update(ctx, old, image)),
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
                        // The final delta was computed from the untouched CPU proof.
                        self.prior_image = None;
                        self.live_image = None;
                        if !displayed {
                            self.renderer.prior = self.remember(&img.doc, img.page);
                        }
                        let old = self
                            .renderer
                            .nearby
                            .remove(&img.page)
                            .flatten()
                            .or(self.renderer.previous.remove(&img.page));
                        let image = PageImage::update(ctx, old, image);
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
    // Let TeX supply the first changed frame. Retain the existing word
    // preview for slow starts or if the layout check declines the paragraph.
    pub fn wait_for_paragraph(&self, ctx: &Gui) -> bool {
        if let Some(at) = self.prior_image.as_ref().and_then(|p| p.2.hold) {
            let left = std::time::Duration::from_millis(320).saturating_sub(at.elapsed());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return true;
            }
        }
        self.paragraph_pending(ctx)
    }
    fn paragraph_pending(&self, ctx: &Gui) -> bool {
        if let Some(at) = self.live.as_ref().and_then(|live| live.submitted) {
            let left = std::time::Duration::from_millis(32).saturating_sub(at.elapsed());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return true;
            }
        }
        false
    }
    pub(super) fn cancel_picture(&mut self) {
        self.renderer.han = None;
        self.renderer.restore = None;
        if self.renderer.picture.take().is_some() {
            self.prior_image = None;
            self.live_image = None;
        }
    }
    fn patch(&self, frame: live::Frame) -> Option<super::ParagraphImage> {
        let page = self.edition.as_ref()?.pages.get(self.page)?;
        Some((
            frame.old,
            frame.new,
            Patch::prepare(self.texture.as_ref(), self.proof.as_ref(), page.size, frame)?,
        ))
    }

    pub(super) fn poll_live(&mut self, ctx: &Gui) {
        if self.prior_image.is_some()
            && self.renderer.picture.is_none()
            && !self.wait_for_paragraph(ctx)
        {
            self.prior_image = None;
        }
        if self.inline.is_some() || self.block.is_some() || self.conflict {
            self.live_image = None;
            self.prior_image = None;
            return;
        }
        self.poll_han();
        if self.pending
            && self.dirty()
            && !self.reviewing
            && self.raster_ready
            && let Some(rx) = &self.renderer.restore
            && let Ok(frame) = rx.try_recv()
        {
            self.renderer.restore = None;
            self.live_image = self.patch(frame);
            if self.live_image.is_some() {
                self.status = "已恢复上次预览，正在更新全篇".into();
            }
        }
        if self.pending
            && !self.dirty()
            && !self.reviewing
            && let Some(picture) = &mut self.renderer.picture
            && let Ok((latest, frame)) = picture.frames.try_recv()
        {
            picture.shown = Some(latest);
            self.live_image = self.patch(frame);
        }
        // An edit can arrive just after the page is shown, before its ink
        // has been inspected. Submit only the latest draft, once, on repaint.
        if self.renderer.retry_after_inspection
            && self
                .edition
                .as_ref()
                .is_some_and(|d| d.pages[self.page].paint.get().is_some())
        {
            self.renderer.retry_after_inspection = false;
            if self.pending && self.live_texts.get(&self.file) == Some(&self.draft) {
                self.live_texts.remove(&self.file);
                self.send_live(&self.file.clone(), &self.draft.clone());
            }
        }
        if let Some(live) = &self.live {
            while let Ok((id, frame)) = live.frames.try_recv() {
                if id == live.serial
                    && self.pending
                    && self.live_base()
                    && self
                        .edition
                        .as_ref()
                        .and_then(|d| d.pages[self.page].paint.get())
                        .is_some_and(|paint| {
                            if frame.backed {
                                return frame.old == frame.new && paint.over_image(frame.old);
                            }
                            frame
                                .regions(frame.old)
                                .chain(frame.regions(frame.new))
                                .all(|r| paint.allows_verified(r, &frame.verified_rules))
                        })
                {
                    self.live_image = self.patch(frame);
                    if self.live_image.is_some() {
                        // A verified paragraph takes precedence over a pending
                        // glyph substitution. Stop any remaining raster work.
                        self.renderer.han = None;
                        self.status = "段落已排版，正在更新全篇".into();
                    }
                }
            }
        }
    }

    // Only a page submitted for drawing may survive the next keystroke.
    // A newer draft can arrive between any two ticks without a draw.
    pub fn present_preview(&mut self, ctx: &Gui) {
        if self.pending
            && self.raster_ready
            && self.inline.is_none()
            && self.block.is_none()
            && !self.conflict
            && self.live_image.is_none()
            && self.renderer.restore.is_none()
            && self.renderer.picture.is_none()
            && !self.reviewing
            && (self
                .prior_image
                .as_ref()
                .is_some_and(|p| p.2.hold.is_some())
                || !self.paragraph_pending(ctx))
            && self.live_texts.get(&self.file) == Some(&self.draft)
            && let (Some(live), Some(doc), Some(proof)) =
                (&mut self.live, &self.edition, &self.proof)
            && let Some(image) = live.article(
                ctx,
                &self.root,
                &self.main,
                doc,
                self.page,
                (&self.file, &self.draft),
            )
            && image.size == proof.size
        {
            self.live_image = picture_patch(proof, &image, doc.pages[self.page].size)
                .and_then(|frame| self.patch(frame));
            if let Some((_, _, patch)) = &mut self.live_image {
                patch.hold = Some(std::time::Instant::now());
                self.status = "当前页已排版，正在更新全篇".into();
            }
        }
        // A file can still change between poll_live and this paint.
        if let Some(picture) = &mut self.renderer.picture
            && let Some(latest) = &picture.shown
            && self.live_image.as_ref().is_some_and(|v| !v.2.presented())
            && !self
                .edition
                .as_ref()
                .is_some_and(|doc| latest.picture_current(&self.root, &doc.inputs))
        {
            picture.shown = None;
            self.live_image = None;
            return;
        }
        if let Some((_, _, patch)) = self.live_image.as_mut() {
            self.prior_image = None;
            patch.present();
        }
    }
    pub(super) fn clear_preview(&mut self) {
        self.renderer.picture = None;
        self.renderer.restore = None;
        self.renderer.han = None;
        self.renderer.retry_after_inspection = false;
        self.live_image = None;
        self.prior_image = None;
        self.echo = None;
        if let Some(live) = &mut self.live {
            live.serial += 1;
            live.submitted = None;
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

    pub fn previous_texture(&self, page: usize) -> Option<egui::TextureId> {
        self.renderer.previous.get(&page).map(|p| p.texture.id())
    }

    pub fn prefetch_pages(&mut self, doc: &Arc<Edition>, visible: Range<usize>) {
        let nearby = visible.start.saturating_sub(1)..(visible.end + 1).min(doc.pages.len());
        self.renderer
            .previous
            .retain(|page, _| nearby.contains(page));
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
                    base: self.renderer.base(page),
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
        self.clear_preview();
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
            } else {
                self.texture = None;
                self.raster(doc);
            }
        }
    }
    fn raster(&mut self, doc: Arc<Edition>) {
        self.raster_gen += 1;
        let generation = self.raster_gen;
        let revision = self.worker.revision();
        self.raster_ready = false;
        self.rendering = Some(doc.clone());
        let page = self.page.min(doc.pages.len() - 1);
        let _ = self.renderer.requests.send(PageRequest {
            revision,
            generation: Some(generation),
            page,
            base: self.renderer.base(page),
            doc,
            editing_on_page: self.block.is_some()
                || self.inline.as_ref().is_some_and(|e| !e.docked),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, ColorImage};

    #[test]
    fn sparse_texture_writes_reconstruct_every_pixel() {
        let base = Arc::new(ColorImage::filled([377, 373], Color32::WHITE));
        let mut seed = 314159_u32;
        for n in [0, 1, 2, 3, 6, 10, 25, 80, 200] {
            for _ in 0..10 {
                let mut page = (*base).clone();
                for _ in 0..n {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    let at = seed as usize % page.pixels.len();
                    page.pixels[at] = Color32::BLACK;
                }
                let update = Prepared::new(Arc::downgrade(&base), page);
                if let Some(patches) = update.patches {
                    let mut copy = (*base).clone();
                    for ([l, t], patch) in patches {
                        for y in 0..patch.height() {
                            for x in 0..patch.width() {
                                copy[(l + x, t + y)] = patch[(x, y)];
                            }
                        }
                    }
                    assert_eq!(copy, update.image);
                } else {
                    assert!(n > 6);
                }
            }
        }
    }

    #[test]
    fn never_apply_a_patch_to_a_different_base() {
        let ctx = Gui::default();
        let solid = |color| ColorImage::filled([512, 512], color);
        let base = Arc::new(solid(Color32::WHITE));
        let wrong = PageImage::update(
            &ctx,
            None,
            Prepared::new(Weak::new(), solid(Color32::BLACK)),
        );
        let id = wrong.texture.id();
        let mut page = (*base).clone();
        page[(511, 511)] = Color32::RED;
        let update = Prepared::new(Arc::downgrade(&base), page.clone());
        assert_eq!(update.patches.as_ref().unwrap().len(), 1);
        let shown = PageImage::update(&ctx, Some(wrong), update);
        assert_ne!(id, shown.texture.id());
        assert_eq!(*shown.pixels, page);
        let resized = ColorImage::filled([256, 1024], Color32::WHITE);
        assert!(
            Prepared::new(Arc::downgrade(&base), resized)
                .patches
                .is_none()
        );
        assert!(
            Prepared::new(Arc::downgrade(&base), solid(Color32::BLACK))
                .patches
                .is_none()
        );
    }
}
