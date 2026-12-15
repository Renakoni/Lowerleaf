//! Warm paragraph previews. Only the authoritative PDF owns the SyncTeX index.
mod ink;
mod shaped;
mod stock;
mod type1;
use crate::{
    platform::command,
    project::Inputs,
    typeset::{Edition, engine, mapping},
};
use ab_glyph::{Font, FontArc, FontVec, GlyphId, PxScale};
use eframe::egui::{self, Color32, ColorImage};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, mpsc},
    thread,
};

const BP: f32 = 1. / 65781.76;
// Poppler scales the long edge uniformly, then rounds the two image
// dimensions up to whole pixels. The viewer stretches that texture back
// across the exact page bounds. Reproduce both steps for the live layer.
#[derive(Clone, Copy)]
struct Grid {
    density: f32,
    stretch: [f32; 2],
}

impl Grid {
    fn new([w, h]: [f32; 2], [cols, rows]: [usize; 2]) -> Self {
        let density = Edition::RASTER_EDGE as f32 / w.max(h);
        let stretch = [w * density / cols as f32, h * density / rows as f32];
        Self { density, stretch }
    }

    fn align(self, mut frame: Frame) -> Frame {
        for bounds in [&mut frame.old, &mut frame.new] {
            for (v, k) in bounds.iter_mut().zip(self.stretch.into_iter().cycle()) {
                *v *= k;
            }
        }
        if let Some([l, r, y]) = &mut frame.band {
            *l *= self.stretch[0];
            *r *= self.stretch[0];
            *y *= self.stretch[1];
        }
        frame
    }
}
#[test]
fn overlay_pixels_land_on_the_full_page_grid() {
    for (size, pixels) in [
        ([612., 792.], [1314, 1700]),
        ([841.89, 595.28], [1700, 1203]),
    ] {
        let grid = Grid::new(size, pixels);
        let area = [800., 630., 1042., 704.].map(|v| v / grid.density);
        let frame = grid.align(Frame {
            old: area,
            new: area,
            image: ColorImage::filled([242, 74], Color32::BLACK),
            band: None,
            backed: false,
            verified_rules: vec![],
        });
        for [l, t, r, b] in [frame.old, frame.new] {
            let x = pixels[0] as f32 / size[0];
            let y = pixels[1] as f32 / size[1];
            assert!((l * x - 800.).abs() < 0.001 && (t * y - 630.).abs() < 0.001);
            assert!(((r - l) * x - 242.).abs() < 0.001 && ((b - t) * y - 74.).abs() < 0.001);
        }
    }
}

type Box2 = [f32; 4];
pub struct Target {
    page: usize,
    grid: Grid,
    old: Box2,
    first: Box2,
    rows: usize,
    others: Vec<Box2>,
    proof: Option<stock::Proof>,
}
impl Target {
    pub fn covers(&self, old: Box2) -> bool {
        self.proof.is_some() && overlaps(self.old, old)
    }
}

pub struct Frame {
    pub old: Box2,
    pub new: Box2,
    pub image: ColorImage,
    pub band: Option<[f32; 3]>,
    pub backed: bool,
    pub verified_rules: Vec<Box2>,
}
fn overlaps(a: Box2, b: Box2) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}
fn union(a: Box2, b: Box2) -> Box2 {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn same_opening(before: &str, after: &str) -> bool {
    before
        .trim_start()
        .chars()
        .next()
        .is_some_and(|c| "《（【“‘".contains(c) && after.trim_start().starts_with(c))
}

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn use_rtex(inputs: &Inputs, main: &Path) -> bool {
    let source = &inputs.texts[main];
    inputs.driver(main) == "-lualatex"
        && !stock::standard(source)
        && !stock::figures(inputs, main)
        && inputs
            .texts
            .iter()
            .filter(|(p, _)| crate::project::is_tex(p))
            .all(|(_, t)| {
                !t.contains("ctex")
                    && !t.contains("luatexja")
                    && !t.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c))
            })
}

// Never re-run a caption command or its counter. Recover the printed prefix
// from a unique, single-line caption and leave labels outside the worker.
pub(super) fn caption_label(kind: &mapping::Word, number: &mapping::Word) -> bool {
    let suffix = match kind.text.as_str() {
        "Figure" | "Table" | "图" | "表" => ':',
        "Fig." => '.',
        _ => return false,
    };
    number.text.strip_suffix(suffix).is_some_and(|label| {
        label
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    })
}

