//! The shipped line boxes are the reusable part of a page. Keep the old
//! proof immutable, even across a burst of edits or an undo.
mod breaks;
use super::{ColorImage, Edition, Frame, Layout, Run, Shape, Target, ink};
use crate::typeset::edition::vertical::{Gap, Measure};
use crate::typeset::edition::{Column, Row};
use crate::typeset::live::{BP, Color32, PageNeed};
use std::{ops::RangeInclusive, sync::Arc};

pub(in crate::typeset::live) struct Flow {
    pub doc: Arc<Edition>,
    pub lines: RangeInclusive<(usize, usize)>,
    pub after_display: bool,
    pub next: [Option<Arc<ColorImage>>; 2],
    pub parts: Vec<Target>,
}

#[derive(Default)]
pub(super) struct Cache {
    pub(super) ink: ink::Cache,
    following: Option<Following>,
}

// A line gained near the top of one page can move a whole facing page.
// Subsequent letters often have exactly the same effect on that page.
struct Following {
    doc: std::sync::Weak<Edition>,
    start: (usize, usize),
    page: usize,
    column: usize,
    width: i32,
    leading: i32,
    top: usize,
    lines: Vec<((usize, usize), i32)>,
    frame: Frame,
}

pub(super) struct Spacing {
    pub(super) leading: i32,
    skip: i32,
    limit: i32,
    top: i32,
    par: i32,
    flush: bool,
}

// Each display has an extra skip and a penalty on both sides, in addition
// to normal baseline glue. TeX chooses the short skips from the last line.
#[derive(Clone, Copy)]
pub(super) struct Display {
    pub(super) row: usize,
    pub(super) skips: [Gap; 2],
}

impl Display {
    pub(super) fn read(trace: &[String], count: usize) -> Option<Self> {
        let row = trace
            .iter()
            .find_map(|s| s.strip_prefix("V "))?
            .parse::<usize>()
            .ok()?;
        if row == 0 || row >= count {
            return None;
        }
        let mut list = trace.iter().rev();
        for _ in 1..row {
            list.find(|s| s.starts_with("B "))?;
        }
        let mut skip = || {
            list.find(|s| s.starts_with("B "))?;
            let cost = list.next()?.strip_prefix("P ")?.parse().ok()?;
            let mut glue = list.next()?.strip_prefix("G ")?.split(',');
            Some(Gap {
                space: glue.next()?.parse().ok()?,
                grow: glue.next()?.parse().ok()?,
                shrink: glue.next()?.parse().ok()?,
                cost,
                ..Gap::default()
            })
        };
        Some(Self {
            row,
            skips: [skip()?, skip()?],
        })
    }
}

fn same_baselines(ys: &[i32], rows: &[Row]) -> bool {
    ys.len() == rows.len() && ys.iter().zip(rows).all(|(y, r)| (y - r.y).abs() <= 16)
}

impl Spacing {
    pub(super) fn metrics(line: &str) -> Option<Self> {
        let mut values = line.strip_prefix("M ")?.split(',').map(str::parse::<i32>);
        Some(Self {
            leading: values.next()?.ok()?,
            skip: values.next()?.ok()?,
            limit: values.next()?.ok()?,
            top: values.next()?.ok()?,
            par: values.next()?.ok()?,
            flush: values.next()?.ok()? == 1,
        })
    }

    pub(super) fn read(
        trace: &[String],
        count: usize,
        next: Option<i32>,
    ) -> Option<(Self, Vec<Row>)> {
        let spacing = Self::metrics(trace.first()?)?;
        // TeX pops the bottom line first. Start at the recorded bottom of
        // the vbox, in PDF or XDV space. This also works when a leading
        // LuaTeX-ja whatsit prevents \lastnodetype from reaching the top.
        let mut rows = Vec::new();
        let mut y = trace
            .iter()
            .find_map(|s| s.strip_prefix("Y "))?
            .parse::<i32>()
            .ok()?;
        for token in trace {
            if let Some(s) = token.strip_prefix("B ") {
                let (h, d) = s.split_once(',')?;
                let height = h.parse().ok()?;
                let depth = d.parse().ok()?;
                y -= depth;
                rows.push(Row {
                    end: (usize::MAX, usize::MAX),
                    y,
                    height,
                    depth,
                });
                y -= height;
            } else if let Some(s) = token.strip_prefix("G ") {
                y -= s.split_once(',')?.0.parse::<i32>().ok()?;
            } else if let Some(s) = token.strip_prefix("K ") {
                y -= s.parse::<i32>().ok()?;
            }
        }
        if rows.len() != count + usize::from(next.is_some_and(|h| h > 0)) {
            return None;
        }
        rows.reverse();
        rows.truncate(count);
        let mut breaks = trace
            .iter()
            .filter_map(|s| s.strip_prefix("N ")?.parse::<usize>().ok())
            .peekable();
        let mut end = usize::MAX;
        for (i, row) in rows.iter_mut().enumerate() {
            if breaks.peek() == Some(&i) {
                end -= 1;
                breaks.next();
            }
            row.end.1 = end;
        }
        Some((spacing, rows))
    }

