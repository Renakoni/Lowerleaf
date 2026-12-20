//! Lossless proof updates. Plan transfers from the two rendered pages, not
//! from an assumed mapping of source edits to output lines.
use eframe::egui::{ColorImage, Rect, pos2};

#[derive(Clone, Copy)]
struct Band {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Band {
    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn area(self) -> usize {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    fn rect(self) -> Rect {
        Rect::from_min_max(
            pos2(self.x0 as f32, self.y0 as f32),
            pos2(self.x1 as f32, self.y1 as f32),
        )
    }
}

fn changed_bands(old: &ColorImage, new: &ColorImage) -> Option<Vec<Band>> {
    if old.size != new.size {
        return None;
    }
    let width = new.width();
    // Limit planning to at most 107 bands at the viewer's 1700-pixel long edge.
    let mut bands: Vec<Band> = Vec::new();
    for (y, (a, b)) in old
        .pixels
        .chunks(width)
        .zip(new.pixels.chunks(width))
        .enumerate()
    {
        if a == b {
            continue;
        }
        let mut changes = a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b);
        let (x0, _) = changes.next()?;
        let x1 = changes.next_back().map_or(x0, |p| p.0) + 1;
        let row = Band {
            x0,
            y0: y,
            x1,
            y1: y + 1,
        };
        if let Some(last) = bands.last_mut()
            && last.y0 / 16 == y / 16
        {
            *last = last.union(row);
        } else {
            bands.push(row);
        }
    }

    Some(bands)
}

// A temporary proof needs one reversible region, even for a whole-page reflow.
pub(super) fn bounds(old: &ColorImage, new: &ColorImage) -> Option<Rect> {
    changed_bands(old, new)?
        .into_iter()
        .reduce(Band::union)
        .map(Band::rect)
}

// None means replace the entire texture. An empty plan reuses the old texture.
pub(super) fn between(old: &ColorImage, new: &ColorImage) -> Option<Vec<Rect>> {
    let bands = changed_bands(old, new)?;
    // Minimum total transfer area plus a fixed per-call penalty. Splitting is
    // useful for disjoint edits (e.g. a heading and a page number).
    let n = bands.len();
    let mut cost = vec![usize::MAX; n + 1];
    let mut prev = vec![0; n + 1];
    cost[0] = 0;
    for end in 1..=n {
        let mut rect = bands[end - 1];
        for i in (0..end).rev() {
            rect = rect.union(bands[i]);
            let next = cost[i] + rect.area() + 4096;
            if next < cost[end] {
                cost[end] = next;
                prev[end] = i;
            }
        }
    }
    // A full upload takes the original Arc and avoids copying large regions.
    if cost[n] > new.pixels.len() / 2 {
        return None;
    }
    let mut rects = Vec::new();
    let mut end = n;
    while end > 0 {
        let i = prev[end];
        rects.push(bands[i..end].iter().copied().reduce(Band::union)?.rect());
        end = i;
    }
    Some(rects)
}
