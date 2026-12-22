//! Rasterize each size and subpixel phase once per font within an engine session.
mod coverage;
use super::{
    Box2, Color32, ColorImage, Font, FontArc, Frame, GlyphId, PxScale, Surface, Target, overlaps,
    union,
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
        let font = super::FontVec::try_from_vec_and_index(bytes, index).ok()?;
        Self::opentype(FontArc::new(font), index)
    }

    fn opentype(font: FontArc, index: u32) -> Option<Self> {
        let raw = ttf_parser::Face::parse(font.font_data(), index).ok()?;
        let rect = raw.global_bounding_box();
        let limits = [rect.y_min, rect.y_max].map(|y| f32::from(y) / f32::from(raw.units_per_em()));
        Some(Face::OpenType(font, limits, index))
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

/// Share the editor's loaded faces with the same coverage rasterizer used
/// for live TeX. All advances here are in ems, independent of UI scale.
pub(crate) struct PaperFonts(Vec<Face>);

impl PaperFonts {
    pub(crate) fn new(fonts: &'static eframe::egui::FontDefinitions) -> Self {
        let names = &fonts.families[&eframe::egui::FontFamily::Name("paper".into())];
        Self(
            names
                .iter()
                .filter_map(|name| {
                    let data = &fonts.font_data[name];
                    let f =
                        ab_glyph::FontRef::try_from_slice_and_index(&data.font, data.index).ok()?;
                    Face::opentype(FontArc::new(f), data.index)
                })
                .collect(),
        )
    }

    fn glyph(&self, c: char) -> Option<(&Face, GlyphId, f32)> {
        self.0.iter().find_map(|face| {
            let Face::OpenType(font, ..) = face else {
                return None;
            };
            let id = font.glyph_id(c);
            (id.0 != 0).then_some((face, id, font.h_advance_unscaled(id) / font.units_per_em()?))
        })
    }

    pub(crate) fn width(&self, text: &str) -> Option<f32> {
        text.chars().map(|c| Some(self.glyph(c)?.2)).sum()
    }

    // Stop at the end of the line even for a book-length clipboard.
    pub(crate) fn fits(&self, text: &str, mut room: f32) -> bool {
        text.chars().all(|c| {
            self.glyph(c).is_some_and(|(_, _, advance)| {
                room -= advance;
                room >= 0.
            })
        })
    }

    pub(crate) fn insert(
        &self,
        text: &str,
        em: f32,
        [mut x, y]: [f32; 2],
    ) -> Option<(Frame, Vec<f32>)> {
        let mut cache = Cache::default();
        let mut placed = Vec::new();
        let mut advances = Vec::new();
        for c in text.chars() {
            let (face, id, width) = self.glyph(c)?;
            if !c.is_whitespace() {
                placed.push(cache.place(face, id, PxScale::from(em), x, y)?);
            }
            advances.push(width * em);
            x += width * em;
        }
        let area = placed.iter().map(|g| g.bounds).reduce(union)?;
        Some((draw(area, area, placed, 1.)?, advances))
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
    fn samples(&self, [x, y]: [i32; 2]) -> impl Iterator<Item = ((usize, usize), u8)> {
        let l = self.bounds[0] as i32 + x;
        let t = self.bounds[1] as i32 + y;
        let w = self.mask.width;
        self.mask.alpha.iter().enumerate().map(move |(i, &a)| {
            (
                ((l + (i % w) as i32) as usize, (t + (i / w) as i32) as usize),
                a,
            )
        })
    }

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
pub(super) struct Cache {
    masks: HashMap<Key, Arc<Mask>>,
    bytes: usize,
}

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
        let mask = if let Some(mask) = self.masks.get(&key) {
            mask.clone()
        } else {
            let mask = Arc::new(coverage::render(face, id, scale, phase)?);
            // Account for the whole cache in page-sized units. A large
            // glyph can be reused just like a run of small characters.
            let size = mask.alpha.len() + size_of::<Mask>() + size_of::<(Key, Arc<Mask>)>();
            if self.bytes + size > super::Edition::RASTER_EDGE.pow(2) {
                self.masks.clear();
                self.bytes = 0;
            }
            self.bytes += size;
            self.masks.insert(key, mask.clone());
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

fn pixels<T: Copy>(width: usize, height: usize, fill: T) -> Option<Vec<T>> {
    let n = width.checked_mul(height)?;
    let mut data = Vec::new();
    data.try_reserve_exact(n).ok()?;
    data.resize(n, fill);
    Some(data)
}

pub(super) fn rule(bounds: Box2, [x, y]: [f32; 2], density: f32, xdv: bool) -> Option<Placed> {
    let [l, t, r, b] = bounds;
    let origin = [l + x, t + y];
    // The PDF decoder supplies horizontal strokes. xdvipdfmx's
    // pdf_dev_set_rule fills a rectangle above 5 bp and otherwise
    // strokes along the longer axis, starting at the bottom left.
    let solid = xdv && (r - l).min(b - t) > 5.;
    let vertical = xdv && b - t >= r - l;
    let raw = [l + x, t + y, r + x, b + y].map(|v| v * density);
    let [l, t, r, b] = raw.map(f32::round);
    let gap = if vertical { raw[3] - b } else { l - raw[0] };
    let cap = !solid && gap > 0.;
    let left = if cap && !vertical { l - 1. } else { l };
    let width = ((r - left) as usize).max(usize::from(vertical));
    let height = ((b - t) as usize)
        .max(usize::from(!vertical))
        .checked_add(usize::from(cap && vertical))?;
    if width == 0 || height == 0 {
        return None;
    }
    let mut alpha = pixels(width, height, 255)?;
    // A snapped start cap can leave one or two of sixteen AA samples.
    if cap {
        let sample = if gap > 0.25 { 11 } else { 4 };
        if vertical {
            let last = alpha.len() - width;
            alpha[last..].fill(0);
            alpha[last] = sample;
        } else {
            for row in alpha.chunks_exact_mut(width) {
                row[0] = 0;
            }
            alpha[0] = sample;
        }
    }
    let mask = Arc::new(Mask {
        offset: [0., 0.],
        width,
        alpha,
    });
    Some(Placed {
        bounds: [left, t, left + width as f32, t + height as f32],
        origin,
        mask,
    })
}

// A radical's bar can gain or lose a pixel in thickness across a page
// break. Remove its own samples, preserving overlapping ink on the cap.
pub(super) fn move_rule(
    image: &mut ColorImage,
    bounds: Box2,
    copied: [i32; 2],
    origin: [f32; 2],
    density: f32,
) {
    let (Some(before), Some(after)) = (
        rule(bounds, [0.; 2], density, false),
        rule(bounds, origin, density, false),
    ) else {
        return;
    };
    let inside = |(x, y): (usize, usize)| x < image.width() && y < image.height();
    if !after.samples([0; 2]).all(|(p, _)| inside(p))
        || !before
            .samples(copied)
            .all(|(p, a)| inside(p) && (a < 255 || image[p] == Color32::BLACK))
    {
        return;
    }
    for (p, a) in before.samples(copied) {
        if image[p] == Color32::from_gray(255 - a) {
            image[p] = Color32::WHITE;
        }
    }
    for (p, a) in after.samples([0; 2]) {
        image[p] = Color32::from_gray(255 - black_over(255 - image[p].r(), a));
    }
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
    if w == 0 || h == 0 {
        return None;
    }
    Some(b)
}

pub(super) fn compose(t: &Target, glyphs: Vec<Placed>, density: f32) -> Option<Frame> {
    let b = area(t, &glyphs, density)?;
    draw(t.old, b, glyphs, density)
}

// The page renderer accumulates alpha before compositing onto white.
// Its 8-bit division is not round-to-nearest for every product.
fn black_over(a: u8, b: u8) -> u8 {
    let (a, b) = (u16::from(a), u16::from(b));
    let p = a * b;
    (a + b - ((p + (p >> 8) + 128) >> 8)) as u8
}

pub(super) fn draw(old: Box2, b: Box2, glyphs: Vec<Placed>, density: f32) -> Option<Frame> {
    render(old, b, glyphs, density, Surface::Overlay)
}

pub(super) fn column(b: Box2, glyphs: Vec<Placed>, density: f32) -> Option<Frame> {
    render(b.map(|v| v / density), b, glyphs, density, Surface::Column)
}

fn render(
    old: Box2,
    b: Box2,
    glyphs: Vec<Placed>,
    density: f32,
    surface: Surface,
) -> Option<Frame> {
    let (w, h) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    let paper = surface == Surface::Column;
    let blank = if paper {
        Color32::WHITE
    } else {
        Color32::TRANSPARENT
    };
    let mut image = ColorImage::new([w, h], pixels(w, h, blank)?);
    for Placed { bounds, mask, .. } in glyphs {
        let left = (bounds[0] - b[0]) as usize;
        let top = (bounds[1] - b[1]) as usize;
        if left.checked_add(mask.width)? > w || top.checked_add(mask.alpha.len() / mask.width)? > h
        {
            return None;
        }
        for (j, row) in mask.alpha.chunks_exact(mask.width).enumerate() {
            let k = (j + top) * w + left;
            for (p, &v) in image.pixels[k..k + mask.width].iter_mut().zip(row) {
                *p = if paper {
                    Color32::from_gray(255 - black_over(255 - p.r(), v))
                } else {
                    Color32::from_black_alpha(black_over(p.a(), v))
                };
            }
        }
    }
    Some(Frame {
        old,
        new: b.map(|x| x / density),
        image: image.into(),
        band: None,
        surface,
        verified_rules: Vec::new(),
    })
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
        surface: Surface::OverImage,
        band: None,
        image: base.into(),
        verified_rules: Vec::new(),
    })
}
