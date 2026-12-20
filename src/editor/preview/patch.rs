//! Keep preview and proof on the very same sampling grid. Only the GPU
//! page changes. The original pixels remain available for export and undo.
use crate::typeset::live::{Frame, Surface};
#[cfg(test)]
use eframe::egui;
use eframe::egui::{Color32, ColorImage, TextureHandle, TextureOptions};
use std::sync::Arc;

pub(crate) struct Patch {
    pub(super) following: Option<Box<Patch>>,
    pub(super) hold: Option<std::time::Instant>,
    pub(super) saved: bool,
    page: TextureHandle,
    presented: bool,
    pos: [usize; 2],
    original: Arc<ColorImage>,
    changed: Arc<ColorImage>,
    #[cfg(test)]
    sent: Option<([usize; 2], Arc<ColorImage>)>,
    #[cfg(test)]
    pub(crate) erased: Vec<[f32; 4]>,
    #[cfg(test)]
    mask: Option<Arc<ColorImage>>,
}

impl Patch {
    pub(super) fn prepare(
        texture: Option<&TextureHandle>,
        original: Option<&Arc<ColorImage>>,
        size: [f32; 2],
        frame: &Frame,
    ) -> Option<Self> {
        let page = texture?.clone();
        let base = original?;
        if base.size != page.size() || frame.image.size.contains(&0) {
            return None;
        }
        let scale = [0, 1].map(|i| base.size[i] as f64 / f64::from(size[i]));
        let grid = |bounds: [f32; 4]| [0, 1, 2, 3].map(|i| f64::from(bounds[i]) * scale[i % 2]);
        // Erase by pixel center. The new ink is already snapped to the page.
        let [l, t, r, b] = grid(frame.old).map(|v| (v - 0.5).ceil() as usize);
        let [x, y, u, v] = grid(frame.new).map(|v| v.round() as usize);
        if [
            x.checked_add(frame.image.width())?,
            y.checked_add(frame.image.height())?,
        ] != [u, v]
        {
            return None;
        }
        let pos = [l.min(x), t.min(y)];
        let end = [r.max(u), b.max(v)];
        if end[0] > base.width() || end[1] > base.height() || l > r || t > b {
            return None;
        }
        let changed = if frame.surface == Surface::Column {
            frame.image.clone()
        } else {
            let mut changed = base.region_by_pixels(pos, [end[0] - pos[0], end[1] - pos[1]]);
            let at = |i: usize, j: usize| (j - pos[1]) * (end[0] - pos[0]) + (i - pos[0]);
            for region in frame.regions(frame.old) {
                let [a, c, d, e] = grid(region).map(|v| (v - 0.5).ceil() as usize);
                for j in c..e {
                    changed.pixels[at(a, j)..at(d, j)].fill(Color32::WHITE);
                }
            }
            for (row, src) in frame.image.pixels.chunks_exact(u - x).enumerate() {
                let dest = &mut changed.pixels[at(x, y + row)..at(u, y + row)];
                for (p, ink) in dest.iter_mut().zip(src) {
                    // TeX text supplies black alpha. Picture patches supply opaque RGB.
                    match ink.a() {
                        0 => (),
                        255 => *p = *ink,
                        a => {
                            let fade =
                                |c: u8| ((u16::from(c) * u16::from(255 - a) + 127) / 255) as u8;
                            *p = Color32::from_rgb(fade(p.r()), fade(p.g()), fade(p.b()));
                        }
                    }
                }
            }
            Arc::new(changed)
        };
        Some(Self {
            following: None,
            presented: false,
            hold: None,
            saved: false,
            page,
            pos,
            original: base.clone(),
            changed,
            #[cfg(test)]
            sent: None,
            #[cfg(test)]
            erased: frame.regions(frame.old).collect(),
            #[cfg(test)]
            mask: (frame.surface != Surface::Column).then(|| frame.image.clone()),
        })
    }

    pub(super) fn presented(&self) -> bool {
        self.presented
    }