fn caption(words: &[mapping::Word], old: &str, new: &str) -> Option<(String, String)> {
    fn parts(s: &str) -> Option<(String, &str)> {
        let (text, tail) = s.trim().strip_prefix(r"\caption{")?.split_once('}')?;
        if !tail.is_empty() {
            let label = tail.trim().strip_prefix(r"\label{")?.strip_suffix('}')?;
            if !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":-. _".contains(&b))
            {
                return None;
            }
        }
        if text.trim().is_empty() || text.contains(['{', '}', '\n', '\r']) {
            return None;
        }
        // Feed only balanced, literal inline math into the existing grammar.
        let mut rest = text;
        let mut line = String::new();
        while let Some((left, body)) = rest.split_once(r"\(") {
            let (math, right) = body.split_once(r"\)")?;
            if text.contains('$') || math.trim().is_empty() || math.contains('\\') {
                return None;
            }
            line.push_str(left);
            line.push('$');
            line.push_str(math);
            line.push('$');
            rest = right;
        }
        line.push_str(rest);
        (!line.contains('\\')).then_some((line, tail))
    }
    let (a, t) = parts(old)?;
    let (b, u) = parts(new)?;
    if t != u || a == b {
        return None;
    }
    let visible = compact(&stock::Alphabet::default().visible(&a)?);
    let (matched, _) = mapping::paragraph_words(words, &visible)?;
    let start = *matched.first()?;
    let kind = &words[start.checked_sub(2)?];
    let number = &words[start - 1];
    if !caption_label(kind, number)
        || words[start - 1..=*matched.last()?]
            .iter()
            .any(|w| (w.row, w.block) != (kind.row, kind.block))
    {
        return None;
    }
    let line = |s: &str| {
        if kind.text == "Fig." {
            // IEEEtran uses one unbreakable space before the number, two after.
            format!("Fig.~{}~~{s}", number.text)
        } else {
            format!("{} {} {s}", kind.text, number.text)
        }
    };
    Some((line(&a), line(&b)))
}

// The built-in empty template has no glyph to match. Its one indented
// placeholder and its footer are both present in the shipped page.
fn first_paragraph(
    doc: &Edition,
    before: &str,
    after: &str,
    pixels: &Arc<ColorImage>,
) -> Option<Target> {
    let [page] = doc.pages.as_slice() else {
        return None;
    };
    let [number] = page.words.as_ref() else {
        return None;
    };
    if number.text != "1"
        || doc.inputs.paths().count() != 1
        || after.len() > before.len() + stock::MAX_BYTES
    {
        return None;
    }
    let old = crate::tex::body(before, false)?;
    let text = after
        .strip_prefix(&before[..old.start])?
        .trim_end()
        .strip_suffix(r"\end{document}")?
        .trim();
    if text.is_empty() || text.contains(['\\', '$']) || text.lines().any(|l| l.trim().is_empty()) {
        return None;
    }
    let (shape, [x, y], room) = doc.empty_line()?;
    let area = [0., 0., page.size[0], y + room as f32 * BP];
    let paint = page.paint.get()?;
    if number.bounds[1] <= area[3] || !paint.allows(area) || !paint.glyphs(area)?.is_empty() {
        return None;
    }
    let anchor = [x, y, x + 1., y + 1.];
    Some(Target {
        page: 0,
        grid: Grid::new(page.size, pixels.size),
        old: anchor,
        first: anchor,
        rows: 0,
        others: vec![number.bounds],
        proof: Some(stock::Proof {
            inputs: doc.inputs.clone(),
            background: None,
            offset: 0,
            tight_edge: false,
            starts_page: false,
            prior_line: None,
            column: None,
            split: None,
            wrap: None,
            before: String::new(),
            after: text.into(),
            shape: stock::Shape::Paragraph(shape),
            room: Some(room),
            glyphs: Vec::new(),
            rules: Vec::new(),
            size: page.size,
            pixels: pixels.clone(),
        }),
    })
}

