//! Rasterize each size and subpixel phase once per font within an engine session.
mod coverage;
use super::{
    Box2, Color32, ColorImage, Font, FontArc, Frame, GlyphId, PxScale, Target, overlaps, union,
};
use std::{collections::HashMap, sync::Arc};

#[derive(Clone)]
pub(super) enum Face {
    OpenType(FontArc, [f32; 2], u32),
    Type1(Arc<stet_fonts::type1_parser::Type1Font>),
}

impl PartialEq for Face {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::OpenType(a, _, i), Self::OpenType(b, _, j)) => {
                i == j && std::ptr::eq(a.font_data(), b.font_data())
            }
            (Self::Type1(a), Self::Type1(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Face {
    pub(super) fn open(bytes: Vec<u8>, index: u32) -> Option<Self> {
        let raw = ttf_parser::Face::parse(&bytes, index).ok()?;
        let rect = raw.global_bounding_box();
        let limits = [rect.y_min, rect.y_max].map(|y| f32::from(y) / f32::from(raw.units_per_em()));
        let font = super::FontVec::try_from_vec_and_index(bytes, index).ok()?;
        Some(Face::OpenType(FontArc::new(font), limits, index))
    }

    pub(super) fn has(&self, id: GlyphId) -> bool {
        match self {
            Face::OpenType(f, ..) => id.0 != 0 && usize::from(id.0) < f.glyph_count(),
            Face::Type1(f) => f
                .encoding
                .get(usize::from(id.0))
                .is_some_and(|s| s != ".notdef"),
        }
    }
}

struct Mask {
    offset: [f32; 2],
    width: usize,
    alpha: Vec<u8>,
}

pub(super) struct Placed {
    pub(super) bounds: Box2,
    origin: [f32; 2],
    mask: Arc<Mask>,
}

impl Placed {
    pub(super) fn same_stamp(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.bounds == other.bounds
            && self.mask.alpha == other.mask.alpha
    }
}

impl PartialEq for Placed {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin && Arc::ptr_eq(&self.mask, &other.mask)
    }
}

// Font data allocations live in the same session as this cache. Do not retain
// entries across sessions or font replacements.
#[derive(Hash, PartialEq, Eq)]
struct Key {
    font: usize,
    glyph: u16,
    scale: [u32; 2],
    phase: u8,
}

#[derive(Default)]
pub(super) struct Cache(HashMap<Key, Arc<Mask>>);

impl Cache {
    pub(super) fn place(
        &mut self,
        face: &Face,
        id: GlyphId,
        scale: PxScale,
        x: f32,
        y: f32,
    ) -> Option<Placed> {
        // Match Poppler Splash's 4 horizontal phases. Fonts with tall
        // bounding boxes (including many math fonts) use integer origins.
        let (font, [lo, hi]) = match face {
            Face::OpenType(f, limits, _) => (f.font_data().as_ptr() as usize, *limits),
            Face::Type1(f) => (
                Arc::as_ptr(f) as usize,
                [f.font_bbox[1], f.font_bbox[3]].map(|y| y as f32 / 1000.),
            ),
        };
        let height = (hi * scale.y).trunc() - (lo * scale.y).trunc() + 3.;
        let phase = if height > 50. {
            0
        } else {
            ((x - x.floor()) * 4.).floor() as u8
        };
        let key = Key {
            font,
            glyph: id.0,
            scale: [scale.x.to_bits(), scale.y.to_bits()],
            phase,
        };
        let mask = if let Some(mask) = self.0.get(&key) {
            mask.clone()
        } else {
            let mask = Arc::new(coverage::render(face, id, scale, phase)?);
            let area = mask.alpha.len();
            if area <= 4096 {
                if self.0.len() >= 2048 {
                    self.0.clear();
                }
                self.0.insert(key, mask.clone());
            }
            mask
        };
        let l = x.floor() + mask.offset[0];
        let t = y.floor() + mask.offset[1];
        let bounds = [
            l,
            t,
            l + mask.width as f32,
            t + (mask.alpha.len() / mask.width) as f32,
        ];
        Some(Placed {
            bounds,
            origin: [x, y],
            mask,
        })
    }
}

pub(super) fn rule(bounds: Box2, [x, y]: [f32; 2], density: f32) -> Option<Placed> {
    let [l, t, r, b] = bounds;
    let origin = [l + x, t + y];
    let start = origin[0] * density;
    let [l, t, r, b] = [l + x, t + y, r + x, b + y].map(|v| (v * density).round());
    let width = (r - l) as usize;
    let height = ((b - t) as usize).max(1);
    if width == 0 || width > 4096 || height > 8 {
        return None;
    }
    // A horizontal stroke whose left cap is snapped right can leave
    // one or two of sixteen AA samples in the preceding column.
    let left = start.floor();
    let width = width + usize::from(left < l);
    let mut alpha = vec![255; width * height];
    if left < l {
        for row in alpha.chunks_exact_mut(width) {
            row[0] = 0;
        }
        alpha[0] = if start - left < 0.75 { 11 } else { 4 };
    }
    let mask = Arc::new(Mask {
        offset: [0., 0.],
        width,
        alpha,
    });
    Some(Placed {
        bounds: [left, t, r, t + height as f32],
        origin,
        mask,
    })
}

pub(super) fn area(t: &Target, glyphs: &[Placed], density: f32) -> Option<Box2> {
    let b = glyphs.iter().map(|g| g.bounds).reduce(union)?;
    let new = b.map(|x| x / density);
    let shift = match t.proof.as_ref().map(|p| p.shape) {
        Some(super::stock::Shape::Display(..) | super::stock::Shape::Table(..)) => 0.,
        Some(super::stock::Shape::Caption(_)) => (new[0] + new[2] - t.old[0] - t.old[2]) * 0.5,
        // An opening bracket can have over half a character of blank ink
        // on its left. Its unchanged PDF origin still has to line up.
        Some(super::stock::Shape::Paragraph(_))
            if t.proof
                .as_ref()
                .is_some_and(|p| super::same_opening(&p.before, &p.after)) =>
        {
            new[0].min(glyphs.first()?.origin[0] / density) - t.old[0]
        }
        _ => new[0] - t.old[0],
    };
    // Going from one line to two (or back) changes the left edge by
    // the first-line indent. Only allow this for a verified final paragraph.
    let indent = match t.proof.as_ref() {
        Some(p) if p.room.is_some() => match p.shape {
            super::stock::Shape::Paragraph(line) => line.indent as f32 * super::BP,
            _ => 0.,
        },
        _ => 0.,
    };
    if shift.abs() > 5. + indent || t.others.iter().any(|&w| overlaps(w, new)) {
        return None;
    }
    let (w, h) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    if w == 0 || h == 0 || w.checked_mul(h)? > 4_000_000 {
        return None;
    }
    Some(b)
}

pub(super) fn compose(t: &Target, glyphs: Vec<Placed>, density: f32) -> Option<Frame> {
    let b = area(t, &glyphs, density)?;
    Some(draw(t.old, b, glyphs, density))
}

// The page renderer accumulates alpha before compositing onto white.
// Its 8-bit division is not round-to-nearest for every product.
fn black_over(a: u8, b: u8) -> u8 {
    let (a, b) = (u16::from(a), u16::from(b));
    let p = a * b;
    (a + b - ((p + (p >> 8) + 128) >> 8)) as u8
}

pub(super) fn draw(old: Box2, b: Box2, glyphs: Vec<Placed>, density: f32) -> Frame {
    let (w, h) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    let mut image = ColorImage::filled([w, h], Color32::TRANSPARENT);
    for Placed { bounds, mask, .. } in glyphs {
        let left = (bounds[0] - b[0]) as usize;
        let top = (bounds[1] - b[1]) as usize;
        for (j, row) in mask.alpha.chunks_exact(mask.width).enumerate() {
            let k = (j + top) * w + left;
            for (p, &v) in image.pixels[k..k + mask.width].iter_mut().zip(row) {
                *p = Color32::from_black_alpha(black_over(p.a(), v));
            }
        }
    }
    Frame {
        old,
        new: b.map(|x| x / density),
        image,
        band: None,
        backed: false,
        verified_rules: Vec::new(),
    }
}

// Compare the old image using the same sequence of 8-bit blend
// operations as the renderer. A previously rounded product of all
// transparencies on white does not determine the result on a colour.
pub(super) fn layer(t: &Target, area: Box2, old: &[Placed], new: &[Placed]) -> Option<Frame> {
    let proof = t.proof.as_ref()?;
    let page = &proof.pixels;
    let paper = proof.background.as_ref()?;
    let density = t.grid.density;
    let [l, y, r, b] = area.map(|v| (v * density - 0.5).ceil() as usize);
    if page.width() != paper.width() || r > page.width() || b > page.height() || l >= r || y >= b {
        return None;
    }
    let mut base = ColorImage::filled([r - l, b - y], Color32::WHITE);
    for j in y..b {
        let dst = (j - y) * (r - l)..(j + 1 - y) * (r - l);
        base.pixels[dst].copy_from_slice(paper.span(j, l..r)?);
    }
    let draw = |image: &mut ColorImage, marks: &[Placed]| -> Option<()> {
        for g in marks {
            let [gx, gy, ex, ey] = g.bounds.map(|v| v as usize);
            if gx < l || gy < y || ex > r || ey > b {
                return None;
            }
            for (j, row) in g.mask.alpha.chunks_exact(g.mask.width).enumerate() {
                let at = (gy - y + j) * (r - l) + gx - l;
                let under = paper.span(gy + j, gx..ex)?;
                let [x0, y0, x1, y1] = paper.bounds;
                for (i, (p, &a)) in image.pixels[at..at + row.len()]
                    .iter_mut()
                    .zip(row)
                    .enumerate()
                {
                    if a == 0 {
                        continue;
                    }
                    let f = |c| (u16::from(c) * (255 - u16::from(a)) / 255) as u8;
                    if under[i] == Color32::WHITE {
                        let grey = 255 - black_over(255 - p.r(), a);
                        // Inside a transformed image its own white pixels can
                        // look just like blank paper. Accept only agreement.
                        if (x0..x1).contains(&(gx + i))
                            && (y0..y1).contains(&(gy + j))
                            && grey != f(p.r())
                        {
                            return None;
                        }
                        *p = Color32::from_gray(grey);
                    } else {
                        *p = Color32::from_rgb(f(p.r()), f(p.g()), f(p.b()));
                    }
                }
            }
        }
        Some(())
    };
    let mut prior = base.clone();
    draw(&mut prior, old)?;
    for (j, row) in prior.pixels.chunks_exact(r - l).enumerate() {
        let offset = (j + y) * page.width() + l;
        if row != &page.pixels[offset..offset + r - l] {
            return None;
        }
    }
    draw(&mut base, new)?;
    let region = [l, y, r, b].map(|n| n as f32 / density);
    Some(Frame {
        old: region,
        new: region,
        backed: true,
        band: None,
        image: base,
        verified_rules: Vec::new(),
    })
}
