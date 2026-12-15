//! Infer the possible initial device offsets from the entire original
//! paragraph. XDV lengths are scaled points, PDF coordinates here use
//! units of 1e-8 bp (four decimals in Tf times four in Type 1 widths).
use super::{Edition, Layout, Mark, Proof, ink};
use ab_glyph::Font;
use std::{collections::HashMap, sync::Arc};

const SP: f64 = 65781.76;
const Q: f64 = 100_000_000.;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Glyph {
    font: usize,
    x: i64,
    y: i64,
    size: i64,
    // Width in ten-thousandths of the em.
    width: i64,
    advance: i64,
    restart: bool,
}

impl Glyph {
    // A classic font has separate TFM advances in scaled points and
    // charstring widths in the PDF. An XDV native font supplies both.
    pub(super) fn new(
        mark: &Mark,
        x: i64,
        y: i64,
        restart: bool,
        classic: Option<(i64, i64)>,
    ) -> Option<Self> {
        let size = (f64::from(mark.em[0]) * SP).round() as i64;
        let (font, width, advance) = match &mark.font {
            ink::Face::OpenType(f, _, index) => {
                // xdvipdfmx truncates the raw hmtx advance in sp for DVI
                // bookkeeping, but rounds the CIDFontType2 PDF width separately.
                let units = f64::from(f.units_per_em()?);
                let raw = f64::from(f.h_advance_unscaled(mark.id));
                let width = raw * 1000. / units;
                if width < 0.5 || mark.em[0] != mark.em[1] {
                    return None;
                }
                if width.fract() != 0. {
                    ttf_parser::RawFace::parse(f.font_data(), *index)
                        .ok()?
                        .table(ttf_parser::Tag::from_bytes(b"glyf"))?;
                }
                let advance = (size as f64 * (raw / units)) as i64;
                (
                    f.font_data().as_ptr() as usize,
                    width.round() as i64 * 10,
                    advance,
                )
            }
            ink::Face::Type1(f) => {
                let (width, advance) = classic?;
                (Arc::as_ptr(f) as usize, width, advance)
            }
        };
        Some(Self {
            font,
            x,
            y,
            size,
            width,
            advance,
            restart,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct State {
    // The driver's reference point is base + the unknown initial bias.
    base: i64,
    offset: i64,
    origin: i64,
    next: i64,
    drawn: i64,
}

// The PDF reader sees Tf at four decimal places, even when the DVI
// driver used the full scaled-point size to compute its next position.
fn printed_size(size: i64) -> i64 {
    let bp = size as f64 * (1. / SP);
    bp as i64 * 10_000 + (bp.fract() * 10_000. + 0.5) as i64
}

impl State {
    // A new text object starts relative to the one-inch XDV page origin.
    fn page(left: i64) -> Self {
        Self {
            base: -left,
            offset: 0,
            origin: 72 * 100_000_000,
            next: 0,
            drawn: 0,
        }
    }

    fn moved(self, td: i64, printed: i64) -> Self {
        let base = self.base + crate::typeset::xdv::to_sp(td);
        let origin = self.origin + printed * 100_000;
        Self {
            base,
            offset: 0,
            origin,
            next: origin,
            drawn: origin,
        }
    }

    fn place(mut self, glyph: Glyph, kern: i64) -> Self {
        let scale = printed_size(glyph.size);
        self.drawn = self.next - kern * 10 * scale;
        self.next = self.drawn + glyph.width * scale;
        self.offset -= (kern as f64 * (glyph.size as f64 / 1000.)) as i64;
        self.offset += glyph.advance;
        self
    }

    fn first(g: Glyph, origin: i64) -> Self {
        Self {
            base: g.x,
            offset: 0,
            origin,
            next: origin,
            drawn: origin,
        }
        .place(g, 0)
    }

    fn step(self, a: Glyph, b: Glyph, bias: i64) -> Self {
        let gap = self.base + bias + self.offset - b.x;
        if a.font == b.font
            && a.size == b.size
            && (a.y - b.y).abs() <= 66
            && gap.abs() <= 3 * b.size
        {
            return self.place(b, gap * 1000 / b.size);
        }
        // Td moves the line origin. Its old horizontal component does
        // not include widths/kerns of glyphs since the previous Td.
        self.shift(b, bias)
    }

    fn shift(self, b: Glyph, bias: i64) -> Self {
        let dx = b.x - self.base - bias;
        // 0.001 bp = 205568 / 3125 sp. At an exact half, preserve the
        // driver's binary conversion and its two different rounding rules.
        let (td, printed) = if dx.abs() % 205568 == 102784 {
            let bp = dx as f64 * (1. / SP);
            let digits = bp.abs() as i64 * 1000 + (bp.abs().fract() * 1000. + 0.5) as i64;
            ((bp / 0.001 + 0.5).floor() as i64, dx.signum() * digits)
        } else {
            let td = (dx * 3125 + 102784).div_euclid(205568);
            (td, td)
        };
        self.moved(td, printed).place(b, 0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Span {
    lo: i64,
    hi: i64,
    state: State,
}

impl Span {
    // The bias is an integer in [-33,33]. The transition is constant
    // between successive crossings of a TJ or Td rounding threshold.
    fn advance(self, a: Glyph, b: Glyph, out: &mut Vec<Self>) {
        let step = |bias| self.state.step(a, b, bias);
        let mut lo = self.lo;
        let last = step(self.hi);
        loop {
            let state = step(lo);
            if state == last {
                out.push(Self {
                    lo,
                    hi: self.hi,
                    state,
                });
                return;
            }
            let mut hi = lo;
            while step(hi + 1) == state {
                hi += 1;
            }
            out.push(Self { lo, hi, state });
            lo = hi + 1;
        }
    }
}

struct Candidates {
    spans: Vec<Span>,
    buffer: Vec<Span>,
}

impl Candidates {
    fn step(&mut self, a: Glyph, b: Glyph) {
        self.buffer.clear();
        for &s in &self.spans {
            s.advance(a, b, &mut self.buffer);
        }
        std::mem::swap(&mut self.buffer, &mut self.spans);
        self.merge();
    }

    fn merge(&mut self) {
        self.spans.dedup_by(|b, a| {
            if a.hi + 1 == b.lo && a.state == b.state {
                a.hi = b.hi;
                true
            } else {
                false
            }
        });
    }

    fn filter(&mut self, x: f64) {
        self.spans
            .retain(|s| ((s.state.drawn as f64) / Q - x).abs() < 0.00015);
    }

    fn phase(&self, scale: f64) -> Option<i64> {
        let quantize = |s: &Span| (s.state.drawn as f64 / Q * scale * 4.).floor() as i64;
        let phase = quantize(self.spans.first()?);
        self.spans
            .iter()
            .all(|s| quantize(s) == phase)
            .then_some(phase)
    }
}

type Key = [u32; 4];

impl Mark {
    pub(super) fn set_xdv(&mut self, x: i64, y: i64, restart: bool, classic: Option<(i64, i64)>) {
        self.device = Glyph::new(self, x, y, restart, classic);
        let sp = (f64::from(self.em[0]) * SP).round() as i64;
        self.em = [printed_size(sp) as f32 / 10_000.; 2];
    }

    fn key(&self) -> Key {
        [self.x, self.y, self.em[0], self.em[1]].map(f32::to_bits)
    }
}

// A graphic ends the PDF text block. Unsupported characters also
// interrupt inference, even if the following font is familiar.
fn connected(a: &Mark, b: &Mark) -> bool {
    a.device.is_some() && b.device.is_some_and(|g| !g.restart)
}

struct Bias {
    origin: i64,
    font: usize,
    offsets: Vec<(i64, i64)>,
}

impl Bias {
    fn reset(g: Glyph, prior: State) -> Self {
        let start = prior.shift(g, 0);
        let bias = start.base - g.x;
        Self {
            origin: start.origin,
            font: g.font,
            offsets: vec![(bias, bias)],
        }
    }

    fn start(&self, g: Glyph) -> Candidates {
        let state = State::first(g, self.origin);
        Candidates {
            spans: self
                .offsets
                .iter()
                .map(|&(lo, hi)| Span { lo, hi, state })
                .collect(),
            buffer: Vec::new(),
        }
    }

    fn learn(marks: &[Mark], points: &[[f32; 2]], left: Option<State>) -> Option<Self> {
        let mut prev = marks.first()?.device?;
        let mut bias = if let Some(left) = left {
            Self::reset(prev, left)
        } else {
            let origin = (f64::from(points.first()?[0]) * 1000.).round() as i64 * 100_000;
            Self {
                origin,
                font: prev.font,
                offsets: vec![(-33, 33)],
            }
        };
        let mut d = bias.start(prev);
        for (i, (mark, &[x, _])) in marks.iter().zip(points).enumerate() {
            let g = mark.device?;
            if i > 0 {
                d.step(prev, g);
            }
            d.filter(f64::from(x));
            if d.spans.is_empty() {
                return None;
            }
            prev = g;
        }
        bias.offsets = d.spans.iter().map(|s| (s.lo, s.hi)).collect();
        Some(bias)
    }

    fn predict(&self, marks: &mut [Mark], left: f32, density: f64) {
        let Some(mut prev) = marks[0].device else {
            return;
        };
        if prev.font != self.font {
            return;
        }
        let mut device = self.start(prev);
        for (i, mark) in marks.iter_mut().enumerate() {
            let Some(g) = mark.device else {
                break;
            };
            if i > 0 {
                device.step(prev, g);
            }
            prev = g;
            // Use a bin center only when every surviving device offset
            // gives the same quarter-pixel phase.
            if let Some(p) = device.phase(density) {
                let x = ((p as f64 + 0.5) * 0.25 / density) as f32 - left;
                if (x - mark.x).abs() < 0.10 {
                    mark.x = x;
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Positions {
    rows: HashMap<u32, f32>,
    points: HashMap<Key, Option<f32>>,
    starts: HashMap<Key, Bias>,
    column: Option<i64>,
    first: Option<State>,
    left: f32,
    density: f64,
}

impl Layout {
    pub(super) fn remember(&self, proof: &Proof, left: f32) -> Positions {
        // Rounding the raster scale to f32 before selecting a quarter-pixel
        // can put an otherwise exact PDF position in the adjacent bin.
        let [w, h] = proof.size;
        let mut pos = Positions {
            left,
            density: Edition::RASTER_EDGE as f64 / f64::from(w.max(h)),
            ..Positions::default()
        };
        for (mark, &[x, _]) in self.marks.iter().zip(&proof.glyphs) {
            pos.points
                .entry(mark.key())
                .and_modify(|v| *v = None)
                .or_insert(Some(x - left));
        }
        let initial = proof.column.and_then(|left| {
            if proof.starts_page {
                Some(State::page(left))
            } else {
                proof.prior_line.map(|before| State {
                    base: before.sp - left,
                    origin: before.milli * 100_000,
                    ..State::page(left)
                })
            }
        });
        let mut offset = 0;
        let mut failed = false;
        for run in self.marks.chunk_by(connected) {
            let first = offset;
            offset += run.len();
            let Some(g) = run[0].device else {
                continue;
            };
            let key = run[0].key();
            if pos.points[&key].is_none() {
                continue;
            }
            let points = &proof.glyphs[first..offset];
            let start = if g.restart {
                proof.column.map(State::page)
            } else {
                initial.filter(|_| first == 0)
            };
            if let Some(start) = start {
                if let Some(bias) = Bias::learn(run, points, Some(start)) {
                    pos.column = proof.column;
                    if first == 0 {
                        pos.first = Some(start);
                    }
                    pos.starts.insert(key, bias);
                    continue;
                }
                failed = true;
            }
            if run.len() > 1
                && let Some(bias) = Bias::learn(run, points, None)
            {
                pos.starts.insert(key, bias);
            }
        }
        if failed {
            pos.column = None;
        }
        pos
    }

    // Relative PDF text moves round independently in a fragment. A tiny
    // difference can place an entire line on the other side of a pixel.
    // Retain the printed baseline only for an unchanged worker coordinate.
    pub(super) fn pdf_rows(&self, proof: &Proof, top: f32) -> Positions {
        let mut pos = Positions::default();
        for (g, &[_, y]) in self.marks.iter().zip(&proof.glyphs) {
            let actual = y - top;
            if pos
                .rows
                .insert(g.y.to_bits(), actual)
                .is_some_and(|v| v != actual)
            {
                return Positions::default();
            }
        }
        pos
    }

    pub(super) fn adjust(&mut self, pos: &Positions) {
        if !pos.rows.is_empty() {
            for g in &mut self.marks {
                if let Some(&y) = pos.rows.get(&g.y.to_bits()) {
                    g.y = y;
                }
            }
        }
        if pos.points.is_empty() {
            return;
        }
        for (i, run) in self.marks.chunk_by_mut(connected).enumerate() {
            let key = run[0].key();
            let reset = run[0].device.and_then(|g| {
                let start = if g.restart {
                    pos.column.map(State::page)
                } else {
                    pos.first.filter(|_| i == 0)
                };
                start.map(|s| Bias::reset(g, s))
            });
            for g in &mut *run {
                if let Some(Some(x)) = pos.points.get(&g.key()) {
                    g.x = *x;
                }
            }
            if let Some(bias) = reset.as_ref().or_else(|| pos.starts.get(&key)) {
                bias.predict(run, pos.left, pos.density);
            }
        }
    }
}
