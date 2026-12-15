//! Extract only a leading image by rendering a prefix of a private page.
//! Verify every pixel of the proposed old area after putting
//! its native black glyphs back. Later images and other marks remain protected.
use super::{Paint, Rect};
use crate::typeset::Edition;
use anyhow::{Context, Result, ensure};
use eframe::egui::ColorImage;
use lopdf::{
    Document,
    content::{Content, Operation},
};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

pub(crate) struct Paper {
    top: usize,
    pixels: ColorImage,
    pub bounds: [usize; 4],
}

impl Paper {
    pub fn width(&self) -> usize {
        self.pixels.width()
    }

    pub fn span(&self, y: usize, x: std::ops::Range<usize>) -> Option<&[eframe::egui::Color32]> {
        let row = y.checked_sub(self.top)?;
        if x.end > self.width() || row >= self.pixels.height() {
            return None;
        }
        let offset = row * self.width();
        self.pixels.pixels.get(offset + x.start..offset + x.end)
    }
}

fn image_only(pdf: &Path, page: usize, crop: [usize; 4]) -> Result<ColorImage> {
    ensure!(pdf.metadata()?.len() <= 32 * 1024 * 1024);
    let mut doc = Document::load(pdf)?;
    ensure!(page == 0 && doc.page_iter().nth(1).is_none());
    let id = doc.page_iter().next().context("missing page")?;
    let dict = doc.get_object(id)?.as_dict()?;
    ensure!(!dict.has(b"Annots") && !dict.has(b"Group") && doc.get_page_contents(id).len() == 1);
    let resources = doc.dereference(dict.get(b"Resources")?)?.1.as_dict()?;
    let objects = doc.dereference(resources.get(b"XObject")?)?.1.as_dict()?;
    let mut stream = Content::decode(&doc.get_page_content(id)?)?;
    let mut depth = 0usize;
    let mut count = None;
    for (i, op) in stream.operations.iter().enumerate() {
        match op.operator.as_str() {
            "g" | "G" | "rg" | "RG" | "cm" => (),
            "q" => depth += 1,
            "Q" => depth = depth.checked_sub(1).context("stack")?,
            "Do" => {
                let key = op.operands.first().context("image name")?.as_name()?;
                let image = doc.dereference(objects.get(key)?)?.1.as_stream()?;
                ensure!(image.dict.get(b"Subtype")?.as_name()? == b"Image");
                // A flattened pixel of an image with transparency does not
                // tell us the destination alpha during the next operation.
                ensure!(
                    ![b"Mask".as_slice(), b"SMask", b"ImageMask", b"SMaskInData"]
                        .iter()
                        .any(|key| image.dict.has(key))
                );
                count = Some(i + 1);
                break;
            }
            _ => anyhow::bail!("no leading image"),
        }
    }
    stream.operations.truncate(count.context("empty")?);
    for _ in 0..depth {
        stream.operations.push(Operation::new("Q", vec![]));
    }
    doc.change_page_content(id, stream.encode()?)?;
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("background.pdf");
    doc.save(&file)?;
    Edition::raster_area(&file, page, &AtomicBool::new(false), Some(crop))
}

pub(super) fn read(
    pdf: &Path,
    page: usize,
    size: [f32; 2],
    blocked: Option<&[Rect]>,
    glyphs: &[[f32; 2]],
    rules: &[Rect],
) -> Option<Arc<Paper>> {
    let (&[l, t, r, b], others) = blocked?.split_first()?;
    // Other marks over the same image can be hidden by black text.
    // Exclude them before the extra rendering pass.
    if page != 0
        || others
            .iter()
            .chain(rules)
            .any(|&[x, y, u, v]| x < r && y < b && u > l && v > t)
    {
        return None;
    }
    let mut rows = glyphs
        .iter()
        .filter_map(|&[x, y]| (l <= x && x <= r && t <= y && y <= b).then_some(y));
    let first = rows.next()?;
    let (low, high) = rows.fold((first, first), |(a, b), y| (a.min(y), b.max(y)));
    // Full horizontal scans are used to separate neighbouring lines. Missing
    // rows always defer the preview, so the margin only influences coverage.
    let density = Edition::RASTER_EDGE as f32 / size[0].max(size[1]);
    let top = ((low - 36.) * density).floor() as usize;
    let end = (((high + 36.) * density).ceil() as usize).min(Edition::RASTER_EDGE);
    if end <= top {
        return None;
    }
    // Request the native full row. With -scale-to the width of a
    // nearly square page can round up by one raster pixel.
    let pixels = image_only(pdf, page, [0, top, 0, end - top]).ok()?;
    let bounds = [
        (l * density).floor() as usize,
        (t * density).floor() as usize,
        (r * density).ceil() as usize,
        (b * density).ceil() as usize,
    ];
    Some(Arc::new(Paper {
        top,
        pixels,
        bounds,
    }))
}

impl Paint {
    pub(crate) fn paper(&self, r: Rect) -> Option<&Paper> {
        if self.clear(r) || !self.over_image(r) {
            return None;
        }
        self.image.as_deref()
    }
    pub fn over_image(&self, r: Rect) -> bool {
        self.image.is_some()
            && self.rules_in(r).next().is_none()
            && self.blocked.as_ref().is_some_and(|marks| {
                marks
                    .iter()
                    .skip(1)
                    .all(|b| b[0] >= r[2] || r[0] >= b[2] || b[1] >= r[3] || r[1] >= b[3])
            })
    }
    pub(crate) fn on_image(&self, r: Rect) -> Option<(Vec<[f32; 2]>, Arc<Paper>)> {
        if !self.over_image(r) {
            return None;
        }
        let glyphs = self
            .glyphs
            .iter()
            .copied()
            .filter(|&[x, y]| x >= r[0] - 0.1 && x < r[2] && (r[1]..r[3]).contains(&y))
            .collect();
        Some((glyphs, self.image.clone()?))
    }
}