// Bind a live paragraph to the exact text of the last PDF. Never paint over neighbouring
// material if global pagination moved or if the page contains multiple identical blocks.
pub fn target(
    doc: &Edition,
    file: &Path,
    after: &str,
    page: usize,
    proof: &Arc<ColorImage>,
    live: &Live,
) -> Option<Target> {
    let stock = live.stock();
    if let Some(worker) = &live.resident {
        let (lm, other) = doc.roman_fonts;
        if (lm && !worker.latin_modern) || (other && worker.latin_modern) {
            // With both families loaded, the glyph advances alone do not
            // identify the face. Let the native page preview handle it.
            return None;
        }
    }
    let alphabet = live
        .resident
        .as_ref()
        .map(|w| w.alphabet)
        .unwrap_or_default();
    let before = doc.inputs.texts.get(file)?;
    let (old_edit, new_edit) = mapping::changed_bytes(before, after);
    if old_edit.is_empty() && new_edit.is_empty() {
        return None;
    }
    if stock && page == 0 && before == crate::project::draft::Template::Blank.source() {
        return first_paragraph(doc, before, after, proof);
    }
    // Physical source lines commonly wrap in the middle of a TeX paragraph.
    // Never mistake an unsupported continuation for a paragraph break.
    // Validate the whole block, including markup split over source lines.
    let plain = |line: &str| {
        let line = line.trim();
        if !stock {
            return !line.is_empty()
                && !line.contains(['\\', '$'])
                && alphabet.visible(line).is_some();
        }
        if stock::breaks::minipage_edge(line) {
            return false;
        }
        !matches!(
            line,
            "" | r"\begin{document}"
                | r"\end{document}"
                | r"\par"
                | r"\begin{CJK*}{UTF8}{gbsn}"
                | r"\end{CJK*}"
                | r"\begin{CJK}{UTF8}{gbsn}"
                | r"\end{CJK}"
                | r"\begin{center}"
                | r"\end{center}"
                | r"\centering"
                | r"\end{table}"
                | r"\end{table*}"
                | r"\clearpage"
                | r"\newpage"
                | r"\maketitle"
                | r"\begin{abstract}"
                | r"\end{abstract}"
        ) && !line.split_once('{').is_some_and(|(cmd, body)| {
            matches!(
                cmd.strip_suffix('*').unwrap_or(cmd),
                r"\chapter" | r"\section" | r"\subsection" | r"\subsubsection"
            ) && body
                .strip_suffix('}')
                .is_some_and(|title| !title.contains(['{', '}']))
        })
    };
    let mut lo = before[..old_edit.start].rfind('\n').map_or(0, |n| n + 1);
    let mut hi = old_edit.start
        + before[old_edit.start..]
            .find('\n')
            .unwrap_or(before.len() - old_edit.start);
    let section = live.resident.as_ref().is_some_and(|w| w.titles)
        && before[lo..hi]
            .trim()
            .split_once('{')
            .is_some_and(|(cmd, _)| {
                matches!(
                    cmd.strip_suffix('*').unwrap_or(cmd),
                    r"\section" | r"\subsection" | r"\subsubsection"
                )
            });
    let header = live
        .resident
        .as_ref()
        .and_then(|w| w.headers.prefix(doc, &before[..lo], &before[hi..]));
    let centered =
        header.is_none() && stock && before[lo..hi].trim_start().starts_with(r"\caption{");
    if centered
        && doc.inputs.texts.values().any(|s| {
            [r"\listoffigures", r"\listoftables", r"\nameref"]
                .iter()
                .any(|cmd| s.contains(cmd))
        })
    {
        return None;
    }
    let short =
        stock && !section && header.is_none() && !centered && page == 0 && doc.pages.len() == 1;
    let continuation = if short {
        stock::continuation(&doc.inputs, file, before, after)
    } else {
        None
    };
    let tail = if continuation.is_some() {
        Some((0, before.len()))
    } else if short && doc.inputs.paths().count() == 1 {
        stock::tail(before, after, old_edit.start)
    } else {
        None
    };
    if !section && !plain(&before[lo..hi]) && tail.is_none() {
        return None;
    }
    while !section && !centered && header.is_none() && tail.is_none() && lo > 0 {
        let end = lo - 1;
        let start = before[..end].rfind('\n').map_or(0, |i| i + 1);
        if !plain(&before[start..end]) || before[start..end].trim() == r"\end{wrapfigure}" {
            break;
        }
        lo = start;
    }
    while !section && !centered && header.is_none() && tail.is_none() && hi < before.len() {
        let start = hi + 1;
        let end = start + before[start..].find('\n').unwrap_or(before.len() - start);
        if !plain(&before[start..end]) {
            break;
        }
        hi = end;
    }
    if let Some(edges) = tail {
        (lo, hi) = edges;
    }
    if old_edit.start < lo || old_edit.end > hi {
        return None;
    }
    let words = &doc.pages.get(page)?.words;
    let updated = &after[lo..hi - old_edit.len() + new_edit.len()];
    let original = &before[lo..hi];
    if stock && original.len().max(updated.len()) > stock::MAX_BYTES {
        return None;
    }
    let lines = std::cell::LazyCell::new(|| {
        let first = before[..lo].bytes().filter(|b| *b == b'\n').count() + 1;
        first..first + original.lines().count()
    });
    let (original, updated) = match &continuation {
        Some(more) => (more.old.as_str(), more.new.as_str()),
        None => (original, updated),
    };
    let simple = !section && header.is_none() && stock && !centered && tail.is_none();
    let texts = [original, updated];
    if texts.iter().any(|s| s.contains(r"\LL")) {
        return None;
    }
    // Keep source line numbers from the unmodified paragraph. Only the
    // private worker and the glyph matcher see the substituted digits.
    let title = if section {
        let (mut p, 1, area) = doc.math_lines(page, file, lines.start)? else {
            return None;
        };
        p.indent = 0;
        Some((stock::Shape::Paragraph(p), 1, area, ""))
    } else {
        None
    };
    let pair;
    let (original, updated) = if let Some((_, _, area, _)) = title {
        pair = stock::heading(doc, page, area, original, updated)?;
        (pair.0.as_str(), pair.1.as_str())
    } else if let Some(h) = &header {
        if texts
            .iter()
            .any(|s| s.trim().is_empty() || s.contains(['\\', '\n']))
        {
            return None;
        }
        pair = (
            format!("{h}{}", original.trim()),
            format!("{h}{}", updated.trim()),
        );
        (pair.0.as_str(), pair.1.as_str())
    } else if simple
        && texts.iter().any(|s| {
            [r"\ref{", r"\pageref{", r"\cite{", r"\footnote{"]
                .iter()
                .any(|p| s.contains(p))
        })
    {
        pair = doc.fixed_numbers(page, file, lines.end, original, updated)?;
        (pair.0.as_str(), pair.1.as_str())
    } else {
        (original, updated)
    };
    let split = if simple
        && doc.pages.len() > 1
        && original.is_ascii()
        && updated.is_ascii()
        && [original, updated].into_iter().all(|s| {
            s.trim_start()
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
        }) {
        stock::joined::locate(doc, page, file, lines.end)
    } else {
        None
    };
    let group = if let Some((_, shape, n, area)) = &split {
        Some((*shape, *n, *area, ""))
    } else if title.is_some() {
        title
    } else if header.is_some() {
        let (p, n, area) = doc.math_lines(page, file, lines.end)?;
        Some((stock::Shape::Paragraph(p), n, area, ""))
    } else if stock && original.contains(r"\[") {
        let prefix = alphabet.display_prefix(original)?;
        if alphabet.display_prefix(updated)? != prefix {
            return None;
        }
        let ((width, indent), area) =
            doc.display_shape(page, file, lines.clone(), prefix.is_empty())?;
        // One leading line plus TeX's three virtual lines per display.
        Some((stock::Shape::Display(width, indent), 4, area, prefix))
    } else if stock && original.trim_start().starts_with(r"\begin{tabular}") {
        if alphabet.tabular(original)? != alphabet.tabular(updated)? {
            return None;
        }
        let (width, indent, area) = doc.table_shape(page, file, lines.clone())?;
        Some((stock::Shape::Table(width, indent), 1, area, ""))
    } else if stock && (original.contains('$') || original.contains(r"\LLFoot{")) && !centered {
        doc.math_lines(page, file, lines.end)
            .map(|(p, n, area)| (stock::Shape::Paragraph(p), n, area, ""))
    } else {
        None
    };
    if (original.contains(r"\LLFoot") || original.contains(r"\LLSquare"))
        && split.as_ref().is_some_and(|(s, ..)| s.head)
    {
        return None;
    }
    let wrap = if simple
        && group.is_none()
        && page == 0
        && doc.pages.len() == 1
        && (lo == 0 && before[hi..].trim().is_empty()
            || before[..lo].trim_end().ends_with(r"\end{wrapfigure}"))
        && [original, updated]
            .iter()
            .all(|s| s.is_ascii() && !s.contains(['\\', '$']))
    {
        doc.around(file, lo, lines.end)
    } else {
        None
    };
    let labels;
    let (paragraph, updated) = if centered {
        labels = caption(words, &before[lo..hi], updated)?;
        (labels.0.as_str(), labels.1.as_str())
    } else {
        (original, updated)
    };
    if updated.trim().is_empty()
        || updated.starts_with(['\r', '\n'])
        || (tail.is_none() && !updated.split('\n').all(plain))
        || (stock
            && matches!(group, None | Some((stock::Shape::Paragraph(_), ..)))
            && alphabet.visible(updated).is_none())
    {
        return None;
    }
    let (matched, mut old) = if let Some((shape, _, area, prefix)) = group {
        // Text extraction may reorder table columns or the limits of a sum.
        // Select words by the shipped box, then verify the whole glyph sequence.
        let leading = if prefix.is_empty() {
            Vec::new()
        } else {
            mapping::paragraph_words(words, &compact(&alphabet.visible(prefix)?))?.0
        };
        let indices: Vec<_> = words
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let [l, t, r, b] = w.bounds;
                // The origin of a classic math extension glyph can be
                // outside its nominal text box, even for an ordinary radical.
                let extension = matches!(shape, stock::Shape::Paragraph(_))
                    && matches!(w.text.as_str(), "√" | "∑" | "∏" | "∫")
                    && b >= area[1]
                    && t <= area[3];
                (leading.binary_search(&i).is_ok()
                    || (area[0]..=area[2]).contains(&((l + r) * 0.5))
                        && (extension || (area[1]..=area[3]).contains(&((t + b) * 0.5))))
                .then_some(i)
            })
            .collect();
        // A table strut includes padding that belongs to neither its ink nor
        // the following paragraph. Erase only the actual words and outlines.
        let mut old = indices.iter().map(|&i| words[i].bounds).reduce(union)?;
        if matches!(shape, stock::Shape::Paragraph(_)) {
            old[1] = area[1].min(old[1]).max(area[1] - 1.);
            old[3] = area[3].max(old[3]).min(area[3] + 1.);
        }
        (indices, old)
    } else {
        let needle = compact(&alphabet.visible(paragraph)?);
        mapping::sequence_words(words, &needle, tail.is_some() || wrap.is_some()).or_else(|| {
            if !stock || centered || tail.is_some() || paragraph.contains(['\\', '$']) {
                return None;
            }
            doc.occurrence(page, file, lines.end, &needle)
        })?
    };
    let first = words[*matched.first()?].bounds;
    let last = words[*matched.last()?].bounds;
    let mut others = words
        .iter()
        .enumerate()
        .filter(|(i, _)| matched.binary_search(i).is_err())
        .map(|(_, w)| w.bounds)
        .collect::<Vec<_>>();
    // Poppler reports font boxes, which overlap on adjacent lines even when their ink
    // is separated. Cut at a white scanline in the overlap on the actual PDF page.
    // Scan the target column, including the full width of neighbours whose
    // exclusion box we trim. Ink in a different column cannot be erased here.
    let mut column = [0., doc.pages[page].size[0]];
    for b in &others {
        if (old[1]..old[3]).contains(&((b[1] + b[3]) * 0.5)) {
            if b[2] <= old[0] {
                column[0] = column[0].max((b[2] + old[0]) * 0.5);
            } else if old[2] <= b[0] {
                column[1] = column[1].min((old[2] + b[0]) * 0.5);
            }
        }
    }
    let sx = proof.width() as f32 / doc.pages[page].size[0];
    let left = (column[0] * sx).floor().max(0.) as usize;
    let right = ((column[1] * sx).ceil() as usize).min(proof.width());
    if left >= right {
        return None;
    }
    let sy = proof.height() as f32 / doc.pages[page].size[1];
    let paper = if simple
        && group.is_none()
        && wrap.is_none()
        && !paragraph.contains(['\\', '$'])
        && !updated.contains(['\\', '$'])
    {
        doc.pages[page]
            .paint
            .get()?
            .paper(old)
            .filter(|b| b.width() == proof.width())
    } else {
        None
    };
    let white_cut = |lo: f32, hi: f32, below: bool, at_top: bool| {
        let (left, right) = if at_top && let Some(w) = &wrap {
            (
                left.max((w.band[0] * sx).floor() as usize),
                right.min((w.band[1] * sx).ceil() as usize),
            )
        } else {
            (left, right)
        };
        if left >= right {
            return None;
        }
        // A subpixel overlap of two font boxes (especially math limits)
        // may contain no pixel centres. Check the touching pixel rows and
        // keep the actual cut inside the requested interval.
        let first = (lo * sy).floor().max(0.) as usize;
        let last = ((hi * sy).ceil() as usize).saturating_sub(1);
        let mut rows = (first..=last.min(proof.height() - 1)).filter(|&y| {
            let row = &proof.pixels[y * proof.width() + left..y * proof.width() + right];
            if let Some(back) = paper {
                back.span(y, left..right) == Some(row)
            } else {
                row.iter().all(|&p| p == Color32::WHITE)
            }
        });
        (if below { rows.next_back() } else { rows.next() })
            .map(|y| ((y as f32 + 0.5) / sy).clamp(lo, hi))
    };
    let (top, bottom) = (old[1], old[3]);
    let above = others
        .iter()
        .filter(|&&b| overlaps(old, b) && b[1] < top)
        .map(|b| b[3])
        .reduce(f32::max);
    let below = others
        .iter()
        .filter(|&&b| overlaps(old, b) && b[3] > bottom)
        .map(|b| b[1])
        .reduce(f32::min);
    if let Some(hi) = above {
        if hi >= (first[3] + top) * 0.5 {
            return None;
        }
        old[1] = white_cut(top, hi + 1. / sy, false, true)?;
        for b in others
            .iter_mut()
            .filter(|b| b[0] >= column[0] && b[2] <= column[1] && b[1] < top && b[3] <= hi)
        {
            b[3] = b[3].min(old[1]);
        }
    } else {
        // A font's extraction box can miss the tips of its ascenders. Erase to
        // the nearest white row so a replaced character leaves no old pixels.
        // Pixel centers can be up to a row inside rounded extraction bounds.
        let height = first[3] - first[1];
        old[1] = if let Some(y) = white_cut(top - height * 0.5, top + 1. / sy, true, true) {
            top.min(y)
        } else if centered {
            // A LuaTeX line box can extend into the figure. Require a
            // white separator and still check both sets of ink outlines.
            white_cut(top, top + height / 3., true, true)?
        } else {
            return None;
        };
    }
    let gap = if let Some(lo) = below {
        if lo <= (last[1] + bottom) * 0.5 {
            return None;
        }
        white_cut(lo - 1. / sy, bottom, true, false)
    } else {
        white_cut(
            bottom - 1. / sy,
            bottom + (last[3] - last[1]) * 0.5,
            false,
            false,
        )
        .map(|y| y.max(bottom))
    };
    old[3] = if let Some(y) = gap {
        y
    } else {
        // Descenders and ascenders can share a horizontal band. Only split
        // a plain paragraph at a unique boundary between disjoint ink.
        if !stock
            || centered
            || group.is_some()
            || proof.height() < proof.width()
            || paragraph.contains(['\\', '$'])
            || updated.contains(['\\', '$'])
        {
            return None;
        }
        let last_row = (bottom * sy).ceil() as usize;
        let start = below.map_or(last_row, |lo| (lo * sy).floor() as usize);
        let pixel = |i, j| proof.pixels[j * proof.width() + i];
        let mut cuts = (start.max(1)..=last_row.min(proof.height() - 1)).filter(|&y| {
            let mut upper = false;
            let mut lower = false;
            for i in left..right {
                let x = (i as f32 + 0.5) / sx;
                if pixel(i, y - 1) != Color32::WHITE {
                    upper = true;
                    if !matched.iter().any(|&k| {
                        let [l, _, r, b] = words[k].bounds;
                        l <= x && x <= r && b >= bottom - 1. / sy
                    }) || (i.saturating_sub(2)..=(i + 2).min(proof.width() - 1))
                        .any(|k| pixel(k, y) != Color32::WHITE)
                    {
                        return false;
                    }
                }
                if pixel(i, y) != Color32::WHITE {
                    lower = true;
                    let lo = below.unwrap_or(y as f32 / sy);
                    if !others.iter().any(|&[l, t, r, b]| {
                        l <= x && x <= r && t >= lo && t <= (y + 2) as f32 / sy && b > bottom
                    }) {
                        return false;
                    }
                }
            }
            upper && lower
        });
        let y = cuts.next()?;
        if cuts.next().is_some() {
            return None;
        }
        y as f32 / sy
    };
    // A positive gap between font boxes may be smaller than the
    // extension to the white pixel center. Keep the witnessed cut as
    // a hard boundary for both the prior ink and its replacement.
    let touches_next = stock
        && !centered
        && group.is_none()
        && below.is_none()
        && old[3] > bottom
        && (old[3] - bottom) * sy <= 1.
        && !paragraph.contains(['\\', '$'])
        && !updated.contains(['\\', '$'])
        && others.iter().any(|&b| b[1] >= bottom && overlaps(old, b));
    if let Some(lo) = below.or(touches_next.then_some(bottom)) {
        for b in others
            .iter_mut()
            .filter(|b| b[0] >= column[0] && b[2] <= column[1] && b[3] > bottom && b[1] >= lo)
        {
            b[1] = b[1].max(old[3]);
        }
    }
    let tight_edge = gap.is_none() || touches_next;
    if tight_edge {
        // Neither the original nor the replacement outlines may cross the cut.
        others.push([column[0], old[3], column[1], old[3] + 1. / sy]);
    }
    if others.iter().any(|&b| overlaps(old, b)) {
        return None;
    }
    let grid = Grid::new(doc.pages[page].size, proof.size);
    // Poppler may split a single baseline at hanging CJK punctuation.
    // Prefer the number of shipped lines matched against the actual glyphs.
    let mut rows = group.map(|(_, rows, _, _)| rows);
    let proof = if stock {
        let (line, end) = (lines.start, lines.end);
        if !(line..=end).any(|n| doc.contains_source_line(page, file, n)) {
            return None;
        }
        let p = &doc.pages[page];
        let paint = p.paint.get()?;
        let mut background = None;
        let glyphs = if let Some(w) = &wrap {
            let [a, b, y] = w.band;
            let top = [a - 1., old[1], b + 1., y];
            let bottom = [old[0], y, old[2], old[3]];
            if !paint.allows(top) || !paint.allows(bottom) || tight_edge {
                return None;
            }
            let mut g = paint.glyphs(top)?;
            g.extend(paint.glyphs(bottom)?);
            g
        } else if paper.is_some() {
            let (g, b) = paint.on_image(old)?;
            background = Some(b);
            g
        } else {
            paint.glyphs(old)?
        };
        let mut box_x = None;
        let shape = if let Some((shape, _, _, _)) = group {
            shape
        } else if let Some(w) = &wrap {
            rows = Some(w.count);
            stock::Shape::Paragraph(w.context)
        } else if centered {
            rows = Some(1);
            let (w, x) = doc.caption_box(page, file, line, &glyphs, old)?;
            box_x = Some(x);
            stock::Shape::Caption(w)
        } else {
            let (shape, count, x) = doc.paragraph_shape(
                page,
                |p| p == file || continuation.as_ref().is_some_and(|c| p == c.parent),
                &glyphs,
                paragraph,
                same_opening(paragraph, updated),
                before[hi..]
                    .lines()
                    .nth(1)
                    .filter(|line| line.trim() == r"\end{minipage}")
                    .map(|_| end),
            )?;
            rows = Some(count);
            // The matched SyncTeX box distinguishes columns of equal width.
            box_x = (doc.driver == "-xelatex").then_some(x);
            stock::Shape::Paragraph(shape)
        };
        let width = match shape {
            stock::Shape::Paragraph(ctx) => ctx.width,
            stock::Shape::Caption(w) | stock::Shape::Display(w, _) | stock::Shape::Table(w, _) => w,
        };
        Some(stock::Proof {
            inputs: doc.inputs.clone(),
            background,
            offset: lo,
            tight_edge,
            starts_page: paint.first() == glyphs.first().copied(),
            prior_line: if box_x.is_some() {
                paint.lines.previous(*glyphs.first()?)
            } else {
                None
            },
            column: box_x.or_else(|| doc.column_x(page, width)),
            split: split.map(|v| v.0),
            wrap: wrap.map(|w| (w.command, w.band)),
            before: paragraph.into(),
            after: updated.into(),
            shape,
            room: if continuation.is_some()
                || !centered
                    && group.is_none()
                    && page + 1 == doc.pages.len()
                    && doc.inputs.paths().count() == 1
                    && stock::terminal(before, lo, hi, updated)
            {
                doc.last_space(glyphs.last()?[1], doc.driver == "-lualatex")
            } else {
                None
            },
            glyphs,
            rules: paint.rules_in(old).collect(),
            size: p.size,
            pixels: proof.clone(),
        })
    } else {
        None
    };
    Some(Target {
        page,
        grid,
        old,
        first,
        rows: rows.unwrap_or_else(|| {
            matched
                .chunk_by(|a, b| words[*a].row == words[*b].row)
                .count()
        }),
        others,
        proof,
    })
}

