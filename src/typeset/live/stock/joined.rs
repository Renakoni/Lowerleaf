//! Match the entire vertical list against both pages. Protect all the
//! glyphs on the other page and the nearest line on this side of the cut.
use super::{Edition, Layout, Mark, Shape};
use std::path::Path;

#[derive(Clone, PartialEq)]
pub(in crate::typeset::live) struct Cut {
    first: usize,
    pub(in crate::typeset::live) head: bool,
    rows: Vec<(i32, i32, f32)>,
}

pub(in crate::typeset::live) fn locate(
    doc: &Edition,
    page: usize,
    file: &Path,
    end: usize,
) -> Option<(Cut, Shape, usize, [f32; 4])> {
    let lines = |p| doc.fragment(p, file, end, true);
    let here = lines(page)?;
    let (n, area) = (here.rows.len(), here.area);
    let (head, mut top, bottom) = match (page.checked_sub(1).and_then(lines), lines(page + 1)) {
        (None, Some(tail)) if lines(page + 2).is_none() => (true, here, tail),
        (Some(first), None) if page.checked_sub(2).and_then(lines).is_none() => {
            (false, first, here)
        }
        _ => return None,
    };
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
    // Reconstruct unbroken baselines in sp. Compare each side separately
    // with SyncTeX, since even identical pages can have different origins.
    fn baselines(&self, trace: &[String]) -> Option<Vec<f32>> {
        let (end, events) = trace.split_last()?;
        if end != "END" {
            return None;
        }
        let mut y = 0_i64;
        let mut ys = Vec::new();
        for token in events.iter().rev() {
            if let Some(dims) = token.strip_prefix("B ") {
                let (h, d) = dims.split_once(',')?;
                let h = h.parse::<i32>().ok()?;
                let d = d.parse::<i32>().ok()?;
                y += i64::from(h);
                let i = ys.len();
                if let Some(&(height, depth, actual)) = self.rows.get(i) {
                    if (height, depth) != (h, d) {
                        return None;
                    }
                    let j = if i >= self.first { self.first } else { 0 };
                    if i != j && ((y - ys[j]) as f32 - (actual - self.rows[j].2)).abs() > 16. {
                        return None;
                    }
                }
                ys.push(y);
                y += i64::from(d);
            } else if let Some(glue) = token.strip_prefix("G ") {
                y += glue.split_once(',')?.0.parse::<i32>().ok()? as i64;
            } else if let Some(kern) = token.strip_prefix("K ") {
                y += kern.parse::<i32>().ok()? as i64;
            } else if !token.starts_with("P ") {
                return None;
            }
        }
        // A final sentinel with the following row's height can follow the paragraph.
        if !(self.rows.len()..=self.rows.len() + 1).contains(&ys.len()) {
            return None;
        }
        Some(
            ys[..self.rows.len()]
                .iter()
                .map(|&v| (v - ys[0]) as f32 / 65781.76)
                .collect(),
        )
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
        let ys = s.baselines(&self.vertical)?;
        let start = self.marks.first()?.y;
        let mut boundaries = Vec::new();
        let mut idx = 0;
        for (i, &y) in ys.iter().enumerate() {
            let (height, depth, _) = s.rows[i];
            let line = start + y;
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