    // A moving prefix and its cached tail cover one continuous rectangle.
    fn tail(&self) -> Option<&Self> {
        self.following.as_deref().filter(|next| {
            next.page.id() == self.page.id()
                && next.changed.width() == self.changed.width()
                && next.pos == [self.pos[0], self.pos[1] + self.changed.height()]
        })
    }

    fn bottom(&self) -> usize {
        self.tail()
            .map_or(self.pos[1] + self.changed.height(), Self::bottom)
    }

    pub(super) fn present(&mut self, mut previous: Option<Self>) {
        if self.presented {
            return;
        }
        let mut following = None;
        let mut upload = Some((self.pos, self.changed.clone()));
        // During continuous writing the same column often changes by a
        // few letters. Carry the undo across the handover, including the
        // facing page, instead of restoring and resending both columns.
        if let Some(old) = &mut previous
            && old.presented
            && old.page.id() == self.page.id()
            && Arc::ptr_eq(&old.original, &self.original)
            && self.pos == old.pos
            && self.changed.width() == old.changed.width()
            && self.changed.height() != old.changed.height()
        {
            // After a join or a split the new column overwrites the old
            // one. Only an exposed strip at the bottom needs restoring.
            let end = self.bottom();
            let before = old.bottom();
            let mut part = old;
            part.presented = false;
            while part.tail().is_some() {
                part = part.following.as_deref_mut().unwrap();
                part.presented = false;
            }
            if before > end {
                let pos = [self.pos[0], end];
                let strip = self
                    .original
                    .region_by_pixels(pos, [self.changed.width(), before - end]);
                self.page.set_partial(pos, strip, TextureOptions::LINEAR);
            }
        } else if let Some(old) = &mut previous
            && old.presented
            && old.page.id() == self.page.id()
            && Arc::ptr_eq(&old.original, &self.original)
            && (0..2).all(|i| {
                self.pos[i] <= old.pos[i]
                    && self.pos[i] + self.changed.size[i] >= old.pos[i] + old.changed.size[i]
            })
        {
            old.presented = false;
            if old.changed.size == self.changed.size || old.tail().is_none() {
                following = old.following.take();
            }
            if Arc::ptr_eq(&old.changed, &self.changed) {
                upload = None;
            } else if old.changed.size == self.changed.size {
                match super::super::patches::bounds(&old.changed, &self.changed) {
                    None => upload = None,
                    Some(r) if r.area() < self.changed.pixels.len() as f32 / 2. => {
                        let pos = [
                            self.pos[0] + r.left() as usize,
                            self.pos[1] + r.top() as usize,
                        ];
                        upload = Some((pos, Arc::new(self.changed.region(&r, None))));
                    }
                    _ => {}
                }
            }
        }
        drop(previous);
        #[cfg(test)]
        {
            self.sent = upload.clone();
        }
        if let Some((pos, image)) = upload {
            self.page.set_partial(pos, image, TextureOptions::LINEAR);
        }
        self.presented = true;
        if let Some(next) = &mut self.following {
            next.present(following.map(|p| *p));
        }
    }

    #[cfg(test)]
    pub(crate) fn id(&self) -> egui::TextureId {
        self.page.id()
    }

    // The observer records the raw ink only after seeing its actual page upload.
    #[cfg(test)]
    pub(crate) fn uploaded(&self, updates: &egui::TexturesDelta) -> Option<Arc<ColorImage>> {
        self.submitted(updates).then(|| {
            self.mask.clone().unwrap_or_else(|| {
                let mut mask = (*self.changed).clone();
                for p in &mut mask.pixels {
                    *p = Color32::from_black_alpha(255 - p.r());
                }
                Arc::new(mask)
            })
        })
    }

    #[cfg(test)]
    pub(crate) fn submitted(&self, updates: &egui::TexturesDelta) -> bool {
        let Some((pos, sent)) = self.sent.as_ref() else {
            return false;
        };
        updates.set.iter().any(|(id, d)| {
            let egui::ImageData::Color(data) = &d.image;
            *id == self.id() && d.pos == Some(*pos) && Arc::ptr_eq(sent, data)
        })
    }
}

