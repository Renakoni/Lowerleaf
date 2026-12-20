mod han;
mod packed;
mod patch;
use super::Editor;
use crate::i18n::{self, Text};
use crate::{
    project,
    typeset::{Edition, Event, live, mapping},
};
use anyhow::Result;
use eframe::egui::{self, Context as Gui};
pub(crate) use patch::Patch;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    path::Path,
    sync::{Arc, Weak, atomic::AtomicBool, mpsc},
    thread,
};

#[derive(Clone)]
struct PageRequest {
    revision: u64,
    generation: Option<u64>,
    page: usize,
    doc: Arc<Edition>,
    packed: Option<Arc<packed::PackedPages>>,
    editing_on_page: bool,
    base: Weak<egui::ColorImage>,
}

impl PageRequest {
    fn is_for(&self, doc: &Arc<Edition>, page: usize) -> bool {
        self.page == page && Arc::ptr_eq(&self.doc, doc)
    }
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

// The active viewport stays pinned. Keep recently evicted pages from this
// edition, including their exact proof pixels, for a turn back or a jump home.
#[derive(Default)]
struct RecentPages {
    images: VecDeque<(usize, PageImage)>,
    packed: Arc<packed::PackedPages>,
}

impl RecentPages {
    fn get(&self, page: usize) -> Option<&PageImage> {
        self.images.iter().find(|(n, _)| *n == page).map(|(_, p)| p)
    }

    fn take(&mut self, page: usize) -> Option<PageImage> {
        let index = self.images.iter().position(|(n, _)| *n == page)?;
        self.images.remove(index).map(|(_, image)| image)
    }