    // The class may have changed the leading or paragraph skip. Try the
    // baseline distances actually shipped, excluding tall lines. Accept
    // the inferred values only when they reproduce the entire column.
    fn fit(&mut self, column: &Column, last: bool, infer: bool) -> bool {
        let rows = &column.rows;
        let fits = |s: &Self| same_baselines(&s.compose(column, rows, last, None), rows);
        if fits(self) {
            return true;
        }
        if !infer {
            return false;
        }
        let distance = |same| {
            rows.windows(2).find_map(|w| {
                let (a, b) = (w[0], w[1]);
                let dy = b.y - a.y;
                ((a.end == b.end) == same && dy > a.depth + b.height + self.skip).then_some(dy)
            })
        };
        let leading = distance(true).unwrap_or(self.leading);
        // A custom book class may have both a different topskip and a
        // flush bottom. Test that model on every original line before
        // changing the number of paragraph gaps sharing the free space.
        if let Some(first) = rows.first()
            && !last
            && rows
                .last()
                .is_some_and(|r| r.y == column.top + column.height)
        {
            let book = Self {
                leading,
                top: first.y - column.top,
                flush: true,
                ..*self
            };
            if fits(&book) {
                *self = book;
                return true;
            }
        }
        let par = distance(false).map_or(self.par, |dy| dy - leading);
        let candidate = Self {
            leading,
            par,
            ..*self
        };
        if par < 0 || !fits(&candidate) {
            return false;
        }
        *self = candidate;
        true
    }

    pub(super) fn step(&self, depth: i32, height: i32) -> i32 {
        let boxes = depth + height;
        if self.leading - boxes < self.limit {
            boxes + self.skip
        } else {
            self.leading
        }
    }

    // Interline glue switches to lineskip at tall boxes. A flush page
    // shares its remainder across paragraph boundaries, including those
    // above the edit. Accumulate in sp and round only the cumulative glue.
    fn compose(
        &self,
        column: &Column,
        rows: &[Row],
        last: bool,
        display: Option<(&Display, usize)>,
    ) -> Vec<i32> {
        let mut y = column.top + self.top.max(rows[0].height);
        let bottom = column.top + column.height;
        let mut positions = vec![y];
        let mut springs = 0_i64;
        for pair in rows.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            y += self.step(a.depth, b.height);
            if a.end != b.end {
                y += self.par;
            }
            let skip = display.and_then(|(d, offset)| {
                d.skips.get((offset + positions.len()).checked_sub(d.row)?)
            });
            if let Some(g) = skip {
                y += g.space;
            }
            if y > bottom + 8 {
                if skip.is_some_and(|g| g.cost >= 10000) && positions.len() > 1 {
                    positions.pop();
                    springs -= i64::from(rows[positions.len() - 1].end != a.end);
                }
                break;
            }
            springs += i64::from(a.end != b.end);
            positions.push(y);
        }
        let space = bottom - *positions.last().unwrap();
        if self.flush && springs > 0 && (!last || positions.len() < rows.len()) && space > 0 {
            let mut used = 0;
            for (y, pair) in positions.iter_mut().skip(1).zip(rows.windows(2)) {
                used += i64::from(pair[0].end != pair[1].end);
                *y += ((i64::from(space) * used + springs / 2) / springs) as i32;
            }
        }
        positions
    }
}

fn pixel(sp: i32, density: f32) -> i32 {
    (sp as f64 / 65781.76 * f64::from(density)).floor() as i32
}

// The PDF drivers normally emit three fractional bp digits. At a pixel
// boundary the printed baseline and the unrounded SyncTeX value can
// fall on opposite sides of the scanline.
fn baseline_pixel(sp: i32, density: f32) -> i32 {
    let printed = (f64::from(sp) / 65781.76 * 1000.).round() / 1000.;
    (printed * f64::from(density)).floor() as i32
}

struct Sheet<'a> {
    column: Column,
    pixels: &'a ColorImage,
    paint: Option<&'a crate::typeset::paint::Paint>,
    left: usize,
    top: usize,
    width: usize,
    last: bool,
    cuts: Vec<usize>,
    mixed: bool,
    measure: Option<&'a Measure>,
}

struct Block<'a> {
    target: &'a Target,
    layout: &'a Layout,
    base: Option<&'a super::Base>,
    lines: &'a RangeInclusive<(usize, usize)>,
    measured: Vec<Row>,
    skip: usize,
    original: usize,
    start: usize,
}

impl Block<'_> {
    fn incoming(&self) -> &[Row] {
        &self.measured[self.skip..]
    }

    fn old_trailing_skip(&self) -> Option<Gap> {
        let display = self.base?.layout.display?;
        (display.row + 1 == self.target.rows).then_some(display.skips[1])
    }
}

impl<'a> Sheet<'a> {
    fn read(
        mut column: Column,
        measure: Option<&'a Measure>,
        pixels: &'a ColorImage,
        paint: Option<&'a crate::typeset::paint::Paint>,
        spacing: &mut Spacing,
        density: f32,
        last: bool,
        edit: Option<&RangeInclusive<(usize, usize)>>,
    ) -> Option<Self> {
        // The old page must explain itself before its lines are reused.
        // A missing float, footnote or custom skip will change these baselines.
        let rows = &column.rows;
        let mixed = !spacing.fit(&column, last, edit.is_some());
        if mixed && measure.is_none() {
            // Freeze the prefix of a mixed page. A heading or a list
            // before the edit need not obey the body spacing model.
            let lines = edit?;
            let start = rows.iter().position(|r| lines.contains(&r.end))?;
            let anchor = rows[start];
            // The raster can begin above the TeX height. Include the
            // near half of the interline gap, even on the first text row.
            let above = rows[..start].last().map_or(column.top, |r| r.y + r.depth);
            let edge = anchor.y - anchor.height;
            let top = edge - (edge - above.max(anchor.y - spacing.leading)).max(0) / 2;
            column.height -= top - column.top;
            column.top = top;
            column.rows.drain(..start);
        }
        let pad = pixel(spacing.leading.min(column.padding), density);
        let left = usize::try_from(pixel(column.x, density) - pad).ok()?;
        let top = usize::try_from(pixel(column.top, density)).ok()?;
        let width = (pixel(column.width, density) + 2 * pad) as usize;
        if left + width > pixels.width() || top >= pixels.height() || width == 0 {
            return None;
        }
        let mut sheet = Self {
            column,
            pixels,
            paint,
            left,
            top,
            width,
            last,
            cuts: vec![top],
            mixed,
            measure,
        };
        for pair in sheet.column.rows.windows(2) {
            let a = pixel(pair[0].y + pair[0].depth, density);
            let b = pixel(pair[1].y - pair[1].height, density);
            let mid = (a + b) / 2;
            // Look for the closest clear scanline, starting at the middle.
            let clear = |&y: &i32| {
                sheet
                    .line(y as usize)
                    .is_some_and(|s| s.iter().all(|&c| c == Color32::WHITE))
            };
            let cut = if clear(&mid) {
                mid
            } else {
                (a - 1..=b + 1)
                    .filter(clear)
                    .min_by_key(|y| (y - mid).abs())
                    .unwrap_or(mid)
            };
            sheet.cuts.push(cut as usize);
        }
        let last = sheet.column.rows.last()?;
        let mut bottom = (pixel(last.y + last.depth, density) + 3) as usize;
        if measure.is_some() {
            // A PDF link border may descend below the line's TeX depth.
            let limit = bottom + pixel(spacing.leading, density) as usize / 2;
            bottom = (bottom..limit).find(|&y| {
                sheet
                    .line(y)
                    .is_some_and(|s| s.iter().all(|&c| c == Color32::WHITE))
            })? + 1;
        }
        sheet.cuts.push(bottom);
        Some(sheet)
    }

