//! State for a read-only Typst proof. The TeX word and SyncTeX maps are
//! deliberately absent. Navigation is resolved by the process owning the layout.
use super::Editor;
use crate::i18n::{self, Text};
use crate::typeset::{
    log::Level,
    typst::{Proof, Update, View},
};
use anyhow::{Result, ensure};
use eframe::egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use std::{collections::HashMap, ops::Range, sync::Arc, time::Instant};

struct Preview {
    inputs: Arc<crate::project::Inputs>,
    page: usize,
    id: u64,
    texture: TextureHandle,
    pixels: Arc<ColorImage>,
    saved: Option<HashMap<usize, Vec<Color32>>>,
}

impl Preview {
    fn patch(&mut self, [x, y]: [usize; 2], image: ColorImage) {
        let pixels = Arc::make_mut(&mut self.pixels);
        let width = pixels.width();
        for (i, row) in image.pixels.chunks_exact(image.width()).enumerate() {
            let start = (y + i) * width;
            let target = &mut pixels.pixels[start..start + width];
            // Take each original scanline once, even across overlapping edits.
            if let Some(saved) = &mut self.saved {
                saved.entry(y + i).or_insert_with(|| target.to_vec());
            }
            target[x..x + row.len()].copy_from_slice(row);
        }
        self.texture
            .set_partial([x, y], image, TextureOptions::LINEAR);
    }
}

#[test]
fn discarded_draft_restores_the_shared_proof_texture() -> Result<()> {
    use eframe::egui::ImageData;
    let dir = tempfile::tempdir()?;
    let main = std::path::Path::new("main.typ");
    std::fs::write(dir.path().join(main), "A")?;
    let inputs = Arc::new(crate::project::Inputs::read(dir.path(), main)?);
    let ctx = Context::default();
    let pixels = Arc::new(ColorImage::filled([6, 4], Color32::WHITE));
    let texture = ctx.load_texture("page", pixels.clone(), TextureOptions::LINEAR);
    let mut state = State::default();
    state.textures.insert(0, (1, texture.clone()));
    let mut p = Preview {
        inputs,
        page: 0,
        id: 1,
        texture,
        pixels,
        saved: Some(HashMap::new()),
    };
    p.patch([1, 1], ColorImage::filled([2, 2], Color32::BLACK));
    p.saved = Some(HashMap::new());
    let _ = ctx.tex_manager().write().take_delta();
    p.patch([2, 0], ColorImage::filled([2, 3], Color32::RED));
    assert_eq!(p.pixels[(2, 2)], Color32::RED);
    p.patch([1, 2], ColorImage::filled([3, 1], Color32::BLUE));
    assert_eq!(p.saved.as_ref().unwrap().len(), 3);
    state.preview = Some(p);
    state.detach();
    let delta = ctx.tex_manager().write().take_delta();
    let (id, update) = delta.set.last().unwrap();
    assert_eq!(*id, state.textures[&0].1.id());
    assert_eq!(update.pos, None);
    let ImageData::Color(image) = &update.image;
    assert_eq!(image[(2, 2)], Color32::BLACK);
    assert_eq!(image[(2, 0)], Color32::WHITE);
    Ok(())
}

#[derive(Default)]
pub struct State {
    pub proof: Option<Proof>,
    pub missing_package: bool,
    textures: HashMap<usize, (u64, TextureHandle)>,
    pub(super) loading: Option<usize>,
    pub page_error: Option<usize>,
    sent: Option<Instant>,
    pub(super) in_flight: Option<u64>,
    preview: Option<Preview>,
}

impl State {
    // After Finish the proof and draft can share one texture. If a later
    // draft fails or moves to a different page, restore the last proof.
    pub(super) fn discard_preview(&mut self) {
        if let Some(mut p) = self.preview.take()
            && let Some(saved) = p.saved
            && !saved.is_empty()
        {
            let pixels = Arc::make_mut(&mut p.pixels);
            let width = pixels.width();
            for (y, row) in saved {
                pixels.pixels[y * width..(y + 1) * width].copy_from_slice(&row);
            }
            p.texture.set(p.pixels, TextureOptions::LINEAR);
        }
    }

