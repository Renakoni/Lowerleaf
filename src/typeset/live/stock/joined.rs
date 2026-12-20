//! Match the entire vertical list across a page or column break. Protect all the
//! glyphs on the other page and the nearest line on this side of the cut.
use super::{Edition, Layout, Mark, Shape, flow::Spacing};
use crate::typeset::edition::Row;
use std::path::Path;

#[derive(Clone, PartialEq)]
pub(in crate::typeset::live) struct Cut {
    first: usize,
    pub(in crate::typeset::live) head: bool,
    rows: Vec<(i32, i32, f32)>,
    next: Option<i32>,
}

pub(in crate::typeset::live) fn locate(
    doc: &Edition,
    page: usize,
    file: &Path,
    end: usize,
) -> Option<(Cut, Shape, usize, [f32; 4])> {
    let lines = |p| doc.fragment(p, file, end, true);
    let (head, mut top, bottom) = if let Some(here) = lines(page) {
        match (page.checked_sub(1).and_then(lines), lines(page + 1)) {
            (None, Some(tail)) if lines(page + 2).is_none() => (true, here, tail),
            (Some(first), None) if page.checked_sub(2).and_then(lines).is_none() => {
                (false, first, here)
            }
            _ => return None,
        }
    } else {
        let (left, right) = doc.column_break(page, file, end)?;
        (true, left, right)
    };
    let here = if head { &top } else { &bottom };
    let (n, area) = (here.rows.len(), here.area);
    let first = top.rows.len();
    if (first < 2 && bottom.rows.len() < 2)
        || top.shape.width != bottom.shape.width
        || bottom.shape.indent != 0
    {
        return None;
    }
    top.shape.next_height = bottom.shape.next_height;
    top.rows.extend(bottom.rows);
    Some((
        Cut {
            first,
            head,
            rows: top.rows,
            next: top.shape.next_height,
        },
        Shape::Paragraph(top.shape),
        n,
        area,
    ))
}

#[derive(Default, PartialEq)]
pub(super) struct Witness {
    vertical: Vec<String>,
    protected: Vec<Mark>,
    rules: Vec<[f32; 4]>,
}

impl Cut {
    pub(super) fn prefix(&self) -> usize {
        if self.head { 0 } else { self.first }
    }

    fn matches(&self, rows: &[Row]) -> bool {
        rows.iter().enumerate().all(|(i, row)| {
            let (h, d, actual) = self.rows[i];
            let j = if i >= self.first { self.first } else { 0 };
            (row.height, row.depth) == (h, d)
                && ((row.y - rows[j].y) as f32 - (actual - self.rows[j].2)).abs() <= 16.
        })
    }

    // A second-page edit can change the preceding page's line breaks. Only
    // skip that prefix if both its boxes and its actual glyphs are unchanged.
    pub(super) fn skipped(&self, layout: &Layout, rows: &[Row], old: &Witness) -> Option<usize> {
        if self.head {
            return Some(0);
        }
        let prefix = rows.get(..self.first)?;
        if !self.matches(prefix) || rows.len() == self.first {
            return None;
        }
        let last = prefix.last()?;
        let limit = (last.y + last.depth) as f32 / 65781.76 + 0.05;
        let before = |m: &&Mark| m.y <= limit;
        let rules = |r: &&[f32; 4]| r[1] <= limit;
        (layout
            .marks
            .iter()
            .take_while(before)
            .eq(old.protected.iter().take_while(before))
            && layout
                .rules
                .iter()
                .filter(rules)
                .eq(old.rules.iter().filter(rules)))
        .then_some(self.first)
    }
}

impl Layout {
    pub(super) fn visible(&mut self, split: Option<&Cut>) -> Option<Witness> {
        let Some(s) = split else {
            return Some(Witness::default());
        };
        if self.rows != s.rows.len() || !self.overflow.is_empty() {
            return None;
        }
        let (_, rows) = Spacing::read(&self.vertical, self.rows, s.next)?;
        if !s.matches(&rows) {
            return None;
        }
        let mut boundaries = Vec::new();
        let mut idx = 0;
        for (i, row) in rows.iter().enumerate() {
            let (height, depth, _) = s.rows[i];
            let line = row.y as f32 / 65781.76;
            let top = line - height as f32 / 65781.76;
            let bottom = line + depth as f32 / 65781.76;
            boundaries.push((idx, top, bottom));
            let mut anchor = false;
            while let Some(mark) = self.marks.get(idx) {
                if mark.y > bottom + 0.05 {
                    break;
                }
                if mark.y < top - 0.05 {
                    return None;
                }
                anchor |= (mark.y - line).abs() < 0.05;
                idx += 1;
            }
            if !anchor {
                return None;
            }
        }
        if idx != self.marks.len() {
            return None;
        }
        let (cut, top, _) = boundaries[s.first];
        let (_, _, bottom) = boundaries[s.first - 1];
        if top <= bottom {
            return None;
        }
        // Match rules by geometry. They get a new raster mask on each pass.
        let rules = self.rules.clone();
        if rules
            .iter()
            .any(|r| r[3] > bottom + 0.05 && r[1] < top - 0.05)
        {
            return None;
        }
        self.rules.retain(|r| (r[3] <= bottom + 0.05) == s.head);
        // Compare decoded glyphs before device correction or rasterization.
        // Two distinct fonts can draw the same bitmap at just one size.
        let protected = if s.head {
            let saved = self.marks[boundaries[s.first - 1].0..].to_vec();
            self.marks.truncate(cut);
            self.rows = s.first;
            saved
        } else {
            let end = boundaries
                .get(s.first + 1)
                .map_or(self.marks.len(), |b| b.0);
            let saved = self.marks[..end].to_vec();
            self.marks.drain(..cut);
            self.rows -= s.first;
            saved
        };
        Some(Witness {
            vertical: std::mem::take(&mut self.vertical),
            protected,
            rules,
        })
    }
}
