//! Cut only at gaps common to both layouts. A subpixel movement may have no
//! effect on our rasterizer yet change the native renderer's rounding.
use super::{Frame, Target, ink};
use crate::typeset::live::{Box2, overlaps, union};

// The changed area must include complete glyphs. Extend through unchanged
// neighbours until at least three pixels separate the two sets of outlines.
fn extent(ink: impl Iterator<Item = Box2>, delta: Box2, full: Box2, axis: usize) -> [f32; 2] {
    let base = full[axis];
    let mut occupied = vec![false; (full[axis + 2] - base) as usize];
    for b in ink {
        occupied[(b[axis] - base) as usize..(b[axis + 2] - base) as usize].fill(true);
    }
    let a = (delta[axis] - base) as usize;
    let b = (delta[axis + 2] - base) as usize;
    let lo = occupied[..a]
        .windows(3)
        .rposition(|s| s == [false; 3])
        .map_or(0, |i| i + 2);
    let hi = occupied[b..]
        .windows(3)
        .position(|s| s == [false; 3])
        .map_or(occupied.len(), |i| b + i + 1);
    [base + lo as f32, base + hi as f32]
}

pub(super) fn changed(
    t: &Target,
    old: &[ink::Placed],
    mut new: Vec<ink::Placed>,
    size: [f32; 2],
    xdv: bool,
) -> Option<Frame> {
    let density = t.grid.density;
    let b = ink::area(t, &new, density)?;
    if t.rows == 0 {
        return (b[0] >= 0.
            && b[1] >= 0.
            && b[2] <= size[0] * density
            && b[3] <= size[1] * density)
            .then(|| ink::draw(t.old, b, new, density))?;
    }
    // An italic glyph can overhang its nominal word box on either side.
    let original = ink::area(t, old, density)?;
    let full = union(b, original);
    if full[0] < 0. || full[1] < 0. || full[2] > size[0] * density || full[3] > size[1] * density {
        return None;
    }
    let erase_all = union(t.old, original.map(|v| v / density));
    if t.others.iter().any(|&w| overlaps(w, erase_all)) {
        return None;
    }
    if t.proof.as_ref().is_some_and(|p| p.background.is_some()) {
        let area = union(erase_all, b.map(|v| v / density));
        if t.others.iter().any(|&w| overlaps(w, area)) {
            return None;
        }
        return ink::layer(t, area, old, &new);
    }
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    // xdvipdfmx encodes movements relative to previous positions. Changes
    // in that rounding can propagate even to later lines with equal XDV.
    let common = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b || (xdv && a.same_stamp(b)))
        .count();
    let suffix = if xdv { 0 } else { common };
    let added = &new[prefix..new.len() - suffix];
    let removed = &old[prefix..old.len() - suffix];
    let delta = removed
        .iter()
        .chain(added)
        .map(|g| g.bounds)
        .reduce(union)?;
    let all = || old.iter().chain(added).map(|g| g.bounds);
    let [top, bottom] = extent(all(), delta, full, 1);
    let [left, right] = extent(
        all().filter(|b| b[1] < bottom && b[3] > top),
        delta,
        full,
        0,
    );
    let cut = [left, top, right, bottom];
    let mut erase = erase_all;
    for i in 0..2 {
        if cut[i] > full[i] {
            erase[i] = erase[i].max(cut[i] / density);
        }
        if cut[i + 2] < full[i + 2] {
            erase[i + 2] = erase[i + 2].min(cut[i + 2] / density);
        }
    }
    let rect = new
        .iter()
        .map(|g| g.bounds)
        .filter(|&r| overlaps(r, cut))
        .reduce(union);
    if let Some(rect) = rect
        && erase[0] < erase[2]
        && erase[1] < erase[3]
    {
        let stable = unchanged(prefix, common, old, &new, rect);
        new.retain(|g| overlaps(g.bounds, cut));
        let mut frame = ink::draw(erase, rect, new, density)?;
        retain(&mut frame, t, rect, &stable);
        return Some(frame);
    }
    ink::draw(erase_all, b, new, density)
}

// Copy old pixels only for unchanged glyphs clear of both sets of
// modified strokes. Keep one extra pixel around every changed mask.
fn unchanged(
    prefix: usize,
    suffix: usize,
    old: &[ink::Placed],
    new: &[ink::Placed],
    rect: Box2,
) -> Vec<u8> {
    let [x, y, r, b] = rect;
    let width = (r - x) as usize;
    let mut stable = vec![0; width * (b - y) as usize];
    let mut cover = |g: &ink::Placed, flag| {
        let [l, t, right, bottom] = g.bounds;
        let x0 = (l - x - 1.).clamp(0., r - x) as usize;
        let x1 = (right - x + 1.).clamp(0., r - x) as usize;
        if x0 == x1 {
            return;
        }
        let top = (t - y - 1.).clamp(0., b - y) as usize;
        let end = (bottom - y + 1.).clamp(0., b - y) as usize;
        for row in top..end {
            stable[row * width + x0..row * width + x1].fill(flag);
        }
    };
    for g in old[..prefix].iter().chain(&old[old.len() - suffix..]) {
        cover(g, 1);
    }
    for g in old[prefix..old.len() - suffix]
        .iter()
        .chain(&new[prefix..new.len() - suffix])
    {
        cover(g, 0);
    }
    stable
}

fn retain(frame: &mut Frame, t: &Target, rect: Box2, stable: &[u8]) {
    use eframe::egui::Color32;
    let Some(proof) = t.proof.as_ref() else {
        return;
    };
    let old = frame
        .old
        .map(|x| (x * t.grid.density - 0.5).ceil() as usize);
    let x = rect[0] as usize;
    let y = rect[1] as usize;
    let proof = &proof.pixels;
    let width = frame.image.width();
    let end = (x + width).min(old[2]).min(proof.width());
    for (j, line) in std::sync::Arc::make_mut(&mut frame.image)
        .pixels
        .chunks_exact_mut(width)
        .enumerate()
    {
        let row = y + j;
        if row < old[1] || row >= old[3] || row >= proof.height() {
            continue;
        }
        for i in x.max(old[0])..end {
            if stable[j * width + i - x] == 0 {
                continue;
            }
            let p = proof.pixels[row * proof.width() + i];
            if p.r() == p.g() && p.g() == p.b() && p.a() == 255 {
                line[i - x] = Color32::from_black_alpha(255 - p.r());
            }
        }
    }
}