    // Preserve display equations, tags and their internal spacing as a
    // group. The last group can use the slack above it to stay on page.
    fn anchored(&self, blocks: &[Block<'_>], spacing: &Spacing) -> Option<Vec<i32>> {
        let old = &self.column.rows;
        let bottom = self.column.top + self.column.height;
        let mut ys = Vec::new();
        let mut delta = 0;
        for (k, block) in blocks.iter().enumerate() {
            let incoming = block.incoming();
            let first = old[block.original].y + delta;
            let origin = incoming.first()?.y;
            ys.extend(incoming.iter().map(|r| first + (r.y - origin)));
            let mut floor = ys.last()? + incoming.last()?.depth;
            if floor > bottom {
                return None;
            }
            let end = block.original + block.target.rows;
            let stop = blocks.get(k + 1).map_or(old.len(), |b| b.original);
            // An extra descender consumes interline glue, not another
            // descender's worth of page height. Keep explicit skips intact.
            let prev = old[end - 1];
            let old_skip = block.old_trailing_skip().map_or(0, |g| g.space);
            let new_skip = block
                .layout
                .display
                .filter(|d| d.row + 1 == incoming.len())
                .map_or(0, |d| d.skips[1].space);
            delta = if let Some(next) = old.get(end)
                && (next.y
                    - prev.y
                    - spacing.step(prev.depth, next.height)
                    - spacing.par
                    - old_skip)
                    .abs()
                    <= 16
            {
                ys.last()? - prev.y + spacing.step(incoming.last()?.depth, next.height)
                    - spacing.step(prev.depth, next.height)
            } else {
                floor - (prev.y + prev.depth)
            } + new_skip
                - old_skip;
            for group in old[end..stop].chunk_by(|a, b| a.end == b.end) {
                let last = group.last()?;
                if last.y + delta > bottom {
                    return Some(ys);
                }
                let shift = delta.min(bottom - last.y - last.depth);
                if group[0].y + shift - group[0].height <= floor {
                    return Some(ys);
                }
                ys.extend(group.iter().map(|r| r.y + shift));
                floor = last.y + shift + last.depth;
            }
        }
        Some(ys)
    }

    fn line(&self, y: usize) -> Option<&[Color32]> {
        if y >= self.pixels.height() {
            return None;
        }
        let offset = y * self.pixels.width() + self.left;
        Some(&self.pixels.pixels[offset..offset + self.width])
    }

    fn frame(
        &self,
        top: usize,
        bottom: usize,
        density: f32,
        glyphs: Vec<ink::Placed>,
        intact: bool,
    ) -> Option<Frame> {
        let [l, t, r, b] = [self.left, top, self.left + self.width, bottom].map(|v| v as f32);
        if bottom > self.pixels.height()
            || bottom <= top
            || glyphs
                .iter()
                .any(|g| g.bounds[0] < l || g.bounds[1] < t || g.bounds[2] > r || g.bounds[3] > b)
        {
            return None;
        }
        let bounds = [l, t, r, b];
        let region = bounds.map(|v| v / density);
        let paint = self.paint?;
        let rules = paint.rules_in(region).collect::<Vec<_>>();
        let allowed = if intact {
            paint.movable(region, &self.cuts, density)
        } else {
            paint.allows_verified(region, &rules)
        };
        if !allowed {
            return None;
        }
        let mut frame = ink::column(bounds, glyphs, density)?;
        frame.verified_rules = rules;
        Some(frame)
    }

    fn copy(
        &self,
        i: usize,
        y: i32,
        dest: &Self,
        top_edge: usize,
        image: &mut ColorImage,
        density: f32,
    ) -> Option<()> {
        let row = self.column.rows[i];
        let left = self.left as f32 / density;
        let right = (self.left + self.width) as f32 / density;
        let baseline = |l, r, y| self.paint.map_or(y, |p| p.baseline(l, r, y));
        let old_y = baseline(left, right, row.y as f32 * BP);
        let translate = |to, from: f32| {
            if y == row.y {
                0
            } else {
                baseline_pixel(to, density) - (from * density).floor() as i32
            }
        };
        let dy = translate(y, old_y);
        // A subscript has its own origin, hence its own rounding. Reuse
        // its pixels at that origin instead of snapping it to the host line.
        let mut scripts = Vec::new();
        for &(v, rect) in &self.column.nested {
            // The radicand can return to the main baseline while a shifted
            // radical extends into its box. Let the inner box reclaim its ink.
            if (v == row.y && scripts.is_empty()) || v < row.y - row.height || v > row.y + row.depth
            {
                continue;
            }
            let old = baseline(rect[0], rect[2], v as f32 * BP);
            let shift = translate(y + (v - row.y), old);
            // SyncTeX emits enclosing boxes first. A superscript inside
            // a translated numerator can still move with the main line.
            // Retain its own shift and prefer the innermost match below.
            if shift != dy || !scripts.is_empty() {
                let [l, t, r, b] = rect.map(|x| x * density);
                let x = (l - 0.5).ceil() as usize..(r - 0.5).ceil() as usize;
                // The glyph's raster can extend beyond its metric box.
                // Do not shear a stroke at the nominal top or bottom.
                let blank = |j: &usize| {
                    let offset = j * self.pixels.width();
                    self.pixels
                        .pixels
                        .get(offset + x.start..offset + x.end)
                        .is_some_and(|s| s.iter().all(|&p| p == Color32::WHITE))
                };
                let t = (self.cuts[i]..=t.floor() as usize).rev().find(blank);
                let b = (b.ceil() as usize..self.cuts[i + 1]).find(blank);
                let ys = t.unwrap_or(self.cuts[i])..b.unwrap_or(self.cuts[i + 1]);
                // A slanted stroke (notably an integral) can cross the
                // right edge of its advance. Keep it up to the next blank
                // column. Inner boxes still own their ink in this strip.
                let mut xs = x;
                if shift != dy
                    && !xs.is_empty()
                    && xs.end < self.pixels.width()
                    && ys.end <= self.pixels.height()
                {
                    let white =
                        |x: &usize| ys.clone().all(|y| self.pixels[(*x, y)] == Color32::WHITE);
                    if !white(&(xs.end - 1))
                        && let Some(stop) =
                            (xs.end..(xs.end + xs.len()).min(self.pixels.width())).find(white)
                    {
                        xs.end = stop;
                    }
                }
                scripts.push((xs, ys, shift));
            }
        }
        let displacement = |x, y| {
            scripts
                .iter()
                .rev()
                .find(|(xs, ys, _)| xs.contains(&x) && ys.contains(&y))
                .map_or(dy, |s| s.2)
        };
        let dx = pixel(dest.column.x, density)
            - dest.left as i32
            - (pixel(self.column.x, density) - self.left as i32);
        for j in self.cuts[i]..self.cuts[i + 1] {
            let at = j as i32 + dy - top_edge as i32;
            let line = self.line(j)?;
            if scripts.is_empty()
                && dx == 0
                && self.width == dest.width
                && at >= 0
                && (at as usize) < image.height()
            {
                let start = at as usize * dest.width;
                let row = &mut image.pixels[start..start + dest.width];
                if row.iter().all(|&c| c == Color32::WHITE) {
                    row.copy_from_slice(line);
                    continue;
                }
            }
            for (x, &c) in line.iter().enumerate() {
                if c != Color32::WHITE {
                    let at = at + displacement(self.left + x, j) - dy;
                    if at < 0 || at >= image.height() as i32 {
                        return None;
                    }
                    let x = x as i32 + dx;
                    if x < 0 || x >= dest.width as i32 {
                        return None;
                    }
                    let p = &mut image.pixels[at as usize * dest.width + x as usize];
                    if *p != Color32::WHITE {
                        return None;
                    }
                    *p = c;
                }
            }
        }
        if (y != row.y || dest.column.x != self.column.x)
            && let Some(paint) = self.paint
        {
            let top = self.cuts[i] as f32 / density;
            let bottom = self.cuts[i + 1] as f32 / density;
            for rule in paint.rules_in([left, top, right, bottom]) {
                if rule[1] < top || rule[3] > bottom || rule[0] < left || rule[2] > right {
                    continue;
                }
                let origin = [
                    (dest.column.x - self.column.x) as f32 * BP - dest.left as f32 / density,
                    y as f32 * BP - old_y - top_edge as f32 / density,
                ];
                // A radical can carry the bar with it. Locate the first solid
                // sample at its actual offset before rasterizing the new rule.
                let [x, y, ..] = rule.map(|v| (v * density).round() as usize);
                let copied = [dx - self.left as i32, displacement(x, y) - top_edge as i32];
                ink::move_rule(image, rule, copied, origin, density);
            }
        }
        Some(())
    }
}

impl Layout {
    // A line is located by its original TeX baseline. Move its scripts
    // and rules by the same amount, even when a page ends in this edit.
    fn place_rows(&mut self, rows: &[Row], start: usize, offset: usize, ys: &[i32]) -> Option<()> {
        let mut complete = true;
        let mut shift = |y: f32| {
            let i = rows.partition_point(|r| y > (r.y + r.depth) as f32 * BP + 0.05);
            let Some(row) = rows
                .get(i)
                .filter(|r| y >= (r.y - r.height) as f32 * BP - 0.05)
            else {
                complete = false;
                return None;
            };
            // A valid line may belong to the next column.
            let pos = *ys.get((start + i).checked_sub(offset)?)?;
            Some(pos as f32 * BP - row.y as f32 * BP)
        };
        self.marks.retain_mut(|g| {
            let Some(dy) = shift(g.y) else { return false };
            g.y = ((g.y + dy) * 1000.).round() / 1000.;
            true
        });
        self.rules.retain_mut(|r| {
            let Some(dy) = shift((r[1] + r[3]) / 2.) else {
                return false;
            };
            r[1] += dy;
            r[3] += dy;
            true
        });
        complete.then_some(())
    }
}

impl Flow {
    // The proof contains stretched paragraph skips. The worker's vbox
    // contains the same lines with natural skips until they are placed.
    pub(super) fn original(&self, t: &Target, layout: &mut Layout) -> Option<()> {
        let Shape::Paragraph(shape) = t.proof.as_ref()?.shape else {
            return None;
        };
        let (_, rows) = Spacing::read(&layout.vertical, layout.rows, shape.next_height)?;
        self.align_original(t.page, shape.width, layout, &rows)
    }