struct Request {
    serial: u64,
    file: PathBuf,
    text: String,
    target: Option<Target>,
}
enum Input {
    Edit(Box<Request>),
    Message(Value),
    End,
}
pub struct Live {
    input: mpsc::Sender<Input>,
    pub frames: mpsc::Receiver<(u64, Frame)>,
    rtex: Option<Rtex>,
    resident: Option<stock::Worker>,
    pub serial: u64,
    pub submitted: Option<std::time::Instant>,
}
struct Rtex {
    child: Child,
    _cache: tempfile::TempDir,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}
impl Live {
    pub fn stock(&self) -> bool {
        self.rtex.is_none()
    }
    pub(crate) fn match_fonts(
        &mut self,
        doc: &Edition,
        root: &Path,
        main: &Path,
        ctx: &egui::Context,
    ) {
        if self.resident.as_ref().is_some_and(|w| !w.latin_modern)
            && doc.roman_fonts == (true, false)
            && let Some(worker) = stock::start(&doc.inputs, root, main, ctx.clone(), true)
        {
            *self = worker;
        }
    }
    pub fn start(root: &Path, main: &Path, inputs: &Inputs, ctx: egui::Context) -> Option<Self> {
        if !use_rtex(inputs, main) {
            return stock::start(inputs, root, main, ctx, false);
        }
        let bundle = std::env::current_exe()
            .ok()?
            .parent()?
            .join("engine/bin")
            .join(if cfg!(windows) { "rtex.exe" } else { "rtex" });
        let exe = std::env::var_os("LOWERLEAF_RTEX")
            .or_else(|| std::env::var_os("FOLIO_RTEX"))
            .map(PathBuf::from)
            .unwrap_or(bundle);
        let cache = tempfile::tempdir().ok()?;
        let mut cmd = command(exe.to_str()?);
        let mut child = cmd
            .args(["serve", "--project"])
            .arg(root)
            .arg("--main")
            .arg(main)
            .arg("--build")
            .arg(cache.path())
            .args(["--compile-timeout-ms", "1800", "--pass-timeout-ms", "45000"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        #[cfg(windows)]
        let job = match crate::platform::windows::job(&child) {
            Ok(job) => job,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        };
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (input, rx) = mpsc::channel();
        let (tx, frames) = mpsc::channel();
        let reader = input.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                // LayoutUpdate also arrives here: its page display lists aren't needed for
                // drawing the authoritative PDF, so keep only events relevant to live edits.
                if (line.contains("\"ParagraphUpdate\"") || line.contains("\"reply\":"))
                    && let Ok(v) = serde_json::from_str(&line)
                    && reader.send(Input::Message(v)).is_err()
                {
                    break;
                }
            }
            let _ = reader.send(Input::End);
        });
        thread::spawn(move || {
            let mut pending: VecDeque<Request> = VecDeque::new();
            let mut flight: Option<Request> = None;
            let mut confirmed: HashMap<PathBuf, String> = HashMap::new();
            let mut last = 0;
            let mut target = None;
            let mut ack = None;
            let mut early: Option<Value> = None;
            let mut fonts = HashMap::new();
            let mut cache = ink::Cache::default();
            while let Ok(event) = rx.recv() {
                let update = match event {
                    Input::End => break,
                    Input::Edit(request) => {
                        last = request.serial;
                        target = None;
                        ack = None;
                        early = None;
                        pending.retain(|q| q.file != request.file);
                        pending.push_back(*request);
                        None
                    }
                    Input::Message(v) if v.get("reply").is_some() => {
                        let Some(request) = flight.take() else {
                            continue;
                        };
                        if v["reply"] == "error" {
                            // A rejected byte edit loses its base. Resend the newest whole
                            // buffer once; never place further patches on an unconfirmed base.
                            if confirmed.remove(&request.file).is_some()
                                && !pending.iter().any(|q| q.file == request.file)
                            {
                                pending.push_front(request);
                            }
                            None
                        } else {
                            confirmed.insert(request.file, request.text);
                            if request.serial == last && v["result"]["routed"] == "fast" {
                                target = request.target;
                                ack = v["result"]["edit_id"]
                                    .as_u64()
                                    .zip(v["result"]["source_revision"].as_u64());
                                early.take()
                            } else {
                                None
                            }
                        }
                    }
                    Input::Message(v) if flight.is_some() => {
                        if early
                            .as_ref()
                            .is_none_or(|old| old["edit_id"].as_u64() <= v["edit_id"].as_u64())
                        {
                            early = Some(v);
                        }
                        None
                    }
                    Input::Message(v) => Some(v),
                };
                if let Some(v) = update
                    && ack.is_some()
                    && v["edit_id"]
                        .as_u64()
                        .zip(v["versions"]["source_revision"].as_u64())
                        == ack
                    && v["status"] == "ok"
                    && v["context_stale"] == false
                    && v["pagination_stale"] == false
                    && let Some(t) = target.take()
                    && let Some(frame) = raster(&v, &t, &mut fonts, &mut cache)
                {
                    let _ = tx.send((last, frame));
                    ctx.request_repaint();
                }
                if flight.is_none()
                    && let Some(request) = pending.pop_front()
                {
                    // Session startup reads from disk asynchronously. Establish the base
                    // explicitly the first time each file is used, then ship only changed bytes.
                    let line = if let Some(before) = confirmed.get(&request.file) {
                        let (old, new) = mapping::changed_bytes(before, &request.text);
                        json!({"cmd":"edit","path":request.file,"start":old.start,"end":old.end,"text":&request.text[new]})
                    } else {
                        json!({"cmd":"set_document","path":request.file,"text":request.text})
                    };
                    if writeln!(stdin, "{line}")
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                    early = None;
                    flight = Some(request);
                }
            }
        });
        Some(Self {
            input,
            frames,
            resident: None,
            rtex: Some(Rtex {
                child,
                _cache: cache,
                #[cfg(windows)]
                _job: job,
            }),
            serial: 0,
            submitted: None,
        })
    }
    pub fn edit(&mut self, file: &Path, text: &str, target: Option<Target>) {
        self.serial += 1;
        self.submitted = (self.stock() && target.is_some()).then(std::time::Instant::now);
        if self.stock() && target.is_none() {
            return;
        }
        let _ = self.input.send(Input::Edit(Box::new(Request {
            serial: self.serial,
            file: file.into(),
            text: if self.stock() {
                String::new()
            } else {
                text.into()
            },
            target,
        })));
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.input.send(Input::End);
        if let Some(worker) = self.resident.take() {
            worker.stop();
        }
    }
}
impl Drop for Rtex {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = command("taskkill")
                .args(["/T", "/F", "/PID", &self.child.id().to_string()])
                .output();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn num(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32)
}
fn raster(
    v: &Value,
    t: &Target,
    fonts: &mut HashMap<(String, u32), ink::Face>,
    cache: &mut ink::Cache,
) -> Option<Frame> {
    let density = t.grid.density;
    let dl = &v["dl"];
    let mut outlines = Vec::new();
    let frags = v["fragments"].as_array()?;
    if frags.len() != 1 {
        return None;
    }
    let frag = &frags[0];
    if frag["page"].as_u64()? as usize != t.page + 1 || frag["approximate"] == true {
        return None;
    }
    let baselines = frag["baselines"].as_array()?;
    let rows = dl["lines"].as_array()?;
    // rtex may already have rebuilt its own layout. Check the page actually
    // displayed too: shrinking a paragraph moves the following text upwards.
    if baselines.len() != rows.len() || rows.len() != t.rows || frag["first_line"] != 1 {
        return None;
    }
    let baseline = num(baselines.first()?)? * BP;
    if baseline < t.first[1] - 1. || baseline > t.first[3] + 1. {
        return None;
    }
    for (i, row) in rows.iter().enumerate() {
        let x = num(&frag["xs"][i])? - num(&row["x"])?;
        let y = num(&baselines[i])? - num(&row["y"])?;
        for item in row["items"].as_array()? {
            if item[0] != "g" {
                return None;
            }
            let desc = &dl["fonts"][item[1].as_i64()?.to_string()];
            if num(&desc["slant"]).unwrap_or(0.) != 0. {
                return None;
            }
            let file = desc["filename"].as_str()?;
            let index = desc["subfont"].as_u64().unwrap_or(1).saturating_sub(1) as u32;
            let key = (file.to_owned(), index);
            if !fonts.contains_key(&key) {
                fonts.insert(key.clone(), ink::Face::open(fs::read(file).ok()?, index)?);
            }
            let font = fonts.get(&key)?;
            let px = num(&desc["size"])? * BP * density;
            let extend = num(&desc["extend"]).filter(|x| *x != 0.).unwrap_or(1000.) / 1000.;
            let scale = PxScale {
                x: px * extend * (1. + num(&item[7]).unwrap_or(0.) / 1e6),
                y: px,
            };
            let id = GlyphId(u16::try_from(item[3].as_u64()?).ok()?);
            if let Some(g) = cache.place(
                font,
                id,
                scale,
                (x + num(&item[4])?) * BP * density,
                (y + num(&item[5])?) * BP * density,
            ) {
                outlines.push(g);
            }
        }
    }
    Some(t.grid.align(ink::compose(t, outlines, density)?))
}