// Restore before another preview or a delta computed against the proof.
// A stale patch owns its old texture handle, never the new page's handle.
impl Drop for Patch {
    fn drop(&mut self) {
        if !self.presented() {
            return;
        }
        let undo = self.original.region_by_pixels(self.pos, self.changed.size);
        self.page
            .set_partial(self.pos, undo, TextureOptions::LINEAR);
    }
}

#[test]
fn continuous_edit_transfers_only_changed_pixels_and_undo_restores_both_pages() {
    let ctx = egui::Context::default();
    let delta = || ctx.tex_manager().write().take_delta();
    let original = Arc::new(ColorImage::filled([8, 6], Color32::WHITE));
    let texture = || ctx.load_texture("page", original.clone(), TextureOptions::LINEAR);
    let (left, right) = (texture(), texture());
    let prepare = |page: &TextureHandle, extra: bool| {
        let mut image = ColorImage::filled([6, 4], Color32::TRANSPARENT);
        image[(1, 1)] = Color32::BLACK;
        if extra {
            image[(2, 1)] = Color32::BLACK;
        }
        let bounds = [1., 1., 7., 5.];
        let frame = Frame {
            old: bounds,
            new: bounds,
            image: image.into(),
            band: None,
            surface: Surface::Overlay,
            verified_rules: Vec::new(),
        };
        Patch::prepare(Some(page), Some(&original), [8., 6.], &frame).unwrap()
    };
    let pair = |extra| {
        let mut p = prepare(&left, extra);
        p.following = Some(Box::new(prepare(&right, false)));
        p
    };
    let _ = delta();
    let mut first = pair(false);
    first.present(None);
    assert_eq!(delta().set.len(), 2);
    let mut next = pair(true);
    next.present(Some(first));
    let updates = delta();
    assert_eq!(updates.set.len(), 1);
    let (id, change) = &updates.set[0];
    assert_eq!(*id, left.id());
    assert_eq!(change.pos, Some([3, 2]));
    assert_eq!(change.image.size(), [1, 1]);
    assert!(next.uploaded(&updates).is_some());
    drop(next);
    let undo = delta();
    assert_eq!(undo.set.len(), 2);
    for (_, d) in &undo.set {
        let egui::ImageData::Color(c) = &d.image;
        assert_eq!(d.pos, Some([1, 1]));
        assert!(c.pixels.iter().all(|&p| p == Color32::WHITE));
    }

    // A paragraph becoming a full column supersedes its earlier patch.
    let mut small = prepare(&left, false);
    small.present(None);
    let _ = delta();
    let mut large = prepare(&left, true);
    large.pos = [0, 0];
    large.changed = original.clone();
    large.present(Some(small));
    let uploads = delta();
    assert_eq!(uploads.set.len(), 1);
    assert_eq!(uploads.set[0].1.image.size(), original.size);

    // The writing line and a cached column tail can become one patch
    // again. Restore just the newly exposed bottom instead of both pieces.
    let mut head = prepare(&left, false);
    head.pos = [0, 0];
    head.changed = Arc::new(ColorImage::filled([8, 2], Color32::BLACK));
    let mut tail = prepare(&left, false);
    tail.pos = [0, 2];
    tail.changed = Arc::new(ColorImage::filled([8, 4], Color32::BLACK));
    head.following = Some(Box::new(tail));
    head.present(Some(large));
    assert_eq!(delta().set.len(), 2);
    let mut joined = prepare(&left, false);
    joined.pos = [0, 0];
    joined.changed = Arc::new(ColorImage::filled([8, 5], Color32::BLACK));
    joined.present(Some(head));
    let uploads = delta();
    assert_eq!(uploads.set.len(), 2);
    assert_eq!(uploads.set[0].1.pos, Some([0, 5]));
    assert_eq!(uploads.set[0].1.image.size(), [8, 1]);
    assert_eq!(uploads.set[1].1.image.size(), [8, 5]);
}