    pub(super) fn align_original(
        &self,
        page: usize,
        width: i32,
        layout: &mut Layout,
        rows: &[Row],
    ) -> Option<()> {
        let columns = self
            .doc
            .text_columns(page, width, Some(*self.lines.end()))?;
        let column = columns.first()?;
        let old: Vec<_> = column
            .rows
            .iter()
            .filter(|r| self.lines.contains(&r.end))
            .collect();
        if rows.len() != old.len()
            || rows
                .iter()
                .zip(&old)
                .any(|(a, b)| (a.height, a.depth) != (b.height, b.depth))
        {
            return None;
        }
        let ys: Vec<_> = old.iter().map(|r| r.y).collect();
        layout.place_rows(rows, 0, 0, &ys)
    }

    pub(super) fn reflow(
        &self,
        runs: &[Run<'_>],
        cache: &mut Cache,
        need: &mut Option<PageNeed>,
    ) -> Option<Vec<(usize, Frame)>> {
        let mut spacing = None;
        let mut blocks = Vec::with_capacity(runs.len());
        for run in runs {
            let p = run.target.proof.as_ref()?;
            let Shape::Paragraph(ctx) = p.shape else {
                return None;
            };
            let layout = run.layout;
            let (s, mut measured) = Spacing::read(&layout.vertical, layout.rows, ctx.next_height)?;
            spacing.get_or_insert(s);
            if run.removing {
                measured.clear();
            }
            let skip = match &p.split {
                Some(cut) => cut.skipped(layout, &measured, &run.base.witness)?,
                None => 0,
            };
            blocks.push(Block {
                target: run.target,
                base: Some(run.base),
                layout: run.layout,
                lines: &p.flow.as_ref()?.lines,
                measured,
                skip,
                original: 0,
                start: 0,
            });
        }
        self.compose(&mut blocks, spacing?, cache, need)
    }

    pub(super) fn draft(
        &self,
        runs: &mut [(&Target, Layout, Vec<Row>)],
        spacing: Spacing,
        cache: &mut Cache,
        need: &mut Option<PageNeed>,
    ) -> Option<Vec<(usize, Frame)>> {
        let mut blocks = Vec::with_capacity(runs.len());
        for (target, layout, measured) in runs {
            let p = target.proof.as_ref()?;
            let skip = p.split.as_ref().map_or(0, |cut| cut.prefix());
            if skip > 0 && skip >= measured.len() {
                return None;
            }
            blocks.push(Block {
                target,
                layout,
                base: None,
                lines: &p.flow.as_ref()?.lines,
                measured: std::mem::take(measured),
                skip,
                original: 0,
                start: 0,
            });
        }
        self.compose(&mut blocks, spacing, cache, need)
    }

    fn compose(
        &self,
        blocks: &mut [Block<'_>],
        mut spacing: Spacing,
        cache: &mut Cache,
        need: &mut Option<PageNeed>,
    ) -> Option<Vec<(usize, Frame)>> {
        let t = blocks.first()?.target;
        let proof = t.proof.as_ref()?;
        let Shape::Paragraph(shape) = proof.shape else {
            return None;
        };
        let mut display = blocks[0].layout.display;
        if proof.after.contains(r"\[") && (display.is_none() || proof.split.is_some()) {
            return None;
        }
        if blocks.len() > 1 {
            for (i, block) in blocks.iter_mut().enumerate() {
                let p = block.target.proof.as_ref()?;
                if p.split.is_some()
                    || p.after.contains(r"\[")
                    || !matches!(p.shape, Shape::Paragraph(s) if s.width == shape.width)
                {
                    return None;
                }
                // Adjacent new paragraphs must still contribute separate parskip glue.
                for row in &mut block.measured {
                    row.end.0 = usize::MAX - i;
                }
            }
        }
        let density = t.grid.density;
        // Columns on one sheet and on successive sheets share a single
        // order. Only a deletion can draw from beyond the two visible pages.
        let images =
            std::iter::once(Some(&proof.pixels)).chain(self.next.iter().map(Option::as_ref));
        let mut columns = Vec::new();
        let mut measured = false;
        let shrink =
            blocks.iter().any(|b| b.incoming().len() < b.target.rows) || proof.split.is_some();
        'pages: for (i, image) in images.enumerate() {
            if i == 2 && !shrink {
                break;
            }
            let n = t.page + i;
            let Some(page) = self.doc.pages.get(n) else {
                break;
            };
            if page.size != proof.size {
                break;
            }
            let Some(image) = image else {
                need.get_or_insert(PageNeed {
                    page: n,
                    inspect: false,
                });
                break;
            };
            let end = (i == 0).then_some(*self.lines.end());
            let Some(boxes) = self.doc.text_columns(n, shape.width, end) else {
                break;
            };
            // Pull up source pixels as soon as they're available. Wait for
            // inspection before replacing the neighbour's own texture.
            if i == 1 && page.paint.get().is_none() {
                *need = Some(PageNeed {
                    page: n,
                    inspect: true,
                });
            }
            let count = boxes.len();
            for (j, column) in boxes.into_iter().enumerate() {
                // A page can leave a full line of space in order to keep a
                // display with its introduction. Use that space when the
                // vertical list tells us which breaks were allowed.
                let tail = column.rows.last()?;
                let forced = n + 1 == self.doc.pages.len() && j + 1 == count
                    || self.doc.forced_break(tail.end);
                let last = forced || column.top + column.height - tail.y >= spacing.leading;
                let edit = (columns.is_empty() && proof.split.is_none()).then_some(&self.lines);
                let measure = if measured || (edit.is_some() && blocks.len() == 1) {
                    self.doc.vertical.get(n, &column)
                } else {
                    None
                };
                if measured && measure.is_none() {
                    break 'pages;
                }
                let Some(sheet) = Sheet::read(
                    column,
                    measure,
                    image,
                    page.paint.get(),
                    &mut spacing,
                    density,
                    last,
                    edit,
                ) else {
                    break 'pages;
                };
                let mixed = sheet.mixed;
                if columns.is_empty() {
                    measured = (mixed || display.is_some()) && measure.is_some();
                }
                columns.push((n, sheet));
                if forced || (measured && measure?.forced) || (!measured && (mixed || last)) {
                    break 'pages;
                }
            }
        }
        let first = &columns.first()?.1.column;
        let mut end = 0;
        for block in blocks.iter_mut() {
            let mut indices = first
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| block.lines.contains(&r.end));
            let (start, _) = indices.next()?;
            if start < end || indices.count() + 1 != block.target.rows {
                return None;
            }
            block.original = start;
            end = start + block.target.rows;
        }
        let mut rows = Vec::new();
        let mut sources = Vec::new();
        for (n, (_, sheet)) in columns.iter().enumerate() {
            for (i, row) in sheet.column.rows.iter().enumerate() {
                if n == 0
                    && let Some(block) = blocks.iter_mut().find(|b| b.original == i)
                {
                    block.start = rows.len();
                    rows.extend_from_slice(block.incoming());
                    sources.resize(rows.len(), None);
                }
                if !blocks.iter().any(|b| b.lines.contains(&row.end)) {
                    rows.push(*row);
                    sources.push(Some((n, i)));
                }
            }
        }
        // With a cold raster cache, use the next column's geometry now.
        // Its missing pixels will arrive in a second, versioned update.
        if shrink
            && let Some(wanted) = need.as_ref()
            && !wanted.inspect
            && let Some(tail) = self.doc.text_columns(wanted.page, shape.width, None)
        {
            rows.extend(
                tail.into_iter()
                    .flat_map(|c| c.rows)
                    .filter(|r| !blocks.iter().any(|b| b.lines.contains(&r.end))),
            );
        }
        if let Some(d) = &mut display {
            d.row += blocks[0].start;
        }
        let gaps = if measured {
            let mut gaps = breaks::gaps(&columns, &blocks[0], &spacing, &rows, &sources)?;
            // If the old paragraph ended in a display, the next paragraph
            // still carries its lower skip. The new display supplies its own.
            let block = &blocks[0];
            if let Some(old) = block.old_trailing_skip()
                && let Some(gap) = gaps[..rows.len()].get_mut(block.start + block.incoming().len())
            {
                gap.space -= old.space;
                gap.grow -= old.grow;
                gap.shrink -= old.shrink;
            }
            if let Some(d) = &display {
                for (gap, skip) in gaps[d.row..rows.len()].iter_mut().zip(d.skips) {
                    gap.space += skip.space;
                    gap.grow += skip.grow;
                    gap.shrink += skip.shrink;
                    gap.cost = skip.cost;
                }
            }
            Some(gaps)
        } else {
            None
        };
        let mut frames = Vec::new();
        let mut offset = 0;
        for (n, (page, sheet)) in columns.iter().enumerate() {
            if *page > t.page + 1 {
                break;
            }
            // Once the same original line starts the next column the
            // remaining layout has converged.
            if n > 0 && sources.get(offset) == Some(&Some((n, 0))) {
                *need = None;
                break;
            }
            if sheet.paint.is_none() {
                break;
            }
            if offset == rows.len() {
                frames.push((
                    *page,
                    t.grid.align(sheet.frame(
                        sheet.top,
                        *sheet.cuts.last()?,
                        density,
                        Vec::new(),
                        measured && n > 0,
                    )?),
                ));
                continue;
            }
            let ys = if let Some(gaps) = &gaps {
                breaks::compose(
                    sheet.measure?,
                    sheet.column.top,
                    sheet.column.height,
                    &rows[offset..],
                    &gaps[offset..],
                    offset == 0,
                )?
            } else if sheet.mixed {
                sheet.anchored(blocks, &spacing)?
            } else {
                spacing.compose(
                    &sheet.column,
                    &rows[offset..],
                    sheet.last,
                    display.as_ref().map(|d| (d, offset)),
                )
            };
            let stop = offset + ys.len();
            let mut glyphs = Vec::new();
            for block in blocks.iter() {
                let layout = block.layout;
                let incoming = block.incoming();
                if incoming.is_empty()
                    || offset >= block.start + incoming.len()
                    || stop <= block.start
                {
                    continue;
                }
                let mut fragment = layout.clone();
                let x = if let Some(base) = block.base {
                    fragment.adjust(&base.positions);
                    base.origin[0]
                } else {
                    first.x as f32 * BP
                };
                fragment.place_rows(&block.measured, block.start, offset + block.skip, &ys)?;
                let dx = (sheet.column.x - first.x) as f32 * BP;
                glyphs.extend(fragment.outlines([x + dx, 0.], proof.size, &mut cache.ink)?);
                // An overfull line can use more than half the gutter. If no
                // other line moves, crop against the actual neighbouring ink.
                if let Some(base) = block.base
                    && blocks.len() == 1
                    && n == 0
                    && proof.split.is_none()
                    && incoming.len() == t.rows
                    && (!layout.overflow.is_empty() || !base.layout.overflow.is_empty())
                    && same_baselines(&ys, &first.rows)
                {
                    let mut frame =
                        super::crop::changed(t, &base.glyphs, glyphs, proof.size, layout.xdv)?;
                    frame.verified_rules.clone_from(&proof.rules);
                    *need = None;
                    return Some(vec![(*page, t.grid.align(frame))]);
                }
            }
            // If all the original lines outside one paragraph still sit
            // on their original baselines, leave their pixels untouched.
            let stationary = n == 0
                && blocks.len() == 1
                && blocks[0].incoming().len() == t.rows
                && same_baselines(&ys, &sheet.column.rows);
            let bottom = ys.last()? + rows[stop - 1].depth;
            let extent = (*sheet.cuts.last()?).max((pixel(bottom, density) + 3) as usize);
            let crop = stationary
                .then(|| {
                    let i = blocks[0].original;
                    (sheet.cuts[i], sheet.cuts[i + t.rows])
                })
                .filter(|&(top, end)| {
                    glyphs
                        .iter()
                        .all(|g| g.bounds[1] >= top as f32 && g.bounds[3] <= end as f32)
                });
            // Keep an untouched heading or list above the first moved line.
            let prefix = if measured && n == 0 {
                sheet
                    .column
                    .rows
                    .iter()
                    .zip(&ys)
                    .take(blocks[0].original)
                    .take_while(|(r, y)| r.y == **y)
                    .count()
            } else {
                0
            };
            let (mut top, end) = crop.unwrap_or((sheet.cuts[prefix], extent));
            // On the facing page only the first lines may still be changing.
            // Reuse the untouched tail without copying a page for each letter.
            let mut moving = 0;
            if measured
                && *page != t.page
                && !glyphs.is_empty()
                && need.is_none()
                && let Some(k) = sources.get(offset..stop)?.iter().position(Option::is_some)
                && k > 0
            {
                let floor = ys[k - 1] + rows[offset + k - 1].depth;
                let ceiling = ys[k] - rows[offset + k].height;
                let cut = pixel((floor + ceiling) / 2, density) as usize;
                if glyphs.iter().all(|g| g.bounds[3] <= cut as f32) {
                    let head = sheet.frame(top, cut, density, std::mem::take(&mut glyphs), true)?;
                    frames.push((*page, t.grid.align(head)));
                    top = cut;
                    moving = k;
                }
            }
            let following = if n > 0 && need.is_none() {
                sources
                    .get(offset + moving..stop)?
                    .iter()
                    .zip(&ys[moving..])
                    .map(|(&source, &y)| Some((source?, y)))
                    .collect::<Option<Vec<_>>>()
            } else {
                None
            };
            if let Some(lines) = &following
                && let Some(old) = &cache.following
                && old.doc.as_ptr() == Arc::as_ptr(&self.doc)
                && old.start == *self.lines.end()
                && old.page == t.page
                && old.column == n
                && old.width == shape.width
                && old.leading == spacing.leading
                && old.top == top
                && old.lines == *lines
            {
                frames.push((*page, old.frame.clone()));
                offset = stop;
                continue;
            }
            let Some(mut frame) = sheet.frame(top, end, density, glyphs, measured && n > 0) else {
                break;
            };
            if crop.is_none() {
                let image = Arc::make_mut(&mut frame.image);
                for (&source, &y) in sources.iter().skip(offset).zip(&ys).skip(prefix) {
                    if let Some((from, i)) = source {
                        columns[from].1.copy(i, y, sheet, top, image, density)?;
                    }
                }
            }
            let frame = t.grid.align(frame);
            if let Some(lines) = following {
                cache.following = Some(Following {
                    doc: Arc::downgrade(&self.doc),
                    start: *self.lines.end(),
                    page: t.page,
                    column: n,
                    width: shape.width,
                    leading: spacing.leading,
                    top,
                    lines,
                    frame: frame.clone(),
                });
            }
            frames.push((*page, frame));
            offset = stop;
        }
        let last = blocks.last()?;
        if frames.is_empty() || (offset < last.start + last.incoming().len() && need.is_none()) {
            return None;
        }
        Some(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_moved_text_in_pdf_units_before_selecting_the_scanline() {
        // 252.508461 bp is printed as 252.508 bp on a US Letter page.
        let density = 1700. / 792.;
        assert_eq!(pixel(16_610_451, density), 542);
        assert_eq!(baseline_pixel(16_610_451, density), 541);
    }

    #[test]
    fn nested_glyphs_can_round_differently_even_on_the_main_baseline() {
        let sp = |bp: f32| (bp / BP).round() as i32;
        let mut from = ColorImage::filled([12, 16], Color32::WHITE);
        from[(3, 9)] = Color32::BLACK;
        from[(5, 7)] = Color32::BLACK;
        from[(7, 5)] = Color32::BLACK;
        from[(4, 4)] = Color32::BLACK;
        from[(5, 4)] = Color32::BLACK;
        let paint = crate::typeset::paint::Paint::streamed(
            Vec::new(),
            vec![[4., 4.1, 6., 5.35]],
            Vec::new(),
        );
        let column = Column {
            x: 0,
            width: sp(12.),
            padding: 0,
            top: 0,
            height: sp(16.),
            rows: vec![Row {
                end: (1, 1),
                y: sp(12.1),
                height: sp(10.),
                depth: 0,
            }],
            nested: vec![
                (sp(9.8), [2., 4., 9., 10.]),
                (sp(12.1), [4., 6., 6., 12.1]),
                (sp(6.3), [6., 4., 8., 7.]),
            ],
        };
        let sheet = Sheet {
            column,
            pixels: &from,
            paint: Some(&paint),
            left: 0,
            top: 0,
            width: 12,
            last: true,
            cuts: vec![0, 16],
            mixed: true,
            measure: None,
        };
        let mut to = ColorImage::filled(from.size, Color32::WHITE);
        sheet.copy(0, sp(13.4), &sheet, 0, &mut to, 1.).unwrap();
        assert_eq!(to[(3, 11)], Color32::BLACK);
        assert_eq!(to[(5, 8)], Color32::BLACK);
        assert_eq!(to[(7, 6)], Color32::BLACK);
        assert_eq!(to[(5, 5)], Color32::BLACK);
        assert_eq!(to[(5, 6)], Color32::BLACK);
    }

    #[test]
    fn keeps_the_break_but_not_the_box_for_the_next_paragraph() {
        let trace = [
            "M 120,8,0,100,6,1",
            "N 1",
            "Y 311",
            "B 67,0",
            "G 23,23sp",
            "B 70,30",
            "G 35,35sp",
            "G 6,6sp plus 1pt",
            "P 150",
            "B 65,15",
            "UNKNOWN 9",
        ]
        .map(str::to_owned);
        let (_, lines) = Spacing::read(&trace, 2, Some(67)).unwrap();
        assert_eq!(lines.len(), 2);
        assert_ne!(lines[0].end, lines[1].end);
        assert_eq!(lines[1].y, 191);
        assert_eq!(lines[1].y - lines[0].y, 126);
        assert!(Spacing::read(&trace, 3, Some(67)).is_none());
        assert!(Spacing::read(&trace[..8], 2, Some(67)).is_none());
    }

    #[test]
    fn spacing_uses_the_file_as_well_as_the_source_line() {
        let mut spacing = Spacing {
            leading: 120,
            top: 100,
            skip: 8,
            limit: 0,
            par: 0,
            flush: false,
        };
        let mut column = Column {
            x: 0,
            width: 1000,
            padding: 0,
            top: 0,
            height: 900,
            rows: [(1, 100), (1, 250), (2, 440), (2, 590), (3, 780)]
                .map(|(tag, y)| Row {
                    end: (tag, 2),
                    y,
                    height: 70,
                    depth: 20,
                })
                .into(),
            nested: Vec::new(),
        };
        assert!(spacing.fit(&column, true, true));
        assert_eq!((spacing.leading, spacing.par), (150, 40));
        column.rows[3].y += 30;
        assert!(!spacing.fit(&column, true, true));
    }

    #[test]
    fn a_book_can_stretch_the_gaps_above_and_below_the_edit() {
        let mut spacing = Spacing::metrics("M 120,8,0,80,0,0").unwrap();
        let column = Column {
            x: 0,
            width: 1000,
            padding: 0,
            top: 0,
            height: 650,
            rows: [(1, 110), (2, 260), (2, 380), (3, 530), (3, 650)]
                .map(|(line, y)| Row {
                    end: (1, line),
                    y,
                    height: 70,
                    depth: 20,
                })
                .into(),
            nested: Vec::new(),
        };
        assert!(spacing.fit(&column, false, true));
        let mut rows = column.rows.clone();
        rows[2].end.1 = 4;
        assert_eq!(
            spacing.compose(&column, &rows, false, None),
            [110, 250, 390, 530, 650]
        );
    }

    #[test]
    fn display_skips_and_protected_breaks_survive_a_column_change() {
        let spacing = Spacing::metrics("M 120,8,0,100,0,0").unwrap();
        let mut column = Column {
            x: 0,
            width: 1000,
            padding: 0,
            top: 0,
            height: 600,
            rows: Vec::new(),
            nested: Vec::new(),
        };
        let rows = [1, 2, 2, 2].map(|end| Row {
            end: (1, end),
            y: 0,
            height: 70,
            depth: 20,
        });
        let display = Display {
            row: 2,
            skips: [
                Gap {
                    space: 40,
                    cost: 10000,
                    ..Gap::default()
                },
                Gap {
                    space: 50,
                    ..Gap::default()
                },
            ],
        };
        let compose = |col: &Column, offset| {
            spacing.compose(col, &rows[offset..], true, Some((&display, offset)))
        };
        assert_eq!(compose(&column, 0), [100, 220, 380, 550]);
        column.height = 360;
        assert_eq!(compose(&column, 0), [100]);
        assert_eq!(compose(&column, 1), [100, 260]);
        assert_eq!(compose(&column, 3), [100]);
    }

    #[test]
    fn redistributes_glue_upstream_and_reserves_tall_lines() {
        let spacing = Spacing {
            leading: 120,
            top: 100,
            skip: 8,
            limit: 0,
            par: 0,
            flush: true,
        };
        let column = Column {
            x: 0,
            width: 1000,
            padding: 0,
            top: 0,
            height: 510,
            rows: Vec::new(),
            nested: Vec::new(),
        };
        let mut rows = [1, 2, 2, 3, 4].map(|end| Row {
            end: (1, end),
            y: 0,
            height: 70,
            depth: 20,
        });
        assert_eq!(
            spacing.compose(&column, &rows, true, None),
            [100, 245, 365, 510]
        );
        assert_eq!(
            spacing.compose(&column, &rows[..4], true, None),
            [100, 220, 340, 460]
        );
        rows[2].height = 134;
        assert_eq!(
            spacing.compose(&column, &rows[..4], false, None),
            [100, 224, 386, 510]
        );
        rows[2].height = 162;
        assert_eq!(
            spacing.compose(&column, &rows, false, None),
            [100, 320, 510]
        );
    }
}