    fn keep(
        &mut self,
        page: usize,
        image: PageImage,
        pack: Option<&mpsc::SyncSender<packed::Pack>>,
    ) {
        // Budget the CPU copy. The renderer also owns a same-size texture.
        // Without memory information reserve the equivalent of two full-size pages.
        let budget = crate::platform::available_memory()
            .map_or(2 * Edition::RASTER_EDGE.pow(2) * 4, |free| {
                (free / 32) as usize
            });
        let reserve = if pack.is_some() { budget / 4 } else { 0 };
        self.images.push_back((page, image));
        let mut bytes = 0;
        let mut remove = 0;
        for (i, (_, image)) in self.images.iter().enumerate().rev() {
            bytes += image.pixels.pixels.len() * 4;
            if bytes > budget - reserve {
                remove = i + 1;
                break;
            }
        }
        for (page, image) in self.images.drain(..remove) {
            if let Some(pack) = pack {
                let _ = pack.try_send(packed::Pack {
                    store: self.packed.clone(),
                    page,
                    pixels: image.pixels,
                    budget: reserve,
                });
            }
        }
    }
}

struct Picture {
    frames: mpsc::Receiver<(Arc<project::Inputs>, live::Frame)>,
    shown: Option<Arc<project::Inputs>>,
}

// A disposable proof has no editing or export state. Extend the viewport
// one verified page at a time.
struct Opening {
    sizes: Vec<[f32; 2]>,
    visible: Range<usize>,
    trail: RecentPages,
    proof_key: Option<[u8; 32]>,
    request: mpsc::Sender<(usize, usize)>,
    reply: mpsc::Receiver<(usize, Option<crate::typeset::PageSpan>)>,
    missing: HashSet<usize>,
    busy: bool,
    complete: bool,
    stop: Arc<AtomicBool>,
}

impl Opening {
    fn new(
        size: [f32; 2],
        read: crate::typeset::ReadPage,
        proof_key: Option<[u8; 32]>,
        ctx: Gui,
    ) -> Self {
        let (request, pages) = mpsc::channel();
        let (send, reply) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        thread::spawn(move || {
            for (first, page) in pages {
                let result = read(first, page, &cancelled);
                if send.send((page, result.ok())).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self {
            sizes: vec![size],
            visible: 0..0,
            trail: RecentPages::default(),
            proof_key,
            request,
            reply,
            missing: HashSet::new(),
            busy: false,
            complete: false,
            stop,
        }
    }
}
impl Drop for Opening {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

// Display only. Keep the viewport until the new proof reaches it, without
// keeping the reader, the exportable document or a raster patch base.
struct HeldOpening {
    sizes: Vec<[f32; 2]>,
    pages: HashMap<usize, egui::TextureHandle>,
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
    opening: Option<Opening>,
    held: Option<HeldOpening>,
    prior: Option<PriorPage>,
    han: Option<han::Pending>,
    caption: crate::typeset::caption::Warm,
    standby: Option<Arc<crate::typeset::standby::Warm>>,
    #[cfg(windows)]
    reading: bool,
    restore: Option<mpsc::Receiver<live::Frame>>,
    pub(super) repaint: Gui,
    nearby: HashMap<usize, Option<PageImage>>,
    recent: RecentPages,
    pack: mpsc::SyncSender<packed::Pack>,
    previous: HashMap<usize, PageImage>,
    // The original request id and the most recent turn waiting for it.
    drawing: Option<(u64, PageRequest)>,
    prefetching: Option<PageRequest>,
    ahead: Option<Raster>,
    turn: isize,
    retry_after_inspection: bool,
    picture: Option<Picture>,
    inspect: mpsc::Sender<(Arc<Edition>, usize)>,
    requests: mpsc::Sender<PageRequest>,
    prefetch: mpsc::Sender<PageRequest>,
    results: mpsc::Receiver<Raster>,
}

impl PageRenderer {
    fn recall(&mut self, doc: &Arc<Edition>, page: usize) {
        if let Some(image) = self.recent.take(page) {
            // A verified opening can donate uninspected pages.
            if doc.pages[page].paint.get().is_none() {
                let _ = self.inspect.send((doc.clone(), page));
            }
            self.nearby.insert(page, Some(image));
        }
    }

    fn base(&self, page: usize) -> Weak<egui::ColorImage> {
        self.nearby
            .get(&page)
            .and_then(Option::as_ref)
            .or_else(|| self.previous.get(&page))
            .map(|p| Arc::downgrade(&p.pixels))
            .unwrap_or_default()
    }

    pub(super) fn clear(&mut self) {
        self.standby = None;
        #[cfg(windows)]
        {
            self.reading = false;
        }
        self.held = None;
        self.nearby.clear();
        self.drawing = None;
        self.recent = RecentPages::default();
        self.turn = 0;
        self.previous.clear();
        self.prior = None;
        self.restore = None;
        self.han = None;
    }

    pub(super) fn start(ctx: &Gui) -> Self {
        let (raster_tx, raster_rx) = mpsc::channel();
        let (inspect_page, pending_inspections) = mpsc::channel::<(Arc<Edition>, usize)>();
        let repaint = ctx.clone();
        thread::spawn(move || {
            while let Ok((doc, page)) = pending_inspections.recv() {
                doc.inspect_paint(page);
                doc.links();
                doc.prepare_excerpts(page, &repaint);
                repaint.request_repaint();
            }
        });
        // A slow figure being prefetched must not block an explicit jump.
        // Keep at most one prefetch in flight and join it on a turn to that page.
        let start = || {
            let (send, requests) = mpsc::channel::<PageRequest>();
            let display = ctx.clone();
            let inspect_page = inspect_page.clone();
            let raster_tx = raster_tx.clone();
            thread::spawn(move || {
                #[cfg(windows)]
                let mut reader = None;
                loop {
                    #[cfg(windows)]
                    let next = if reader.is_some() {
                        requests
                            .recv_timeout(std::time::Duration::from_secs(3))
                            .ok()
                            .or_else(|| {
                                reader = None;
                                requests.recv().ok()
                            })
                    } else {
                        requests.recv().ok()
                    };
                    #[cfg(not(windows))]
                    let next = requests.recv().ok();
                    let Some(first) = next else { break };
                    // Discard queued turns that are already off screen.
                    let PageRequest {
                        revision,
                        generation,
                        page,
                        doc,
                        editing_on_page,
                        base,
                        packed,
                    } = requests.try_iter().last().unwrap_or(first);
                    let result = if let Some(image) = packed.and_then(|p| p.take(page)) {
                        Ok(image)
                    } else {
                        #[cfg(windows)]
                        {
                            crate::typeset::PageReader::draw(&mut reader, &doc, page)
                        }
                        #[cfg(not(windows))]
                        {
                            doc.raster(page, &AtomicBool::new(false))
                        }
                    };
                    // An open field keeps its current proof while the replacement is checked.
                    // Ordinary reading and page turns can display their raster immediately.
                    if result.is_ok() && editing_on_page {
                        doc.inspect_paint(page);
                    }
                    if result.is_ok()
                        && (doc.pages[page].paint.get().is_none()
                            || doc.links.get().is_none()
                            || !doc.review_marks.is_empty())
                    {
                        let _ = inspect_page.send((doc.clone(), page));
                    }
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
                }
            });
            send
        };
        Self {
            opening: None,
            held: None,
            nearby: HashMap::new(),
            recent: RecentPages::default(),
            pack: packed::start(),
            previous: HashMap::new(),
            drawing: None,
            prefetching: None,
            ahead: None,
            turn: 0,
            retry_after_inspection: false,
            picture: None,
            prior: None,
            restore: None,
            han: None,
            caption: Default::default(),
            standby: None,
            #[cfg(windows)]
            reading: false,
            repaint: ctx.clone(),
            requests: start(),
            prefetch: start(),
            inspect: inspect_page,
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
    let delta = super::patches::bounds(old, new)?;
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
        image: new.region(&area, None).into(),
        band: None,
        surface: live::Surface::Overlay,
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
        let next = doc.inputs.texts.get(&self.file)?;
        if self.reviewing
            || page != self.page
            || old.reads_file_details
            || !old.same_environment(doc)
            || old.auxiliary.is_none()
            || old.auxiliary != doc.auxiliary
            || old.pages.get(page)?.size != doc.pages.get(page)?.size
            || !project::is_tex(&self.file)
            || next == text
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
            || !old.inputs.matches_edit(&doc.inputs, &self.file, next)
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
        if !self.automatic() || !project::is_tex(file) || self.external_pending() {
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
        if visible && restore.is_none() && self.renderer.han.is_none() {
            self.renderer.han = self.han_edit(file, text);
        }
        // Undo to the displayed edition already has the right pixels.
        let checking = restore.is_some() || (visible && self.renderer.han.is_some());
        if checking
            && self
                .edition
                .as_ref()
                .and_then(|doc| doc.inputs.texts.get(file))
                .is_some_and(|s| s == text)
        {
            self.live_image = None;
            self.prior_image = None;
        } else if checking {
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
                live.edit(file, None);
                self.live_texts.insert(file.into(), text.into());
            }
            self.renderer.retry_after_inspection = false;
            self.renderer.restore = Some(rx);
            return;
        }
        let Some(live) = self.session.live.as_mut() else {
            self.session.live_image = None;
            return;
        };
        self.session.renderer.retry_after_inspection = false;
        let target = self
            .session
            .edition
            .as_ref()
            .filter(|_| visible)
            .and_then(|doc| {
                if doc.pages.get(self.session.page)?.paint.get().is_none() {
                    self.session.renderer.retry_after_inspection = true;
                    return None;
                }
                live::target(
                    doc,
                    file,
                    (text, self.session.live_texts.get(file).map(String::as_str)),
                    self.session.page,
                    self.session.proof.as_ref()?,
                    [1, 2].map(|offset| {
                        self.session
                            .renderer
                            .nearby
                            .get(&(self.session.page + offset))
                            .and_then(Option::as_ref)
                            .map(|p| p.pixels.clone())
                    }),
                    live,
                )
            });
        // A deferred native pass cannot replace the rejected paragraph
        // until save. Restore the proof now, keeping any saved page.
        if target.is_none()
            && let Some(pending) = &self.session.renderer.han
            && pending.deferred()
            && let Some((_, _, patch)) = &self.session.prior_image
            && !patch.saved
        {
            self.session.prior_image = None;
        }
        // Undo on this page need not wait for a pending native pass just
        // because an edit elsewhere in the same file is still unsaved.
        if checking
            && target.is_none()
            && live.submitted.is_some()
            && let Some(doc) = &self.session.edition
            && let Some(span) = doc.page_source(self.session.page, file)
            && let Some(before) = doc.inputs.texts.get(file)
            && let original = &before[span]
            && !original.is_empty()
            && text.contains(original)
            && before.find(original) == before.rfind(original)
        {
            self.session.prior_image = None;
        }
        if !checking {
            let held = self.session.prior_image.take();
            let mut last = self
                .session
                .live_image
                .take()
                .or_else(|| held.filter(|v| v.2.hold.is_some()));
            if let Some((_, _, patch)) = &mut last
                && patch.hold.is_some()
            {
                patch.hold = Some(std::time::Instant::now());
            }
            self.session.prior_image = last.filter(|(old, _, patch)| {
                if patch.hold.is_some() {
                    return visible
                        && self.session.raster_ready
                        && !self.reviewing
                        && self.session.edition.as_ref().is_some_and(|doc| {
                            live.can_repage(&self.session.main, doc, (file, text))
                        });
                }
                target.as_ref().is_some_and(|t| t.covers(*old))
            });
        }
        live.edit(file, target);
        self.session.live_texts.insert(file.into(), text.into());
    }
    fn install(&mut self, doc: Arc<Edition>, ctx: &Gui) {
        if self.block.is_some() && self.session.page >= doc.pages.len() {
            self.deferred = Some(doc);
            return;
        }
        self.attach_live(&doc, ctx);
        if self.edition.is_none() {
            self.page = self.reading_page.min(doc.pages.len() - 1);
            // Only a verified cache can share pixels with the final PDF.
            // Layout, source coordinates and export always use the new edition.
            if let Some(key) = doc.proof_key
                && self.rendering.is_none()
                && self.renderer.previous.contains_key(&self.page)
                && let Some(book) = &mut self.renderer.opening
                && book.proof_key == Some(key)
                && book.sizes.len() <= doc.pages.len()
                && book.sizes.iter().zip(&doc.pages).all(|(s, p)| *s == p.size)
            {
                let recent = std::mem::take(&mut book.trail);
                let images = std::mem::take(&mut self.renderer.previous);
                self.display(doc.clone());
                self.renderer.recent = recent;
                let _ = self.renderer.inspect.send((doc.clone(), self.page));
                for (page, image) in images {
                    if page != self.page {
                        let _ = self.renderer.inspect.send((doc.clone(), page));
                    }
                    self.renderer.nearby.insert(page, Some(image));
                }
                self.load_page();
                return;
            }
        }
        self.raster(doc);
    }
    fn start_live(&mut self, inputs: &project::Inputs, ctx: &Gui, doc: Option<&Edition>) {
        if self.automatic() && !self.reviewing && !self.live_attempted {
            self.live = live::Live::start(&self.root, &self.main, inputs, ctx.clone(), doc);
            self.live_attempted =
                !cfg!(target_os = "linux") || self.live.is_some() || doc.is_some();
            if self.live.is_some() {
                self.live_texts = inputs.texts.clone();
            }
        }
    }
    fn attach_live(&mut self, doc: &Arc<Edition>, ctx: &Gui) {
        self.start_live(&doc.inputs, ctx, Some(doc));
        if let Some(live) = &mut self.session.live {
            live.match_fonts(doc, &self.root, &self.session.main, ctx);
        }
    }

    fn prepare_standby(&mut self, doc: &Arc<Edition>) {
        #[cfg(windows)]
        {
            self.renderer.reading = false;
        }
        self.session.renderer.standby = if self.automatic() && !doc.provisional {
            let idle = !self.pending && self.live.as_ref().is_none_or(|l| !l.has_page_worker());
            self.renderer
                .standby
                .as_ref()
                .filter(|_| idle)
                .and_then(|w| w.follow(doc, &self.file))
                .or_else(|| {
                    #[cfg(windows)]
                    if idle && self.live.is_some() && !self.reviewing && self.worker.can_read(doc) {
                        self.renderer.reading = true;
                        return None;
                    }
                    crate::typeset::standby::Warm::start(doc, &self.root, &self.main, idle)
                })
        } else {
            None
        };
    }

    // Switching review mode may keep the exact proof. The new mode
    // still needs its own preview path without waiting for a rebuild.
    pub(super) fn resume_preview(&mut self) {
        if let Some(doc) = self.edition.clone() {
            self.attach_live(&doc, &self.renderer.repaint.clone());
            self.prepare_standby(&doc);
            self.warm_focus();
        }
    }

    fn display(&mut self, doc: Arc<Edition>) {
        self.first_page = None;
        self.renderer.opening = None;
        self.renderer.held = None;
        self.renderer.recent = RecentPages::default();
        self.pending = doc.provisional
            || self.dirty()
            || doc.inputs.texts.get(&self.file) != Some(&self.base)
            || self
                .inputs
                .as_deref()
                .is_some_and(|inputs| inputs != &*doc.inputs);
        // Keep adjacent pages visible during rasterization, without using old
        // pixels for hit testing or editing the new edition.
        for (page, image) in self.session.renderer.nearby.drain() {
            if let Some(image) = image
                && page != self.session.page
            {
                self.session.renderer.previous.insert(page, image);
            }
        }
        self.prepare_standby(&doc);
        self.paper_selection = None;
        self.status = if doc.provisional {
            Text::FirstPass.get()
        } else {
            Text::Typeset.get()
        }
        .into();
        self.edition = Some(doc);
        self.warm_focus();
        self.cancel_picture();
        self.prior_image = None;
        if !self.pending {
            self.echo = None;
            self.live_image = None;
        }
        self.error = None;
    }
    pub(super) fn warm_focus(&self) {
        if self.pending || !self.automatic() {
            return;
        }
        if let Some(warm) = &self.renderer.standby {
            warm.focus(&self.file, self.page);
        }
        if !self.reviewing
            && let Some(doc) = &self.edition
        {
            #[cfg(windows)]
            if self.renderer.reading {
                self.worker.reading(doc, &self.main, &self.file, self.page);
            }
            self.renderer.caption.focus(doc, &self.main, self.page);
        }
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
                Event::Observed(inputs) => self.observed(inputs),
                Event::Typst(update) => self.update_typst(ctx, update),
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
                        self.session.inputs = Some(inputs);
                        continue;
                    }
                    // Two exports of the same file can arrive before a full
                    // build completes. Keep only ink actually drawn on this
                    // page, until the next proof replaces it in the same paint.
                    let held = picture.as_ref().and_then(|next| {
                        self.renderer.picture.as_ref()?;
                        let file = inputs.replaced_picture(&next.base)?;
                        if self.session.inputs.as_ref()?.replaced_picture(&next.base) != Some(file)
                        {
                            return None;
                        }
                        self.session
                            .live_image
                            .take()
                            .filter(|v| v.2.presented())
                            .or_else(|| self.prior_image.take())
                    });
                    // Input may have resumed since this save. Its notification
                    // acknowledges the disk base, not the newer editor text.
                    let saved = inputs.texts.get(&self.file) == Some(&self.base);
                    let own_save = saved
                        && self.edition.as_ref().is_some_and(|doc| {
                            doc.inputs.matches_edit(&inputs, &self.file, &self.base)
                        });
                    if !own_save {
                        if self.session.live_image.is_some() || self.prior_image.is_some() {
                            self.clear_preview();
                        }
                        self.cancel_picture();
                    }
                    if self.renderer.held.is_none()
                        || !saved
                        || !self
                            .inputs
                            .as_ref()
                            .is_some_and(|old| old.matches_edit(&inputs, &self.file, &self.base))
                    {
                        self.clear_opening();
                    }
                    if !self.compilation.comparing
                        && self.file != self.main
                        && !inputs.texts.contains_key(&self.file)
                    {
                        if self.dirty() || self.block.is_some() || self.inline.is_some() {
                            self.conflict = true;
                            self.changed = None;
                        } else if let Err(err) = self.switch(&self.session.main.clone()) {
                            self.status = err.to_string();
                        }
                    }
                    self.deferred = None;
                    self.rendering = None;
                    let dependencies_changed = self
                        .session
                        .inputs
                        .as_ref()
                        .is_some_and(|old| !old.same_dependencies(&inputs));
                    if self.renderer.prior.is_some()
                        && let Some(old) = &self.session.inputs
                        && (old.dirs != inputs.dirs
                            || dependencies_changed
                            || old
                                .texts
                                .iter()
                                .any(|(p, s)| p != &self.file && inputs.texts.get(p) != Some(s)))
                    {
                        self.renderer.prior = None;
                        self.clear_preview();
                    }
                    if let Some(old) = &self.session.inputs
                        && (dependencies_changed
                            || old.driver(&self.session.main) != inputs.driver(&self.session.main)
                            || old.texts[&self.session.main]
                                .split("\\begin{document}")
                                .next()
                                != inputs.texts[&self.session.main]
                                    .split("\\begin{document}")
                                    .next())
                    {
                        if picture.is_none() || self.session.live.is_none() {
                            self.session.live = None;
                            self.session.live_attempted = false;
                        }
                        // A preamble edit invalidates the previous live session.
                        // The saved native job already has the new preamble.
                        self.reset_preview(
                            own_save
                                && old.driver(&self.session.main)
                                    == inputs.driver(&self.session.main),
                        );
                    }
                    if !self.reviewing {
                        self.renderer
                            .caption
                            .prepare(&inputs, &self.session.main, false);
                    }
                    // A stock worker only needs a fixed profile. Warm its fonts during
                    // the initial full build, without loading a second copy of the project.
                    if !self.live_attempted {
                        self.start_live(&inputs, ctx, None);
                    }
                    if self.live.is_some() {
                        for (file, text) in &inputs.texts {
                            if file != &self.file || !self.dirty() {
                                self.send_live(file, text);
                            }
                        }
                    }
                    if self.automatic()
                        && let Some(change) = picture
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
                Event::FirstPage(cover) => {
                    if self.edition.is_none() && !self.dirty() && !self.conflict {
                        self.stop_opening();
                        let (image, size) = cover.page;
                        self.renderer.opening = cover
                            .read
                            .map(|read| Opening::new(size, read, cover.proof_key, ctx.clone()));
                        self.first_page_size = size.into();
                        let page = PageImage::update(ctx, None, Prepared::new(Weak::new(), image));
                        self.first_page = Some(page.texture.clone());
                        if cover.proof_key.is_some() {
                            self.renderer.previous.insert(0, page);
                        }
                    }
                }
                Event::Provisional(doc) => {
                    // A final proof, a new edit or an error may have arrived
                    // during indexing. Never replace one with an earlier pass.
                    if self.pending
                        && self.automatic()
                        && !self.reviewing
                        && self.edition.is_none()
                        && self.rendering.is_none()
                        && !self.dirty()
                        && !self.conflict
                        && self.error.is_none()
                        && self
                            .inputs
                            .as_ref()
                            .is_some_and(|p| Arc::ptr_eq(p, &doc.inputs))
                    {
                        self.install(doc, ctx);
                    }
                }
                Event::Page(page, cover) => {
                    let (image, size) = cover.page;
                    if self.page == page
                        && self.pending
                        && self.raster_ready
                        && !self.dirty()
                        && !self.conflict
                        && self.inline.is_none()
                        && self.block.is_none()
                        && self.live_image.is_none()
                        && let (Some(doc), Some(old)) = (&self.edition, &self.proof)
                        && doc.pages.get(page).is_some_and(|p| p.size == size)
                        && old.size == image.size
                        && let Some(frame) = picture_patch(old, &image, size)
                    {
                        self.show_page_preview(&frame, true);
                    }
                }
                Event::Built(doc, log) => {
                    self.requested = false;
                    self.compilation
                        .record(&self.session.main, doc.sources().cloned().collect());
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
                    self.requested = false;
                    self.typst.loading = None;
                    self.typst.in_flight = None;
                    self.typst.discard_preview();
                    self.compile_log = log;
                    self.clear_opening();
                    self.next_caret = None;
                    self.deferred = None;
                    self.clear_preview();
                    self.pending = false;
                    self.error = Some(error);
                    self.status = if self.pages() > 0 {
                        Text::KeepingPage.get()
                    } else {
                        Text::PreviewFailed.get()
                    }
                    .into();
                    if self.texture.is_none() {
                        // A first-pass raster may still be in flight. It
                        // cannot clear an error from the subsequent pass.
                        self.raster_gen += 1;
                        self.rendering = None;
                        self.load_page();
                    }
                }
            }
        }
    }
    pub(super) fn poll_pages(&mut self, ctx: &Gui) {
        loop {
            // A continuation can finish before the first page of a new
            // edition. Keep it off the previous edition's texture map.
            let s = &mut self.session;
            let ahead = s.renderer.ahead.take_if(|img| {
                s.rendering
                    .as_ref()
                    .is_none_or(|d| !Arc::ptr_eq(d, &img.doc))
            });
            let Some(img) = ahead.or_else(|| s.renderer.results.try_recv().ok()) else {
                break;
            };
            let displayed = self
                .edition
                .as_ref()
                .is_some_and(|d| Arc::ptr_eq(d, &img.doc));
            if !displayed
                && img.generation.is_none()
                && self
                    .rendering
                    .as_ref()
                    .is_some_and(|d| Arc::ptr_eq(d, &img.doc))
            {
                self.renderer.ahead = Some(img);
                continue;
            }
            // The user may have turned away and returned before the
            // result arrived. An older draw cannot retire a newer one.
            let generation = match img.generation {
                Some(sent) => self
                    .renderer
                    .drawing
                    .take_if(|(id, _)| *id == sent)
                    .map_or(Some(sent), |(_, request)| request.generation),
                None => self.renderer.prefetching.take().and_then(|r| r.generation),
            };
            if generation != Some(self.raster_gen) {
                if displayed
                    && !self.renderer.nearby.contains_key(&img.page)
                    && self.renderer.recent.get(img.page).is_none()
                {
                    let old = self.renderer.previous.remove(&img.page);
                    self.renderer.nearby.insert(
                        img.page,
                        img.result
                            .ok()
                            .map(|image| PageImage::update(ctx, old, image)),
                    );
                }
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
                            if let Some(at) = block.anchor_in(
                                &img.doc,
                                self.session.page,
                                &self.file,
                                &self.draft,
                            ) && img.doc.pages[self.session.page].allows_block(at)
                            {
                                block.anchor = at;
                            } else {
                                self.deferred = Some(img.doc);
                                self.raster_ready = true;
                                continue;
                            }
                        }
                        if let Some(edit) = &mut self.inline {
                            let Some(words) = edit.updated_words(
                                &img.doc,
                                self.session.page,
                                &self.file,
                                &self.draft,
                            ) else {
                                self.deferred = Some(img.doc);
                                self.status = Text::FinishLine.get().into();
                                continue;
                            };
                            edit.docked |= img.doc.pages[self.session.page]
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
                        if self.page != img.page
                            && self.edition.as_ref().is_some_and(|d| d.provisional)
                        {
                            self.reading_page = img.page;
                            self.highlight = None;
                            self.scroll_to_page = true;
                        }
                        self.page = img.page;
                        self.reading_page = self.reading_page.min(img.doc.pages.len() - 1);
                        self.proof = Some(image.pixels.clone());
                        self.texture = Some(image.texture.clone());
                        if !displayed {
                            self.display(img.doc.clone());
                        }
                        self.renderer.nearby.insert(img.page, Some(image));
                    }
                    Err(e) => {
                        self.clear_opening();
                        self.error = Some(i18n::page_failed(self.page + 1, e));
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
        // Replace the held viewport together. The user may also have
        // scrolled away while the replacement was being prepared.
        if let Some(held) = &self.renderer.held
            && self.opening_texture(self.reading_page).is_some()
            && (!held.pages.contains_key(&self.reading_page)
                || held
                    .pages
                    .keys()
                    .all(|&n| self.opening_texture(n).is_some()))
        {
            self.renderer.held = None;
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
        // A saved native page can stay on screen while its successor is
        // pending. Do not flash the original proof at every autosave.
        if self.renderer.han.is_some() && self.prior_image.as_ref().is_some_and(|p| p.2.saved) {
            return true;
        }
        if let Some(at) = self.prior_image.as_ref().and_then(|p| p.2.hold) {
            let left = std::time::Duration::from_millis(320).saturating_sub(at.elapsed());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return true;
            }
        }
        self.paragraph_pending(ctx)
    }

    // Revision insets and notes belong to the last mapped PDF. Do not
    // overlay those coordinates on a preview of a different revision.
    pub fn show_review_marks(&self, page: usize) -> bool {
        self.reviewing
            && (page != self.page || (self.live_image.is_none() && self.prior_image.is_none()))
    }

    fn show_page_preview(&mut self, frame: &live::Frame, saved: bool) {
        self.live_image = self.patch(frame);
        if let Some((_, _, patch)) = &mut self.live_image {
            patch.saved = saved;
            self.status = if self.reviewing {
                Text::UpdatingMarks.get()
            } else {
                Text::PreviewingEdits.get()
            }
            .into();
        }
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
    fn patch(&self, frame: &live::Frame) -> Option<super::ParagraphImage> {
        let page = self.edition.as_ref()?.pages.get(self.page)?;
        Some((
            frame.old,
            frame.new,
            Patch::prepare(self.texture.as_ref(), self.proof.as_ref(), page.size, frame)?,
        ))
    }

    pub(super) fn poll_live(&mut self, ctx: &Gui) {
        let external = self.external_pending();
        if external {
            self.renderer.han = None;
            self.echo = None;
        }
        if external || self.inline.is_some() || self.block.is_some() || self.conflict {
            self.live_image = None;
            self.prior_image = None;
            return;
        }
        if self.prior_image.is_some()
            && self.renderer.picture.is_none()
            && !self.wait_for_paragraph(ctx)
        {
            self.prior_image = None;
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
            self.live_image = self.patch(&frame);
            if self.live_image.is_some() {
                self.status = Text::RestoredPreview.get().into();
            }
        }
        if self.pending
            && !self.dirty()
            && !self.reviewing
            && let Some(picture) = &mut self.renderer.picture
            && let Ok((latest, frame)) = picture.frames.try_recv()
        {
            picture.shown = Some(latest);
            self.live_image = self.patch(&frame);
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
                self.session.live_texts.remove(&self.file);
                self.send_live(&self.file.clone(), &self.draft.clone());
            }
        }
        while let Some(frames) = self.session.live.as_mut().and_then(live::Live::next_frame) {
            let mut frames = frames.into_iter();
            if let Some((page, frame)) = frames.next()
                && self.page == page
                && self.pending
                && self.live_base()
                && self
                    .edition
                    .as_ref()
                    .and_then(|d| d.pages[self.page].paint.get())
                    .is_some_and(|paint| {
                        if frame.surface == live::Surface::OverImage {
                            return frame.old == frame.new && paint.over_image(frame.old);
                        }
                        frame
                            .regions(frame.old)
                            .chain(frame.regions(frame.new))
                            .all(|r| paint.allows_verified(r, &frame.verified_rules))
                    })
            {
                let Some(mut image) = self.patch(&frame) else {
                    continue;
                };
                let mut tail = &mut image.2;
                for (page, following) in frames {
                    let Some(Some(next)) = self.renderer.nearby.get(&page) else {
                        break;
                    };
                    let Some(sheet) = self.edition.as_ref().and_then(|d| d.pages.get(page)) else {
                        break;
                    };
                    let Some(patch) = Patch::prepare(
                        Some(&next.texture),
                        Some(&next.pixels),
                        sheet.size,
                        &following,
                    ) else {
                        break;
                    };
                    tail = tail.following.insert(Box::new(patch));
                }
                if let Some(last) = self.session.live_image.take().filter(|p| p.2.presented()) {
                    self.session.prior_image = Some(last);
                }
                self.session.live_image = Some(image);
                // A verified paragraph takes precedence over a pending
                // glyph substitution. Stop any remaining raster work.
                self.session.renderer.han = None;
                self.session.status = Text::ParagraphReady.get().into();
                #[cfg(windows)]
                self.worker.shown();
                #[cfg(windows)]
                if self.changed.is_some()
                    && !self.reviewing
                    && (self.renderer.standby.is_some() || self.renderer.reading)
                    && let Some(doc) = &self.edition
                    && self.worker.prefix(doc, &self.file, &self.draft)
                {
                    // The real first pass now handles this edit.
                    self.renderer.standby = None;
                    self.renderer.reading = false;
                }
            }
        }
        if let Some(live) = &mut self.session.live
            && let Some(need) = &live.waiting
            && self.session.pending
            && let Some(sheet) = self
                .session
                .edition
                .as_ref()
                .and_then(|d| d.pages.get(need.page))
            && (!need.inspect || sheet.paint.get().is_some())
            && let Some(image) = self
                .session
                .renderer
                .nearby
                .get(&need.page)
                .and_then(Option::as_ref)
                .or_else(|| self.session.renderer.recent.get(need.page))
        {
            live.resume(image.pixels.clone());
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
            && let (Some(live), Some(doc), Some(proof)) = (
                &mut self.session.live,
                &self.session.edition,
                &self.session.proof,
            )
            && let Some(image) = live.article(
                ctx,
                &self.root,
                &self.session.main,
                doc,
                self.session.page,
                (&self.file, &self.draft),
            )
            && image.size == proof.size
        {
            self.live_image = picture_patch(proof, &image, doc.pages[self.page].size)
                .and_then(|frame| self.patch(&frame));
            if let Some((_, _, patch)) = &mut self.live_image {
                patch.hold = Some(std::time::Instant::now());
                self.status = Text::PageReady.get().into();
            }
        }
        // A file can still change between poll_live and this paint.
        if let Some(picture) = &mut self.session.renderer.picture
            && let Some(latest) = &picture.shown
            && self
                .session
                .live_image
                .as_ref()
                .is_some_and(|v| !v.2.presented())
            && !self
                .session
                .edition
                .as_ref()
                .is_some_and(|doc| latest.picture_current(&self.root, &doc.inputs))
        {
            picture.shown = None;
            self.session.live_image = None;
            return;
        }
        if let Some((_, _, patch)) = self.session.live_image.as_mut() {
            patch.present(self.session.prior_image.take().map(|v| v.2));
        }
    }
    pub(super) fn clear_preview(&mut self) {
        self.reset_preview(false);
    }

    fn reset_preview(&mut self, keep_native: bool) {
        self.renderer.picture = None;
        self.renderer.restore = None;
        if !keep_native
            || !self
                .renderer
                .han
                .as_ref()
                .is_some_and(|job| job.follows_page())
        {
            self.renderer.han = None;
        }
        self.renderer.retry_after_inspection = false;
        self.live_image = None;
        self.prior_image = None;
        self.echo = None;
        if let Some(live) = &mut self.live {
            live.serial += 1;
            live.waiting = None;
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
        if let Some(held) = &self.renderer.held {
            return held.pages.get(&page).map(|p| p.id());
        }
        self.opening_texture(page)
    }

    fn opening_texture(&self, page: usize) -> Option<egui::TextureId> {
        if page == 0
            && let Some(first) = &self.first_page
        {
            return Some(first.id());
        }
        self.renderer
            .previous
            .get(&page)
            .or_else(|| self.renderer.opening.as_ref()?.trail.get(page))
            .map(|p| p.texture.id())
    }

    pub(super) fn hold_opening(&mut self) {
        if self.renderer.held.is_none()
            && let Some(book) = &mut self.session.renderer.opening
            && book.visible.contains(&self.session.reading_page)
        {
            let mut pages: HashMap<_, _> = self
                .session
                .renderer
                .previous
                .iter()
                .filter(|(n, _)| book.visible.contains(n))
                .map(|(&n, p)| (n, p.texture.clone()))
                .collect();
            if book.visible.contains(&0)
                && let Some(page) = &self.session.first_page
            {
                pages.insert(0, page.clone());
            }
            if pages.contains_key(&self.session.reading_page) {
                self.session.renderer.held = Some(HeldOpening {
                    sizes: std::mem::take(&mut book.sizes),
                    pages,
                });
            }
        }
        self.stop_opening();
    }

    pub(super) fn clear_opening(&mut self) {
        self.renderer.held = None;
        self.stop_opening();
    }

    fn stop_opening(&mut self) {
        self.first_page = None;
        if self.renderer.opening.take().is_some() {
            self.renderer.previous.clear();
        }
    }

    pub fn opening_sizes(&self) -> Option<&[[f32; 2]]> {
        if let Some(doc) = &self.typst.proof {
            return Some(&doc.sizes);
        }
        if let Some(held) = &self.renderer.held {
            return Some(&held.sizes);
        }
        Some(&self.renderer.opening.as_ref()?.sizes)
    }

    pub fn prefetch_opening(&mut self, ctx: &Gui, visible: Range<usize>) {
        let Some(book) = &mut self.session.renderer.opening else {
            return;
        };
        let images = &mut self.session.renderer.previous;
        if let Ok((n, result)) = book.reply.try_recv() {
            book.busy = false;
            if let Some((image, sizes)) = result {
                if n >= book.sizes.len() {
                    book.sizes.extend(sizes);
                }
                images.insert(
                    n,
                    PageImage::update(ctx, None, Prepared::new(Weak::new(), image)),
                );
            } else if n == book.sizes.len() {
                book.complete = true;
            } else {
                // A failed jump says nothing about the pages it skipped.
                book.missing.insert(n);
            }
            ctx.request_repaint();
        }
        if !book.busy
            && !book.complete
            && self.session.renderer.held.is_some()
            && self.session.reading_page >= book.sizes.len()
        {
            if !book.missing.contains(&self.session.reading_page) {
                book.busy = book
                    .request
                    .send((book.sizes.len(), self.session.reading_page))
                    .is_ok();
            }
            return;
        }
        // The previous viewport can be ahead of the new prefix.
        let visible = visible.start.min(book.sizes.len() - 1)..visible.end.min(book.sizes.len());
        book.visible = visible.clone();
        let end = book.sizes.len() + usize::from(!book.complete);
        let nearby = visible.start.saturating_sub(1)..(visible.end + 1).min(end);
        for page in nearby.clone() {
            if let Some(image) = book.trail.take(page) {
                images.insert(page, image);
            }
        }
        for (page, image) in images.extract_if(|page, _| !nearby.contains(page)) {
            book.trail.keep(page, image, None);
        }
        if !book.busy
            && let Some(page) = visible.chain(nearby).find(|&n| {
                n > 0 && n < end && !book.missing.contains(&n) && !images.contains_key(&n)
            })
        {
            book.busy = book.request.send((page, page)).is_ok();
        }
    }

    pub fn prefetch_pages(&mut self, doc: &Arc<Edition>, visible: Range<usize>) {
        // Keep one neighbour on each side. During consecutive turns give
        // the renderer a head start in the direction of travel.
        let before = if self.session.renderer.turn == -1 {
            2
        } else {
            1
        };
        let after = if self.session.renderer.turn == 1 {
            2
        } else {
            1
        };
        let nearby =
            visible.start.saturating_sub(before)..(visible.end + after).min(doc.pages.len());
        self.session
            .renderer
            .previous
            .retain(|page, _| nearby.contains(page));
        for page in nearby.clone() {
            self.session.renderer.recall(doc, page);
        }
        for (page, image) in self
            .session
            .renderer
            .nearby
            .extract_if(|&page, _| page != self.session.page && !nearby.contains(&page))
        {
            if let Some(image) = image {
                self.session
                    .renderer
                    .recent
                    .keep(page, image, Some(&self.session.renderer.pack));
            }
        }
        if self.renderer.prefetching.is_none()
            && let Some(page) = visible
                .clone()
                .chain(visible.end..nearby.end)
                .chain((nearby.start..visible.start).rev())
                .find(|&page| {
                    page != self.page
                        && !self.renderer.nearby.contains_key(&page)
                        && !self
                            .renderer
                            .drawing
                            .as_ref()
                            .is_some_and(|(_, request)| request.is_for(doc, page))
                })
        {
            self.prefetch(doc, page);
        }
    }

    fn prefetch(&mut self, doc: &Arc<Edition>, page: usize) {
        let request = PageRequest {
            revision: self.worker.revision(),
            generation: None,
            page,
            doc: doc.clone(),
            packed: self.packed_pages(doc),
            editing_on_page: false,
            base: self.renderer.base(page),
        };
        if self.renderer.prefetch.send(request.clone()).is_ok() {
            self.renderer.prefetching = Some(request);
        }
    }

    pub fn activate_page(&mut self, page: usize) -> Result<()> {
        if page != self.page {
            anyhow::ensure!(!self.composing, Text::FinishCurrentInput.get());
            self.apply()?;
            if self.block.is_some() {
                self.flush()?;
                self.block = None;
            }
            self.renderer.turn = page as isize - self.page as isize;
            self.page = page;
            self.warm_focus();
            self.load_page();
        }
        Ok(())
    }

    pub fn back_to_reading(&mut self) -> Result<()> {
        if let Some(&(n, [x, y])) = self.paper_back.last()
            && let Some(doc) = &self.edition
        {
            let n = n.min(doc.pages.len() - 1);
            self.apply()?;
            self.reveal_page(n, Some([x, y, x, y]))?;
            self.paper_back.pop();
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
        // Keep a saved native proof across navigation. Its current texture
        // patch, like any per-page suggestion, still belongs to the old page.
        self.reset_preview(
            self.pending
                && !self.dirty()
                && !self.conflict
                && self.inline.is_none()
                && self.block.is_none(),
        );
        // A page turn can arrive after compilation, before its first texture.
        if let Some(doc) = self.rendering.clone().or_else(|| self.edition.clone()) {
            if let Some(current) = &self.session.edition {
                self.session.renderer.recall(current, self.session.page);
            }
            if self.edition.as_ref().is_some_and(|d| Arc::ptr_eq(d, &doc))
                && let Some(Some(image)) = self.session.renderer.nearby.get(&self.page)
            {
                self.session.texture = Some(image.texture.clone());
                self.session.proof = Some(image.pixels.clone());
                self.raster_gen += 1;
                self.rendering = None;
                self.raster_ready = true;
            } else {
                self.texture = None;
                self.raster(doc);
            }
        }
    }
    fn packed_pages(&self, doc: &Arc<Edition>) -> Option<Arc<packed::PackedPages>> {
        self.edition
            .as_ref()
            .filter(|d| Arc::ptr_eq(d, doc))
            .map(|_| self.renderer.recent.packed.clone())
    }

    fn raster(&mut self, doc: Arc<Edition>) {
        self.raster_gen += 1;
        let generation = self.raster_gen;
        let revision = self.worker.revision();
        self.raster_ready = false;
        self.rendering = Some(doc.clone());
        let page = self
            .edition
            .as_ref()
            .filter(|old| {
                old.provisional
                    && !doc.provisional
                    && self.reading_page == self.page
                    && self.inline.is_none()
                    && self.block.is_none()
            })
            .and_then(|old| old.page_after_first_pass(self.page, &doc))
            .unwrap_or_else(|| self.page.min(doc.pages.len() - 1));
        let editing_on_page =
            self.block.is_some() || self.inline.as_ref().is_some_and(|e| !e.docked);
        if !editing_on_page
            && let Some(request) = self
                .session
                .renderer
                .prefetching
                .iter_mut()
                .chain(
                    self.session
                        .renderer
                        .drawing
                        .iter_mut()
                        .map(|(_, request)| request),
                )
                .find(|r| r.is_for(&doc, page))
        {
            request.generation = Some(generation);
            return;
        }
        let request = PageRequest {
            revision,
            generation: Some(generation),
            page,
            base: self.renderer.base(page),
            packed: self.packed_pages(&doc),
            doc,
            editing_on_page,
        };
        if self.renderer.requests.send(request.clone()).is_ok() {
            // A deletion can pull text back from the next sheet immediately.
            // Draw both in parallel, unless the source forces a page break.
            if self.live.is_some()
                && page + 1 < request.doc.pages.len()
                && self.renderer.prefetching.is_none()
                && (self
                    .edition
                    .as_ref()
                    .is_none_or(|d| !Arc::ptr_eq(d, &request.doc))
                    || (!self.renderer.nearby.contains_key(&(page + 1))
                        && self.renderer.recent.get(page + 1).is_none()))
                && request.doc.continues_on_next_page(page)
            {
                self.prefetch(&request.doc, page + 1);
            }
            self.renderer.drawing = Some((generation, request));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, ColorImage};

    fn review_document() -> Result<(tempfile::TempDir, Gui, Editor)> {
        review_pages("Original.")
    }

    fn review_pages(body: &str) -> Result<(tempfile::TempDir, Gui, Editor)> {
        review_source(&format!(
            "% !TeX program = pdflatex\n\\documentclass{{article}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"
        ))
    }

    fn review_source(text: &str) -> Result<(tempfile::TempDir, Gui, Editor)> {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("main.tex");
        std::fs::write(&main, text)?;
        let ctx = Gui::default();
        let mut e = Editor::open(&main, &ctx)?;
        let start = Instant::now();
        while e.pending || !e.raster_ready {
            e.tick(&ctx);
            anyhow::ensure!(
                e.error.is_none() && start.elapsed().as_secs() < 90,
                "{}",
                e.status
            );
            thread::sleep(Duration::from_millis(5));
        }
        e.set_review(true)?;
        Ok((tmp, ctx, e))
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "requires TeX Live with Biber"]
    fn provisional_page_allows_edits_but_never_exports_a_failed_build() -> Result<()> {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("main.tex");
        let pdf = tmp.path().join("out.pdf");
        let png = tmp.path().join("out.png");
        std::fs::write(
            &main,
            r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{biblatex}\addbibresource{refs.bib}
\begin{document}
\IfFileExists{main.bbl}{Inserted.\newpage}{}
Baseline observations follow the familiar sign of an early spring.
The river was quiet in the early hours.

See \cite{a}. \printbibliography
\IfFileExists{main.bbl}{\undefinedfinal}{}
\end{document}",
        )?;
        std::fs::write(tmp.path().join("refs.bib"), "@misc{a,title={Amber}}")?;
        let ctx = Gui::default();
        let mut e = Editor::open(&main, &ctx)?;
        let start = Instant::now();
        let tick = |e: &mut Editor| -> Result<()> {
            e.tick(&ctx);
            anyhow::ensure!(start.elapsed().as_secs() < 90, "{} {:?}", e.status, e.error);
            thread::sleep(Duration::from_millis(5));
            Ok(())
        };
        while !e.raster_ready && e.error.is_none() {
            tick(&mut e)?;
        }
        assert!(
            e.edition.as_ref().is_some_and(|d| d.provisional),
            "{:?}",
            e.error
        );
        assert!(e.compiling() && e.paper_matches_source());
        assert!(e.export(&pdf).is_err() && e.export_page_png(&png).is_err());
        assert!(e.select(0, 0.5)?);
        e.cancel_inline()?;
        assert!(e.pending);
        assert!(e.select(0, 0.5)?);
        let field = e.inline.as_mut().unwrap();
        field.text = field.text.replace("Baseline", "Revised");
        e.inline_changed();
        e.apply()?;
        assert!(std::fs::read_to_string(&main)?.contains("Revised"));
        while e.error.is_none() {
            tick(&mut e)?;
        }
        assert!(e.export(&pdf).is_err() && e.export_page_png(&png).is_err());
        assert!(!pdf.exists() && !png.exists());
        e.draft = e.draft.replace(r"\undefinedfinal", "");
        e.edited(true);
        e.save()?;
        while e.pending || !e.raster_ready {
            tick(&mut e)?;
        }
        let doc = e.edition.as_ref().unwrap();
        assert!(
            !doc.provisional && doc.pages[e.page].words[0].text == "Revised",
            "{:?}",
            e.error
        );
        assert_eq!((e.page, e.reading_page), (1, 1));
        e.export(&pdf)?;
        Ok(())
    }

    #[test]
    fn native_save_conflict_releases_the_waiting_preview() -> Result<()> {
        let (dir, _, mut e) = review_document()?;
        e.draft = e.draft.replace("Original", "Changed");
        e.edited(true);
        assert!(e.renderer.han.is_some());
        let main = dir.path().join("main.tex");
        std::fs::write(&main, "Other writer")?;
        assert!(e.save().is_err() && e.conflict);
        assert_eq!(std::fs::read_to_string(main)?, "Other writer");
        assert!(e.renderer.han.is_none(), "proof still waiting for save");
        Ok(())
    }

    #[test]
    fn native_save_matches_the_persisted_windows_line_break() -> Result<()> {
        use std::time::{Duration, Instant};
        let (_dir, _, mut e) = review_source(
            "% !TeX program = pdflatex\r\n\\documentclass{article}\r\n\\begin{document}\r\nOriginal.\r\n\\end{document}\r\n",
        )?;
        e.draft = e.draft.replace("Original.", "Changed.\nNext line.");
        e.edited(true);
        assert!(e.renderer.han.is_some());
        e.save()?;
        assert!(e.base.contains("Changed.\r\nNext line."));
        let start = Instant::now();
        while e.live_image.is_none() {
            e.poll_han();
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(30),
                "no saved CRLF frame"
            );
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    #[test]
    fn review_can_preview_an_edit_while_the_page_is_being_replaced() -> Result<()> {
        use std::time::{Duration, Instant};
        let (dir, _ctx, mut e) = review_document()?;
        e.live = None;
        // Leave the next raster in its queue, as when the next edit
        // arrives between the worker's Built event and the page upload.
        e.raster(e.edition.clone().unwrap());
        assert!(!e.raster_ready && e.live_base());
        e.draft = e.draft.replace("Original", "Revised");
        e.edited(true);
        assert!(e.renderer.han.as_ref().is_some_and(|p| p.follows_page()));
        e.save()?;
        let start = Instant::now();
        while e.live_image.is_none() {
            e.poll_han();
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(30),
                "preview not shown"
            );
            thread::sleep(Duration::from_millis(10));
        }
        assert!(e.pending && !e.show_review_marks(e.page));
        assert!(e.export(&dir.path().join("early.pdf")).is_err());
        e.session.renderer.nearby.remove(&e.session.page);
        e.load_page();
        assert!(!e.live_base() && e.live_image.is_none());
        Ok(())
    }

    #[test]
    fn a_return_joins_a_page_draw_already_in_flight() -> Result<()> {
        let (_tmp, ctx, mut e) = review_pages("First.\\newpage Second.")?;
        let doc = e.edition.clone().unwrap();

        // Hold the first request while the user visits the cached page
        // and comes back. A foreground draw can also serve a neighbour.
        let (tx, rx) = mpsc::channel();
        let renderer = std::mem::replace(&mut e.renderer.requests, tx);
        e.activate_page(1)?;
        let request = rx.try_recv()?;
        e.activate_page(0)?;
        assert!(e.raster_ready);
        e.prefetch_pages(&doc, 0..1);
        assert!(e.renderer.prefetching.is_none(), "duplicate prefetch");
        e.activate_page(1)?;
        assert!(rx.try_recv().is_err(), "duplicate page draw");
        e.renderer.requests = renderer;
        e.renderer.requests.send(request).unwrap();
        let start = std::time::Instant::now();
        while !e.raster_ready {
            e.tick(&ctx);
            anyhow::ensure!(e.error.is_none() && start.elapsed().as_secs() < 30);
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(e.page, 1);
        assert!(**e.proof.as_ref().unwrap() == doc.raster(1, &AtomicBool::new(false))?);
        Ok(())
    }

    #[test]
    fn a_turn_joins_prefetch_and_revisits_only_the_same_edition() -> Result<()> {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("main.tex");
        std::fs::write(
            &main,
            r"% !TeX program = pdflatex
\documentclass{article}\begin{document}
First\newpage Original\newpage Third\newpage Fourth\newpage Last
\end{document}",
        )?;
        let ctx = Gui::default();
        let mut e = Editor::open(&main, &ctx)?;
        let wait = |e: &mut Editor| -> Result<()> {
            let start = Instant::now();
            while e.pending || !e.raster_ready {
                e.tick(&ctx);
                anyhow::ensure!(
                    e.error.is_none() && start.elapsed().as_secs() < 60,
                    "{:?}",
                    e.error
                );
                thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        };
        wait(&mut e)?;
        let doc = e.edition.clone().unwrap();
        e.prefetch_pages(&doc, 0..1);
        e.activate_page(1)?;
        assert_eq!(
            e.renderer.prefetching.as_ref().unwrap().generation,
            Some(e.raster_gen)
        );
        wait(&mut e)?;
        let id = e.page_texture(1).unwrap();
        let pixels = e.proof.clone().unwrap();
        e.activate_page(4)?;
        e.prefetch_pages(&doc, 4..5);
        assert!(e.renderer.recent.get(1).is_some());
        wait(&mut e)?;
        e.activate_page(1)?;
        assert!(e.raster_ready);
        assert_eq!(e.page_texture(1), Some(id));
        assert!(Arc::ptr_eq(&pixels, e.proof.as_ref().unwrap()));
        e.activate_page(4)?;
        e.prefetch_pages(&doc, 4..5);
        let old_pages = e.packed_pages(&doc).unwrap();
        e.draft = e.draft.replace("Original", "Revised");
        e.edited(false);
        e.save()?;
        wait(&mut e)?;
        assert!(e.renderer.recent.get(1).is_none());
        assert!(e.packed_pages(&doc).is_none());
        assert!(!Arc::ptr_eq(&old_pages, &e.renderer.recent.packed));
        e.activate_page(1)?;
        wait(&mut e)?;
        assert_ne!(*pixels, **e.proof.as_ref().unwrap());
        Ok(())
    }

    #[test]
    fn opening_stops_before_missing_art_and_reuses_earlier_pages() -> Result<()> {
        use std::time::{Duration, Instant};
        let ctx = Gui::default();
        let tmp = tempfile::tempdir()?;
        let main = tmp.path().join("main.tex");
        std::fs::write(
            &main,
            r"\documentclass{article}\begin{document}Paper\end{document}",
        )?;
        let mut e = Editor::open(&main, &ctx)?;
        let (send, requests) = mpsc::channel();
        let read = Box::new(move |first: usize, page: usize, _: &AtomicBool| {
            send.send(page)?;
            anyhow::ensure!(page < 9, "missing figure");
            Ok((
                ColorImage::filled([2, 2], Color32::WHITE),
                vec![[100., 200.]; page - first + 1],
            ))
        });
        e.renderer.opening = Some(Opening::new([100., 200.], read, None, ctx.clone()));
        for n in [0, 1, 2, 3, 4, 5, 6, 7, 8, 6, 1] {
            let start = Instant::now();
            loop {
                e.prefetch_opening(&ctx, n..n + 1);
                if !e.renderer.opening.as_ref().unwrap().busy {
                    break;
                }
                anyhow::ensure!(start.elapsed().as_secs() < 5);
                thread::sleep(Duration::from_millis(2));
            }
            assert!(e.renderer.previous.keys().all(|p| p.abs_diff(n) <= 1));
            if n == 8 {
                assert!(e.previous_texture(5).is_some());
                assert!(e.renderer.base(5).upgrade().is_none());
                assert!(e.previous_texture(1).is_some());
            }
            if n > 0 {
                assert!(e.previous_texture(n).is_some());
            }
        }
        assert_eq!(
            requests.try_iter().collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6, 7, 8, 9]
        );
        assert_eq!(e.opening_sizes().unwrap().len(), 9);
        e.draft.push(' ');
        e.edited(false);
        assert!(e.opening_sizes().is_none() && e.previous_texture(1).is_none());
        Ok(())
    }

    #[test]
    fn editing_while_reading_holds_only_the_visible_opening() -> Result<()> {
        use std::time::{Duration, Instant};
        let dir = tempfile::tempdir()?;
        let main = dir.path().join("main.tex");
        std::fs::write(
            &main,
            r"\documentclass{article}\begin{document}Old\end{document}",
        )?;
        let ctx = Gui::default();
        let mut e = Editor::open(&main, &ctx)?;
        let (send, rx) = mpsc::channel();
        e.worker.events = rx;
        e.inputs = Some(Arc::new(e.current_inputs()?));
        let (reads, trace) = mpsc::channel();
        let book = |pages: usize| {
            let reads = reads.clone();
            Opening::new(
                [100., 200.],
                Box::new(move |first, n, _| {
                    reads.send(n)?;
                    anyhow::ensure!(n < pages);
                    Ok((
                        ColorImage::filled([2, 2], Color32::WHITE),
                        vec![[100., 200.]; n - first + 1],
                    ))
                }),
                None,
                ctx.clone(),
            )
        };
        let read = |e: &mut Editor, visible: Range<usize>| -> Result<()> {
            let start = Instant::now();
            loop {
                e.prefetch_opening(&ctx, visible.clone());
                if !e.renderer.opening.as_ref().unwrap().busy {
                    break;
                }
                anyhow::ensure!(start.elapsed().as_secs() < 5);
                thread::sleep(Duration::from_millis(2));
            }
            Ok(())
        };
        e.renderer.opening = Some(book(5));
        e.reading_page = 3;
        for n in 0..3 {
            read(&mut e, n..n + 1)?;
        }
        read(&mut e, 2..4)?;
        let neighbor = e.previous_texture(2).unwrap();
        let shown = e.previous_texture(3).unwrap();
        assert!(e.previous_texture(4).is_some());
        e.draft = e.draft.replace("Old", "Next");
        e.edited(true);
        assert_eq!(e.previous_texture(3), Some(shown));
        assert!(e.previous_texture(4).is_none() && e.renderer.opening.is_none());
        assert!(e.renderer.base(3).upgrade().is_none());
        e.save()?;
        let saved = e.current_inputs()?;
        let rev = e.worker.revision();
        send.send((rev, Event::Changed(Arc::new(saved.clone()), None)))
            .unwrap();
        e.poll_compiler(&ctx);
        assert_eq!(e.previous_texture(3), Some(shown));
        assert!(e.export(&dir.path().join("stale.pdf")).is_err());
        // A new proof may be shorter than the previous viewport.
        // A miss on page four must not block a return to page two.
        let _ = trace.try_iter().count();
        e.renderer.opening = Some(book(2));
        read(&mut e, 2..4)?;
        read(&mut e, 2..4)?;
        assert_eq!(trace.try_iter().collect::<Vec<_>>(), [3]);
        e.reading_page = 1;
        read(&mut e, 1..2)?;
        assert!(e.opening_texture(1).is_some());
        e.stop_opening();
        e.reading_page = 3;
        let _ = trace.try_iter().count();
        e.renderer.opening = Some(book(5));
        read(&mut e, 2..4)?;
        assert_eq!(trace.try_recv()?, 3, "draw the current page first");
        let pending = e.renderer.previous.remove(&2).unwrap();
        e.poll_pages(&ctx);
        assert_eq!(e.previous_texture(2), Some(neighbor), "partial viewport");
        assert_eq!(e.previous_texture(3), Some(shown));
        e.renderer.previous.insert(2, pending);
        e.poll_pages(&ctx);
        assert!(e.previous_texture(2).is_some_and(|id| id != neighbor));
        assert!(e.previous_texture(3).is_some_and(|id| id != shown));
        assert_eq!(e.reading_page, 3);
        e.draft.push(' ');
        e.edited(true);
        assert!(e.previous_texture(3).is_some());
        let mut changed = saved;
        changed.texts.insert("external.tex".into(), "Other".into());
        send.send((e.worker.revision(), Event::Changed(Arc::new(changed), None)))
            .unwrap();
        e.poll_compiler(&ctx);
        assert!(e.opening_sizes().is_none() && e.previous_texture(3).is_none());
        Ok(())
    }

    #[test]
    fn leaving_review_reconnects_the_visible_page() -> Result<()> {
        let (_dir, _, mut e) = review_document()?;
        let doc = e.edition.clone().unwrap();
        assert!(e.renderer.standby.is_some());
        e.set_review(false)?;
        assert!(e.raster_ready && Arc::ptr_eq(&doc, e.edition.as_ref().unwrap()));
        assert!(e.live.is_some());
        Ok(())
    }

    #[test]
    fn a_bad_save_does_not_block_its_correction() -> Result<()> {
        use std::time::{Duration, Instant};
        let (tmp, ctx, mut e) = review_document()?;
        let original = e.draft.clone();
        let prior = e.edition.as_ref().unwrap().clone();
        let export = tmp.path().join("wrong.pdf");
        e.draft = original.replace("Original", r"\fi Broken");
        e.edited(true);
        e.save()?;
        let start = Instant::now();
        while e.error.is_none() {
            e.tick(&ctx);
            anyhow::ensure!(start.elapsed().as_secs() < 90, "{}", e.status);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(Arc::ptr_eq(e.edition.as_ref().unwrap(), &prior));
        assert!(e.export(&export).is_err());
        e.draft = original.replace("Original", "Corrected");
        e.edited(true);
        assert!(
            e.renderer.han.as_ref().is_some_and(|p| p.follows_page()),
            "correction has no native preview"
        );
        e.save()?;
        let start = Instant::now();
        while e.live_image.is_none() {
            e.poll_live(&ctx);
            anyhow::ensure!(start.elapsed().as_secs() < 30, "missing correction");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(e.export(&export).is_err());
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("main.tex"))?,
            original
        );
        Ok(())
    }

    #[test]
    fn an_edit_in_an_idle_frame_schedules_its_own_save() -> Result<()> {
        let (_tmp, _, mut e) = review_document()?;
        // Use a separate context so compiler notifications cannot mask a
        // missing wake when editing after the frame's disk check.
        let ctx = Gui::default();
        e.renderer.repaint = ctx.clone();
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |_| {});
        }
        let output = ctx.run(Default::default(), |_| {
            e.draft.push(' ');
            e.edited(false);
        });
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(delay <= std::time::Duration::from_millis(320), "{delay:?}");
        Ok(())
    }

    #[test]
    fn a_disk_revision_retires_an_unpainted_preview() -> Result<()> {
        let (tmp, ctx, mut e) = review_document()?;
        let external = e.base.replace("Original", "External");
        e.draft = e.draft.replace("Original", "First");
        e.edited(true);
        e.save()?;
        assert!(e.renderer.han.is_some());
        std::fs::write(tmp.path().join("main.tex"), external)?;
        e.compilation
            .external
            .read(&e.root, &e.main, || ctx.request_repaint())?;
        e.sync_disk(&ctx, false);
        assert!(e.external_pending() && e.draft.contains("First"));
        e.load_external()?;
        assert!(e.draft.contains("External"));
        assert!(
            e.renderer.han.is_none(),
            "preview survived disk replacement"
        );
        Ok(())
    }

    #[test]
    fn a_quick_return_restores_the_saved_native_preview() -> Result<()> {
        use std::time::{Duration, Instant};
        let (_tmp, ctx, mut e) = review_pages("Original.\n\\newpage Next.")?;
        e.draft = e.draft.replace("Original", "Revised");
        e.edited(true);
        e.save()?;
        let display = |e: &mut Editor| -> Result<_> {
            let start = Instant::now();
            while e.live_image.is_none() {
                e.poll_han();
                anyhow::ensure!(
                    start.elapsed() < Duration::from_secs(10),
                    "missing saved page"
                );
                thread::sleep(Duration::from_millis(5));
            }
            e.present_preview(&ctx);
            let patch = &e.live_image.as_ref().unwrap().2;
            assert!(patch.saved);
            Ok(patch
                .uploaded(&ctx.tex_manager().write().take_delta())
                .unwrap())
        };
        let first = display(&mut e)?;
        // No tick on the intervening page. The worker last saw page zero.
        e.activate_page(1)?;
        e.activate_page(0)?;
        assert!(e.texture.is_some() && e.pending);
        assert!(first == display(&mut e)?);

        // The page number is unchanged, but a replaced base needs a
        // different patch. Simulate one stray pixel in its blank margin.
        e.activate_page(1)?;
        e.activate_page(0)?;
        let base = Arc::make_mut(e.proof.as_mut().unwrap());
        let margin = base.pixels[0];
        base.pixels[0] = egui::Color32::BLACK;
        let repaired = display(&mut e)?;
        assert_ne!(first.size, repaired.size);
        assert_eq!(repaired.pixels[0], margin);
        Ok(())
    }

    #[test]
    fn rejected_paragraph_releases_the_previous_edit_before_save() -> Result<()> {
        use std::time::{Duration, Instant};
        let (_tmp, ctx, mut e) = review_source(
            "% !TeX program = pdflatex\n\\documentclass{book}\n\\begin{document}\nAmber ink stays stable on paper.\n\\end{document}\n",
        )?;
        e.set_review(false)?;
        e.edition.as_ref().unwrap().inspect_paint(0);
        e.draft = e.base.replace("stable", "clear");
        e.edited(true);
        let start = Instant::now();
        while e.live_image.is_none() {
            e.poll_live(&ctx);
            anyhow::ensure!(
                start.elapsed() < Duration::from_secs(10),
                "missing paragraph"
            );
            thread::sleep(Duration::from_millis(2));
        }
        e.present_preview(&ctx);
        e.draft = e.base.replace("stable", r"\unknown{stable}");
        e.edited(true);
        assert!(e.prior_image.is_none() && e.live_image.is_none());
        Ok(())
    }

    #[test]
    fn the_next_sentence_does_not_flash_the_old_edition() -> Result<()> {
        use std::time::{Duration, Instant};
        let (_tmp, ctx, mut e) = review_document()?;
        let original = e.draft.clone();
        e.draft = original.replace("Original", "First");
        e.edited(true);
        e.save()?;
        // Keep the full build out of this test. Wait for a real native
        // preview and present it before entering the next sentence.
        let present = |e: &mut Editor| -> Result<()> {
            let start = Instant::now();
            while e.live_image.is_none() {
                e.poll_live(&ctx);
                anyhow::ensure!(start.elapsed().as_secs() < 30, "missing saved preview");
                thread::sleep(Duration::from_millis(5));
            }
            e.present_preview(&ctx);
            Ok(())
        };
        present(&mut e)?;
        e.draft = e.draft.replace("First", "First. Second");
        e.edited(true);
        e.prior_image.as_mut().unwrap().2.hold = Some(Instant::now() - Duration::from_secs(1));
        e.poll_live(&ctx);
        assert!(e.prior_image.is_some(), "flashed the original");
        assert!(!e.show_review_marks(e.page));
        e.save()?;
        let saved = e.draft.clone();
        e.draft.push_str("% more");
        e.edited(true);
        e.draft = saved;
        e.edited(true);
        assert!(!e.dirty());
        assert!(
            e.prior_image.is_some(),
            "undo to disk lost the displayed page"
        );
        e.save()?;
        present(&mut e)?;
        e.draft = original;
        e.edited(true);
        e.poll_live(&ctx);
        assert!(e.prior_image.is_none(), "undo kept the first sentence");
        Ok(())
    }

    #[test]
    fn later_draft_survives_acknowledgement_of_its_saved_base() -> Result<()> {
        let (_tmp, ctx, mut e) = review_document()?;
        // Deliver the save notification after input has resumed, regardless
        // of the relative speed of the file watcher and the next keystroke.
        let (tx, events) = mpsc::channel();
        e.worker.events = events;
        e.draft = e.draft.replace("Original", "First");
        e.edited(true);
        e.save()?;
        let mut saved = e.current_inputs()?;
        e.draft = e.draft.replace("First", "Second");
        e.edited(true);
        assert!(e.renderer.han.is_some());
        let rev = e.worker.revision();
        tx.send((rev, Event::Changed(Arc::new(saved.clone()), None)))
            .unwrap();
        e.poll_compiler(&ctx);
        assert!(e.renderer.han.is_some());
        saved
            .texts
            .insert("external.tex".into(), "New file.".into());
        tx.send((rev, Event::Changed(Arc::new(saved), None)))
            .unwrap();
        e.poll_compiler(&ctx);
        assert!(e.renderer.han.is_none());
        Ok(())
    }

    #[test]
    fn full_upload_still_has_a_preview() {
        let old = ColorImage::filled([128, 160], Color32::WHITE);
        let new = ColorImage::filled(old.size, Color32::BLACK);
        let page = [512., 640.];
        assert!(super::super::patches::between(&old, &new).is_none());
        let frame = picture_patch(&old, &new, page).unwrap();
        assert_eq!(frame.old, [0., 0., 512., 640.]);
        assert_eq!(*frame.image, new);
        assert!(picture_patch(&old, &old, page).is_none());
        let resized = ColorImage::filled([160, 128], Color32::BLACK);
        assert!(picture_patch(&old, &resized, page).is_none());
    }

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