    pub(super) fn park(&mut self) {
        self.detach();
        self.textures.clear();
    }
    pub(super) fn detach(&mut self) {
        self.loading = None;
        self.sent = None;
        self.in_flight = None;
        self.discard_preview();
        self.page_error = None;
        // Discard pixels from a previous, superseded layout before detaching.
        if let Some(proof) = &self.proof {
            self.textures
                .retain(|_, (serial, _)| *serial == proof.serial);
        }
        for (serial, _) in self.textures.values_mut() {
            *serial = 0;
        }
        self.missing_package = false;
        if let Some(p) = &mut self.proof {
            p.serial = 0;
        }
    }
}
impl Editor {
    pub fn is_typst(&self) -> bool {
        self.worker.typst.is_some()
    }
    pub fn pages(&self) -> usize {
        self.edition.as_ref().map_or_else(
            || self.typst.proof.as_ref().map_or(0, |d| d.sizes.len()),
            |d| d.pages.len(),
        )
    }

    pub fn word_count(&self) -> Option<usize> {
        self.edition
            .as_ref()
            .filter(|doc| !doc.provisional)
            .map(|doc| doc.word_count())
            .or_else(|| self.typst.proof.as_ref()?.words)
    }

    pub(super) fn preview_typst(&mut self) {
        // Let the current page finish, then send just the newest edit.
        if let Some(changed) = self.changed
            && !self.composing
            && !self.conflict
            && self.typst.sent != Some(changed)
            && self.typst.in_flight != Some(self.worker.revision())
        {
            self.typst.sent = Some(changed);
            let text = self
                .saved_newlines(&self.draft)
                .unwrap_or_else(|| self.draft.clone());
            let page = self.typst.proof.as_ref().map(|_| View {
                index: self.reading_page,
                edge: crate::typeset::Edition::RASTER_EDGE,
                base: self
                    .typst
                    .preview
                    .as_ref()
                    .filter(|p| p.page == self.reading_page)
                    .map(|p| p.id),
            });
            self.worker.draft(&self.file, text, page);
            self.typst.in_flight = Some(self.worker.revision());
        }
    }
    pub fn download_packages(&mut self) -> Result<()> {
        if let Some(client) = &self.worker.typst {
            client.allow_downloads();
            self.typst.missing_package = false;
            self.status = Text::Downloading.get().into();
            self.refresh()?;
        }
        Ok(())
    }
    pub(super) fn update_typst(&mut self, ctx: &Context, update: Update) {
        match update {
            Update::Inputs(inputs) => {
                self.pending = true;
                self.inputs = Some(inputs);
                self.typst.loading = None;
            }
            Update::Preview {
                inputs,
                page,
                id,
                pos,
                image,
            } => {
                self.typst.in_flight = None;
                self.error = None;
                if let Some(pos) = pos {
                    if let Some(p) = &mut self.typst.preview
                        && p.page == page
                    {
                        if let Some(image) = image {
                            p.patch(pos, image);
                        }
                        p.id = id;
                        p.inputs = inputs;
                    }
                } else if let Some(image) = image {
                    self.typst.discard_preview();
                    let pixels = Arc::new(image);
                    let texture =
                        ctx.load_texture("typst-draft", pixels.clone(), TextureOptions::LINEAR);
                    self.typst.preview = Some(Preview {
                        inputs,
                        page,
                        id,
                        texture,
                        pixels,
                        saved: None,
                    });
                }
            }
            Update::Layout(proof, log, missing) => {
                self.typst.in_flight = None;
                let state = &mut self.session.typst;
                if proof.is_some() && state.proof.as_ref().is_some_and(|p| p.serial == 0) {
                    state.textures.clear();
                }
                if let (Some(p), Some(result)) = (&mut state.preview, &proof)
                    && result.frame == Some(p.id)
                    && Arc::ptr_eq(&result.inputs, &p.inputs)
                {
                    p.saved = Some(HashMap::new());
                    state
                        .textures
                        .insert(p.page, (result.serial, p.texture.clone()));
                } else {
                    state.discard_preview();
                }
                self.requested = false;
                self.typst.loading = None;
                self.typst.page_error = None;
                self.compile_log = log;
                self.typst.missing_package = missing;
                self.pending = false;
                if let Some(proof) = proof {
                    self.error = None;
                    self.reading_page = self.reading_page.min(proof.sizes.len() - 1);
                    self.page = self.reading_page;
                    self.compilation
                        .record(&self.session.main, proof.sources.iter().cloned().collect());
                    self.typst.proof = Some(proof);
                    self.status = if self.compile_log.entries.is_empty() {
                        Text::TypstReady.get().into()
                    } else {
                        i18n::typst_warnings(self.compile_log.entries.len())
                    };
                } else {
                    self.error = Some(
                        self.compile_log
                            .entries
                            .iter()
                            .find(|d| d.level == Level::Error)
                            .map_or_else(
                                || Text::TypstFailed.get().to_owned(),
                                |d| d.message.clone(),
                            ),
                    );
                    self.status = if self.typst.proof.is_some() {
                        Text::PreviousPages.get()
                    } else {
                        Text::TypstFailed.get()
                    }
                    .into();
                }
            }
            Update::Image(serial, index, frame, image) => {
                let state = &mut self.session.typst;
                if let Some(proof) = &state.proof
                    && proof.serial == serial
                {
                    state.loading = None;
                    let pixels = Arc::new(image);
                    let texture =
                        ctx.load_texture("typst-page", pixels.clone(), TextureOptions::LINEAR);
                    if let Some(id) = frame
                        && state
                            .preview
                            .as_ref()
                            .is_none_or(|p| Arc::ptr_eq(&p.inputs, &proof.inputs))
                    {
                        state.preview = Some(Preview {
                            inputs: proof.inputs.clone(),
                            page: index,
                            id,
                            texture: texture.clone(),
                            pixels,
                            saved: Some(HashMap::new()),
                        });
                    }
                    state.textures.insert(index, (serial, texture));
                }
            }
            Update::Position(index, [x, y]) => {
                if index < self.pages() && self.can_navigate_typst() {
                    self.reading_page = index;
                    self.page = index;
                    self.scroll_to_page = true;
                    self.highlight =
                        Some((index, [x - 2., y - 12., x + 18., y + 3.], Instant::now()));
                }
            }
            Update::Source(file, byte) => {
                if !self.compilation.comparing
                    && self.can_navigate_typst()
                    && self
                        .inputs
                        .as_ref()
                        .and_then(|i| i.texts.get(&file))
                        .is_some_and(|s| s.is_char_boundary(byte))
                {
                    if let Err(err) = self.switch(&file) {
                        self.status = err.to_string();
                        return;
                    }
                    self.paper_cursor = false;
                    self.jump = Some(byte..byte);
                }
            }
            Update::PageError(serial, index, message) => {
                if self
                    .typst
                    .proof
                    .as_ref()
                    .is_some_and(|p| p.serial == serial)
                {
                    self.typst.loading = None;
                    self.typst.page_error = Some(index);
                    self.status = message;
                }
            }
            Update::Note(note) => self.status = note,
        }
    }
    pub fn prefetch_typst(&mut self, visible: Range<usize>) {
        let Some(proof) = &self.session.typst.proof else {
            return;
        };
        self.session.page = self.reading_page;
        let nearby = visible.start.saturating_sub(1)..(visible.end + 1).min(proof.sizes.len());
        self.session
            .typst
            .textures
            .retain(|page, _| nearby.contains(page));
        if self.session.typst.loading.is_none()
            && !self.compiling()
            && let Some(client) = &self.session.worker.typst
            && let Some(index) = visible.chain(nearby).find(|i| {
                Some(*i) != self.session.typst.page_error
                    && self
                        .session
                        .typst
                        .textures
                        .get(i)
                        .is_none_or(|(serial, _)| *serial != proof.serial)
            })
        {
            self.session.typst.loading = Some(index);
            client.page(proof, index, index == self.reading_page);
        }
    }
    pub fn typst_page(&self, index: usize) -> Option<eframe::egui::TextureId> {
        if let Some(p) = &self.typst.preview
            && p.page == index
        {
            return Some(p.texture.id());
        }
        Some(self.typst.textures.get(&index)?.1.id())
    }
    pub fn can_navigate_typst(&self) -> bool {
        self.typst.proof.as_ref().is_some_and(|p| p.serial != 0)
            && !self.pending
            && !self.dirty()
            && !self.conflict
            && !self.composing
            && self.error.is_none()
            && self.typst.proof.as_ref().is_some_and(|p| {
                self.inputs
                    .as_ref()
                    .is_some_and(|i| std::sync::Arc::ptr_eq(i, &p.inputs))
            })
    }
    pub fn locate_typst(&mut self, byte: usize) -> Result<()> {
        ensure!(self.can_navigate_typst(), Text::WaitCurrent.get());
        if let (Some(client), Some(proof)) = (&self.worker.typst, &self.typst.proof) {
            client.locate(proof.serial, self.file.clone(), byte)
        }
        Ok(())
    }
    pub fn hit_typst(&self, index: usize, point: [f32; 2]) -> Result<()> {
        ensure!(self.can_navigate_typst(), Text::WaitCurrent.get());
        if let (Some(client), Some(proof)) = (&self.worker.typst, &self.typst.proof) {
            ensure!(
                self.typst
                    .textures
                    .get(&index)
                    .is_some_and(|t| t.0 == proof.serial),
                Text::WaitDrawing.get()
            );
            client.hit(proof.serial, index, point)
        }
        Ok(())
    }
}
