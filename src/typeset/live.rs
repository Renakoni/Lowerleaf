//! Warm paragraph previews. Only the authoritative PDF owns the SyncTeX index.
mod ink;
mod shaped;
mod stock;
mod type1;
use crate::{
    project::Inputs,
    typeset::{Edition, engine, mapping},
};
use ab_glyph::{Font, FontArc, FontVec, GlyphId, PxScale};
use eframe::egui::{self, Color32, ColorImage};
use std::{
    fs,
    path::{Path, PathBuf},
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
            image: ColorImage::filled([242, 74], Color32::BLACK).into(),
            band: None,
            surface: Surface::Overlay,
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

#[cfg(windows)]
#[test]
#[ignore = "requires TeX Live and the bundled renderer"]
fn a_shifted_header_does_not_hide_the_paragraph_origin() -> anyhow::Result<()> {
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
\moveright 1sp\hbox to \linewidth{Header\hfil}
\bigskip

This paragraph shares its width with the header.

\end{document}
";
    fs::write(root.join(main), source)?;
    let inputs = Arc::new(Inputs::read(root, main)?);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut compiler = crate::typeset::Compiler::new()?;
    let doc = Arc::new(compiler.compile(root, main, inputs.clone(), &stop)?);
    let image = Arc::new(doc.raster(0, &stop)?);
    doc.inspect_paint(0);
    let live =
        Live::start(root, main, &inputs, egui::Context::default(), None).context("session")?;
    let after = source.replace("shares", "still shares");
    let edit = target(&doc, main, (&after, None), 0, &image, [None, None], &live)
        .and_then(|t| t.proof)
        .context("paragraph")?;
    let stock::Shape::Paragraph(line) = edit.shape else {
        anyhow::bail!("expected a paragraph")
    };
    assert_eq!(doc.column_x(0, line.width), None);
    assert!(edit.column.is_some());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires TeX Live and the bundled renderer"]
fn a_chapter_directive_does_not_hide_the_first_paragraph() -> anyhow::Result<()> {
    use anyhow::Context;
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let chapter = Path::new("chapter.tex");
    fs::write(
        root.join(main),
        "% !TeX program = lualatex\n\\documentclass{article}\n\\begin{document}\n\\input{chapter}\n\\newpage\nEnd.\n\\end{document}\n",
    )?;
    let body = "% !TeX root = main.tex\r\n  % chapter\r\nThe first paragraph is ordinary prose.\r\n\r\nMore prose follows.\r\n";
    fs::write(root.join(chapter), body)?;
    let inputs = Arc::new(Inputs::read(root, main)?);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let doc =
        Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs.clone(), &stop)?);
    let image = Arc::new(doc.raster(0, &stop)?);
    doc.inspect_paint(0);
    let live =
        Live::start(root, main, &inputs, egui::Context::default(), None).context("session")?;
    let edit = |text: &str| target(&doc, chapter, (text, None), 0, &image, [None, None], &live);
    assert!(edit(&body.replace("ordinary", "plain")).is_some());
    assert!(edit(&body.replace("% chapter", "New line")).is_none());
    Ok(())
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
        self.proof.is_some()
            && (overlaps(self.old, old)
                || self.others_in_flow().iter().any(|t| overlaps(t.old, old)))
    }

    fn others_in_flow(&self) -> &[Self] {
        self.proof
            .as_ref()
            .and_then(|p| p.flow.as_ref())
            .map_or(&[], |flow| &flow.parts)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Surface {
    Overlay,
    OverImage,
    // The worker has composed all the ink onto the paper already.
    Column,
}

#[derive(Clone)]
pub struct Frame {
    pub old: Box2,
    pub new: Box2,
    pub image: Arc<ColorImage>,
    pub band: Option<[f32; 3]>,
    pub surface: Surface,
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

// An empty manuscript has no glyph to match. Bind to its shipped
// placeholder instead of matching the entire source of a template.
fn first_paragraph(
    doc: &Edition,
    before: &str,
    after: &str,
    pixels: &Arc<ColorImage>,
    preview: impl FnOnce(&str, usize) -> Option<String>,
) -> Option<Target> {
    let [page] = doc.pages.as_slice() else {
        return None;
    };
    let [number] = page.words.as_ref() else {
        return None;
    };
    if number.text != "1" || doc.inputs.paths().count() != 1 {
        return None;
    }
    let old = crate::tex::body(before, false)?;
    if !before[old.clone()].trim().is_empty() {
        return None;
    }
    let text = after
        .strip_prefix(&before[..old.start])?
        .trim_end()
        .strip_suffix(r"\end{document}")?
        .trim();
    if text.is_empty() || text.contains(r"\LL") {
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
            flow: None,
            background: None,
            offset: 0,
            tight_edge: false,
            starts_page: false,
            prior_line: None,
            column: None,
            split: None,
            wrap: None,
            before: String::new(),
            after: preview(text, after[old.start..].find(text)? + old.start)?,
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
    doc: &Arc<Edition>,
    file: &Path,
    (after, last): (&str, Option<&str>),
    page: usize,
    proof: &Arc<ColorImage>,
    next: [Option<Arc<ColorImage>>; 2],
    live: &Live,
) -> Option<Target> {
    let (lm, other) = doc.roman_fonts;
    if (lm && !live.resident.latin_modern) || (other && live.resident.latin_modern) {
        // Glyph advances alone do not distinguish both families.
        return None;
    }
    let before = doc.inputs.texts.get(file)?.as_str();
    let mut changes = mapping::changed_bytes(before, after);
    if doc.pages.len() > 1
        && before[changes.0.clone()].contains('\n')
        && !before[changes.0.start..].contains(r"\begin{document}")
        && let Some(span) = doc.page_source(page, file)
    {
        changes = mapping::page_edit(before, after, changes, span);
    }
    let bind = |change| {
        paragraph(
            doc,
            file,
            (after, last, change),
            page,
            proof,
            next.clone(),
            live,
        )
    };
    if before[changes.0.clone()].contains('\n') && after[changes.1.clone()].contains('\n') {
        let spans = mapping::separated(before, after, changes.clone());
        if spans.len() > 1 {
            let mut edits = spans.into_iter().map(bind);
            let mut first = edits.next()??;
            let flow = first.proof.as_mut()?.flow.as_mut()?;
            flow.parts = edits.collect::<Option<_>>()?;
            return Some(first);
        }
    }
    bind(changes)
}

fn paragraph(
    doc: &Arc<Edition>,
    file: &Path,
    (after, last, (old_edit, new_edit)): (&str, Option<&str>, mapping::Change),
    page: usize,
    proof: &Arc<ColorImage>,
    next: [Option<Arc<ColorImage>>; 2],
    live: &Live,
) -> Option<Target> {
    let before = doc.inputs.texts.get(file)?.as_str();
    let alphabet = live.resident.alphabet;
    if old_edit.is_empty() && new_edit.is_empty() {
        return None;
    }
    // A common prefix can consume the paragraph separators. Keep them
    // with an insertion at EOF or before an unchanged display or heading.
    let (before, old_edit, new_edit) = if old_edit.start == before.len() {
        let body = before.trim_end();
        let at = new_edit.start.checked_sub(before.len() - body.len())?;
        (body, body.len()..body.len(), at..after.len())
    } else if old_edit.is_empty()
        && before[old_edit.start..].starts_with('\\')
        && let prefix = &before[..old_edit.start]
        && let body = prefix.trim_end_matches(['\r', '\n'])
        && let sep = &prefix[body.len()..]
        && sep.lines().count() >= 2
        && after[new_edit.clone()].ends_with(sep)
    {
        let at = new_edit.start.checked_sub(sep.len())?;
        (before, body.len()..body.len(), at..new_edit.end - sep.len())
    } else {
        (before, old_edit, new_edit)
    };
    let preview = |s: &str, start: usize| {
        if alphabet.paragraph(s).is_some() {
            return Some(s.to_owned());
        }
        if !(s.contains('$') || s.contains(r"\(") || s.contains(r"\["))
            || !after.get(start..)?.starts_with(s)
        {
            return None;
        }
        // The edit since the last keystroke can be inside a larger unsaved
        // insertion. The diff against the PDF alone cannot locate it.
        let edit = last.map_or_else(
            || new_edit.clone(),
            |last| mapping::changed_bytes(last, after).1,
        );
        let paired = match &after[edit.clone()] {
            "$$" => 1,
            r"(\)" | r"\(\)" | r"[\]" | r"\[\]" => 2,
            _ => 0,
        };
        alphabet.typing_math(s, (edit.end - paired).checked_sub(start)?)
    };
    if page == 0
        && doc.pages.len() == 1
        && doc.pages[0].words.len() == 1
        && let Some(first) = first_paragraph(doc, before, after, proof, preview)
    {
        return Some(first);
    }
    // Physical source lines commonly wrap in the middle of a TeX paragraph.
    // Never mistake an unsupported continuation for a paragraph break.
    // Validate the whole block, including markup split over source lines.
    let plain = |line: &str| {
        let line = line.trim();
        if stock::breaks::minipage_edge(line) || stock::breaks::display_edge(line) {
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
    // A deletion may start on the blank separator itself. Include the
    // adjoining paragraphs in the same request, including unsaved edits
    // on either side. The worker validates each literal independently.
    if old_edit.end > hi {
        hi = before[old_edit.end..]
            .find('\n')
            .map_or(before.len(), |n| old_edit.end + n);
    }
    if lo > 0
        && before[lo..hi]
            .lines()
            .next()
            .is_none_or(|l| l.trim().is_empty())
    {
        lo = before[..lo - 1].rfind('\n').map_or(0, |n| n + 1);
    }
    let section = live.resident.titles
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
        .headers
        .prefix(doc, &before[..lo], &before[hi..]);
    let centered = header.is_none() && before[lo..hi].trim_start().starts_with(r"\caption{");
    if centered
        && doc.inputs.texts.values().any(|s| {
            [r"\listoffigures", r"\listoftables", r"\nameref"]
                .iter()
                .any(|cmd| s.contains(cmd))
        })
    {
        return None;
    }
    let short = !section && header.is_none() && !centered && page == 0 && doc.pages.len() == 1;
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
    let simple = !section && header.is_none() && !centered && tail.is_none();
    if simple {
        // A leading file directive contributes no glyphs or line break.
        // Keep inline comments and edits to a comment in the checked text.
        lo += before[lo..old_edit.start]
            .split_inclusive('\n')
            .take_while(|line| {
                line.ends_with('\n') && line.trim_start_matches([' ', '\t']).starts_with('%')
            })
            .map(str::len)
            .sum::<usize>();
    }
    // The active paragraph can start after any number of font or layout
    // declarations. Only the engine knows which line first entered hmode.
    if simple && !doc.contexts.is_empty() && before[lo..old_edit.start].contains('\\') {
        let prefix = &before[lo..hi];
        let line = before[..lo].bytes().filter(|&c| c == b'\n').count() + 1;
        let end = line + prefix.lines().count();
        if let Some(tag) = doc.source_tag(page, file, end)
            && let Some(context) = doc.contexts.get(&(tag, end))
            && context.start > line
        {
            lo += prefix
                .split_inclusive('\n')
                .take(context.start - line)
                .map(str::len)
                .sum::<usize>();
        }
    }
    if old_edit.start < lo || old_edit.end > hi {
        return None;
    }
    // TeX tags the lines after a display with the end of the paragraph.
    // Reuse the shipped formula when only that continuation is being edited.
    let resumed = if simple
        && let Some(i) = before[lo..old_edit.start].rfind(r"\]")
        && let next = lo + i + 2
        && !before[next..hi].trim().is_empty()
        && alphabet.display_prefix(&before[lo..next]).is_some()
    {
        lo = next;
        true
    } else {
        false
    };
    let words = &doc.pages.get(page)?.words;
    let draft_start = new_edit.start.checked_sub(old_edit.start - lo)?;
    let updated = after.get(draft_start..new_edit.end + (hi - old_edit.end))?;
    let original = &before[lo..hi];
    let lines = std::cell::LazyCell::new(|| {
        let first = before[..lo].bytes().filter(|b| *b == b'\n').count() + 1;
        first..first + original.lines().count()
    });
    let (original, updated) = match &continuation {
        Some(more) => (more.old.as_str(), more.new.as_str()),
        None => (original, updated),
    };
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
    let multiple = simple && original.lines().any(|s| s.trim().is_empty());
    let split = if simple
        && !multiple
        && [original, updated]
            .into_iter()
            .all(|s| s.trim_start().starts_with(char::is_alphabetic))
    {
        stock::joined::locate(doc, page, file, lines.end)
    } else {
        None
    };
    let mut endpoint = None;
    let group = if let Some((_, shape, n, area)) = &split {
        Some((*shape, *n, *area, ""))
    } else if multiple {
        let mut parts = original.lines().enumerate().peekable();
        let mut span: Option<(crate::typeset::edition::LineContext, usize, Box2, &str)> = None;
        while let Some((i, s)) = parts.next() {
            if s.trim().is_empty()
                || parts
                    .peek()
                    .is_some_and(|(_, next)| !next.trim().is_empty())
            {
                continue;
            }
            let (ctx, n, bounds) = doc.math_lines(page, file, lines.start + i + 1)?;
            if let Some((first, count, area, _)) = &mut span {
                if first.width != ctx.width
                    || first.indent != ctx.indent
                    || area[0] != bounds[0]
                    || bounds[1] <= area[3]
                {
                    return None;
                }
                first.next_height = ctx.next_height;
                *count += n;
                area[3] = bounds[3];
            } else {
                span = Some((ctx, n, bounds, ""));
            }
        }
        let (ctx, n, bounds, prefix) = span?;
        Some((stock::Shape::Paragraph(ctx), n, bounds, prefix))
    } else if title.is_some() {
        title
    } else if header.is_some() || resumed {
        let (p, n, area) = doc.math_lines(page, file, lines.end)?;
        if resumed && p.indent != 0 {
            return None;
        }
        Some((stock::Shape::Paragraph(p), n, area, ""))
    } else if original.contains(r"\[") {
        if let Some(prefix) = alphabet.display_prefix(original)
            && alphabet.display_prefix(updated) == Some(prefix)
        {
            let ((width, indent), area) =
                doc.display_shape(page, file, lines.clone(), prefix.is_empty())?;
            // One leading line plus TeX's three virtual lines per display.
            Some((stock::Shape::Display(width, indent), 4, area, prefix))
        } else {
            alphabet.paragraph(original)?;
            let (p, n, area, end) = doc.display_paragraph(page, file, lines.clone())?;
            endpoint = Some(end);
            Some((stock::Shape::Paragraph(p), n, area, ""))
        }
    } else if original.trim_start().starts_with(r"\begin{tabular}") {
        if alphabet.tabular(original)? != alphabet.tabular(updated)? {
            return None;
        }
        let (width, indent, area) = doc.table_shape(page, file, lines.clone())?;
        Some((stock::Shape::Table(width, indent), 1, area, ""))
    } else if (original.contains('$') || original.contains(r"\(") || original.contains(r"\LLFoot{"))
        && !centered
    {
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
    if !simple && (updated.trim().is_empty() || updated.starts_with(['\r', '\n']))
        || (tail.is_none()
            && !updated
                .split('\n')
                .all(|s| plain(s) || simple && s.trim().is_empty()))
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
                // Poppler may group a whole inline formula into a word
                // crossing the end of an overfull line. The native worker
                // must still match the old glyph sequence and its ink.
                let crossing = matches!(shape, stock::Shape::Paragraph(_))
                    && l < area[2]
                    && area[2] < r
                    && l >= area[0];
                (leading.binary_search(&i).is_ok()
                    || (crossing || (area[0]..=area[2]).contains(&((l + r) * 0.5)))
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
            if centered || tail.is_some() || paragraph.contains(['\\', '$']) {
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
        if centered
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
    let touches_next = !centered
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
    let proof = {
        let draft = if matches!(group, None | Some((stock::Shape::Paragraph(_), ..))) {
            preview(updated, draft_start)?
        } else {
            updated.to_owned()
        };
        let end = endpoint.unwrap_or(lines.end);
        let line = if resumed { end } else { lines.start };
        let tag = (line..=end).find_map(|n| doc.source_tag(page, file, n))?;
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
            // The matched line distinguishes equal-width columns and headers.
            // Their origins can differ by one sp, affecting PDF kerning.
            box_x = Some(x);
            stock::Shape::Paragraph(shape)
        };
        let width = match shape {
            stock::Shape::Paragraph(ctx) => ctx.width,
            stock::Shape::Caption(w) | stock::Shape::Display(w, _) | stock::Shape::Table(w, _) => w,
        };
        Some(stock::Proof {
            inputs: doc.inputs.clone(),
            flow: (simple
                && wrap.is_none()
                && background.is_none()
                && matches!(shape, stock::Shape::Paragraph(_)))
            .then(|| stock::Flow {
                doc: doc.clone(),
                lines: (tag, line)..=(tag, end),
                after_display: resumed,
                next,
                parts: Vec::new(),
            }),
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
            after: draft,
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
    target: Target,
}
enum Input {
    Edit(Box<Request>),
    Prime((i32, i32)),
    Page(u64, usize, Arc<ColorImage>),
    End,
}
pub struct PageNeed {
    pub page: usize,
    pub inspect: bool,
}
enum Update {
    Patch(u64, Vec<(usize, Frame)>),
    NeedPage(u64, PageNeed),
}
pub struct Live {
    input: mpsc::Sender<Input>,
    frames: mpsc::Receiver<Update>,
    pub waiting: Option<PageNeed>,
    resident: stock::Worker,
    pub serial: u64,
    pub submitted: Option<std::time::Instant>,
}
impl Live {
    pub(crate) fn match_fonts(
        &mut self,
        doc: &Edition,
        root: &Path,
        main: &Path,
        ctx: &egui::Context,
    ) {
        if !self.resident.latin_modern
            && doc.roman_fonts == (true, false)
            && let Some(worker) = stock::start(&doc.inputs, root, main, ctx.clone(), Some(doc))
        {
            *self = worker;
        }
        if self.resident.warm_body
            && let Some(size) = doc.body_sample()
        {
            self.resident.warm_body = false;
            let _ = self.input.send(Input::Prime(size));
        }
    }
    pub fn start(
        root: &Path,
        main: &Path,
        inputs: &Inputs,
        ctx: egui::Context,
        doc: Option<&Edition>,
    ) -> Option<Self> {
        stock::start(inputs, root, main, ctx, doc)
    }
    pub fn next_frame(&mut self) -> Option<Vec<(usize, Frame)>> {
        while let Ok(update) = self.frames.try_recv() {
            match update {
                Update::Patch(id, frames) if id == self.serial => return Some(frames),
                Update::NeedPage(id, need) if id == self.serial => self.waiting = Some(need),
                _ => {}
            }
        }
        None
    }
    pub fn resume(&mut self, pixels: Arc<ColorImage>) {
        if let Some(need) = self.waiting.take() {
            let _ = self.input.send(Input::Page(self.serial, need.page, pixels));
        }
    }

    pub fn edit(&mut self, file: &Path, target: Option<Target>) {
        self.serial += 1;
        self.waiting = None;
        self.submitted = target.is_some().then(std::time::Instant::now);
        let Some(target) = target else { return };
        let _ = self.input.send(Input::Edit(Box::new(Request {
            serial: self.serial,
            file: file.into(),
            target,
        })));
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.input.send(Input::End);
    }
}
