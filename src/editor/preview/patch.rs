//! Keep preview and proof on the very same sampling grid. Only the GPU
//! page changes. The original pixels remain available for export and undo.
use crate::typeset::live::Frame;
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::sync::Arc;

pub(crate) struct Patch {
    pub(super) hold: Option<std::time::Instant>,
    page: TextureHandle,
    pending: Option<Arc<ColorImage>>,
    pos: [usize; 2],
    undo: Arc<ColorImage>,
    #[cfg(test)]
    sent: Arc<ColorImage>,
    #[cfg(test)]
    pub(crate) erased: Vec<[f32; 4]>,
    #[cfg(test)]
    mask: Arc<ColorImage>,
}

impl Patch {
    pub(super) fn prepare(
        texture: Option<&TextureHandle>,
        original: Option<&Arc<ColorImage>>,
        size: [f32; 2],
        frame: Frame,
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
        let rect =
            egui::Rect::from_min_max(pos.map(|a| a as f32).into(), end.map(|a| a as f32).into());
        let undo = Arc::new(base.region(&rect, None));
        let mut changed = (*undo).clone();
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
                        let fade = |c: u8| ((u16::from(c) * u16::from(255 - a) + 127) / 255) as u8;
                        *p = Color32::from_rgb(fade(p.r()), fade(p.g()), fade(p.b()));
                    }
                }
            }
        }
        let sent = Arc::new(changed);
        Some(Self {
            pending: Some(sent.clone()),
            hold: None,
            page,
            pos,
            undo,
            #[cfg(test)]
            sent,
            #[cfg(test)]
            erased: frame.regions(frame.old).collect(),
            #[cfg(test)]
            mask: Arc::new(frame.image),
        })
    }

    pub(super) fn presented(&self) -> bool {
        self.pending.is_none()
    }

    pub(super) fn present(&mut self) {
        if let Some(image) = self.pending.take() {
            self.page
                .set_partial(self.pos, image, TextureOptions::LINEAR);
        }
    }

    #[cfg(test)]
    pub(crate) fn id(&self) -> egui::TextureId {
        self.page.id()
    }

    // The observer records the raw ink only after seeing its actual page upload.
    #[cfg(test)]
    pub(crate) fn uploaded(&self, updates: &egui::TexturesDelta) -> Option<Arc<ColorImage>> {
        let (_, d) = updates.set.iter().rev().find(|(id, _)| *id == self.id())?;
        let egui::ImageData::Color(data) = &d.image;
        (d.pos == Some(self.pos) && Arc::ptr_eq(&self.sent, data)).then(|| self.mask.clone())
    }
}

// Restore before another preview or a delta computed against the proof.
// A stale patch owns its old texture handle, never the new page's handle.
impl Drop for Patch {
    fn drop(&mut self) {
        if !self.presented() {
            return;
        }
        self.page
            .set_partial(self.pos, self.undo.clone(), TextureOptions::LINEAR);
    }
}
