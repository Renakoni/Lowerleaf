//! A direct numerical edit in a formula or a table. Only change a temporary
//! raster after finding the printed value by its source line AND coordinates.
mod fonts;
use super::*;
use anyhow::ensure;
pub(crate) use fonts::sources;
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream};
use std::sync::atomic::Ordering;

pub(crate) struct Change {
    line: usize,
    table: bool,
    old: String,
    new: String,
}

// Avoid macro arguments, hidden text, dimensions and TeX conditionals.
// A number followed by a unit is just as likely to control the layout.
fn context(head: &str, tail: &str, digits: usize) -> Option<(usize, bool)> {
    let (prior, left) = head.rsplit_once('\n')?;
    let (right, next) = tail.split_once('\n')?;
    let safe = |s: &str| !s.contains(['\\', '%', '#', '$', '&', '~']);
    if let Some(row) = right.trim_end().strip_suffix(r"\\") {
        let plain = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit() || b" .&\t-".contains(&b))
        };
        let tab = prior.rsplit_once(r"\begin{tabular}{")?.1;
        let cols = tab.split_once('}')?.0;
        if cols.len() >= 2
            && cols.bytes().all(|b| b"lcr".contains(&b))
            && !tab.contains(r"\end{tabular}")
            && plain(left)
            && plain(row)
            && (left.trim().is_empty() || left.trim_end().ends_with('&'))
            && (row.trim().is_empty() || row.trim_start().starts_with('&'))
        {
            return Some((0, true));
        }
    }
    if let Some(body) = left
        .strip_suffix("^{")
        .or_else(|| (digits == 1).then(|| left.strip_suffix('^')).flatten())
        && prior
            .lines()
            .next_back()?
            .trim_start()
            .starts_with(r"\begin{equation}")
        && next.lines().next()?.trim() == r"\end{equation}"
        && safe(&body.replace(r"\frac", ""))
        && safe(right)
        && right.chars().all(|c| "}) .,".contains(c))
    {
        // TeX materializes the math list at the end of the display.
        return Some((1, false));
    }
    let (prefix, expr, rest) = if let Some((prefix, expr)) = left.rsplit_once(r"\(") {
        (prefix, expr, right.trim_start().strip_prefix(r"\)")?)
    } else {
        let (prefix, expr) = left.rsplit_once('$')?;
        (prefix, expr, right.trim_start().strip_prefix('$')?)
    };
    (safe(prefix)
        && !prefix.contains(['{', '}'])
        && safe(expr)
        && expr.trim_end().ends_with(['=', '<', '>', '+', '-'])
        && !rest.starts_with('$'))
    .then_some((0, false))
}

pub(crate) fn change(before: &str, after: &str) -> Option<Change> {
    if before.len() != after.len() {
        return None;
    }
    let (mut range, _) = mapping::changed_bytes(before, after);
    let numeric = |b: &u8| b.is_ascii_digit() || *b == b'.';
    if range.is_empty() || !before.as_bytes()[range.clone()].iter().all(numeric) {
        return None;
    }
    while range.start > 0 && numeric(&before.as_bytes()[range.start - 1]) {
        range.start -= 1;
    }
    while before.as_bytes().get(range.end).is_some_and(numeric) {
        range.end += 1;
    }
    let old = &before[range.clone()];
    let new = after.get(range.clone())?;
    if !old
        .bytes()
        .zip(new.bytes())
        .all(|(a, b)| (a == b'.' && a == b) || (a.is_ascii_digit() && b.is_ascii_digit()))
    {
        return None;
    }
    let head = &before[..range.start];
    let (extra, table) = context(head, &before[range.end..], range.len())?;
    if let Some((a, b)) = old.split_once('.')
        && (!table || a.is_empty() || b.is_empty() || b.contains('.'))
    {
        return None;
    }
    let body = head
        .rsplit_once(r"\begin{document}")
        .map_or(head, |(_, s)| s);
    if body.lines().any(|s| {
        let line = s.split('%').next().unwrap_or_default();
        line.contains(r"\if") || line.contains(r"\If") || line.contains(r"\else")
    }) {
        return None;
    }
    Some(Change {
        line: head.bytes().filter(|&b| b == b'\n').count() + 1 + extra,
        table,
        old: old.into(),
        new: new.into(),
    })
}

#[test]
fn long_numeric_edits_still_require_equal_width_candidates() {
    let before = format!(
        "{}\\begin{{document}}\nSolve $x=123456789012345$.\n",
        "% notes\n".repeat(150_000)
    );
    let after = before.replace("345$", "901$");
    assert!(change(&before, &after).is_some());
    assert!(change(&before, &before.replace("345$", "9012$")).is_none());
}

impl Change {
    fn locate(&self, doc: &Edition, file: &Path, n: usize) -> Result<[f32; 4]> {
        ensure!(doc.contains_source_line(n, file, self.line));
        let path = doc.pdf.with_extension("synctex");
        // Scan to the requested sheet without loading the entire SyncTeX file.
        use std::io::{BufRead, BufReader};
        let mut input = BufReader::new(fs::File::open(path)?);
        let mut buf = Vec::new();
        let mut required = vec!["Unit:1", "Magnification:1000", "X Offset:0", "Y Offset:0"];
        let page = format!("{{{}", n + 1);
        let mut content = false;
        loop {
            buf.clear();
            ensure!(
                input.read_until(b'\n', &mut buf)? > 0,
                "missing SyncTeX sheet"
            );
            let row = buf.trim_ascii_end();
            if !content {
                required.retain(|key| key.as_bytes() != row);
                content = row == b"Content:";
            } else if row == page.as_bytes() {
                break;
            }
        }
        ensure!(required.is_empty());
        let mut lines = String::new();
        loop {
            let offset = lines.len();
            ensure!(input.read_line(&mut lines)? > 0, "incomplete SyncTeX sheet");
            if lines[offset..].starts_with('}') {
                break;
            }
        }
        let mut ids = doc.sync.aliases.iter().filter(|(_, (_, p))| p == file);
        let (tag, _) = ids.next().context("source")?;
        ensure!(ids.next().is_none());
        let target = format!("x{tag},{}:", self.line);
        let points = lines
            .lines()
            .filter_map(|s| {
                let (x, y) = s.strip_prefix(&target)?.split_once(',')?;
                Some((
                    x.parse::<u32>().ok()? as f32 / 65781.76,
                    y.parse::<u32>().ok()? as f32 / 65781.76,
                ))
            })
            .collect::<Vec<_>>();
        ensure!(!points.is_empty());
        let mut words = doc.pages[n].words.iter().filter_map(|w| {
            if w.text != self.old {
                return None;
            }
            let [_, top, right, bottom] = w.bounds;
            let (_, y) = points
                .iter()
                .find(|&&(x, y)| (x - right).abs() < 0.15 && (top..=bottom).contains(&y))?;
            Some((w.bounds, *y))
        });
        let (found, baseline) = words.next().context("position")?;
        ensure!(words.next().is_none(), "repeated value");
        if self.table {
            // The zero-width strut in the row must cover the typeface's
            // ascent and descent. Equal advances alone do not fix row height.
            let [left, top, _, bottom] = found;
            let mark = format!("r{tag},");
            let fits = lines
                .lines()
                .filter_map(|s| {
                    let (_, coords) = s.strip_prefix(&mark)?.split_once(':')?;
                    let (at, dimensions) = coords.split_once(":0,")?;
                    let (x, y) = at.split_once(',')?;
                    let (h, d) = dimensions.split_once(',')?;
                    let bp = |s: &str| s.parse::<u32>().ok().map(|n| n as f32 / 65781.76);
                    Some((bp(x)?, bp(y)?, bp(h)?, bp(d)?))
                })
                .any(|(x, y, h, d)| {
                    x <= left && y == baseline && y - (h - d) <= top && y + d >= bottom
                });
            ensure!(fits, "row height");
        }
        Ok(found)
    }
}

const NAMES: [&str; 10] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
];

struct Position {
    at: usize,
    font: Option<(ObjectId, Stream)>,
}

fn check_face(
    files: &[PathBuf],
    pdf: &Document,
    face: &Dictionary,
    c: &Change,
    size: f32,
    width: f32,
) -> Result<Option<(ObjectId, Stream)>> {
    ensure!(face.get(b"Subtype")?.as_name()? == b"Type1" && face.has(b"ToUnicode"));
    let desc = face.get_deref(b"FontDescriptor", pdf)?.as_dict()?;
    ensure!(desc.has(b"FontFile"));
    let set = std::str::from_utf8(desc.get(b"CharSet")?.as_str()?)?;
    let mut unicode = face.clone();
    unicode.remove(b"Encoding");
    let Encoding::UnicodeMapEncoding(map) = unicode.get_font_encoding(pdf)? else {
        anyhow::bail!("encoding")
    };
    let start = u8::try_from(face.get(b"FirstChar")?.as_i64()?)?;
    let widths = face.get_deref(b"Widths", pdf)?.as_array()?;
    let advance = |code: u8| -> Result<f32> {
        ensure!(map.get(u32::from(code), 1).as_deref() == Some(&[u16::from(code)][..]));
        let i = code.checked_sub(start).context("first")?;
        Ok(widths.get(usize::from(i)).context("last")?.as_float()?)
    };
    let mut total = 0.;
    let mut missing = false;
    for (a, b) in c.old.bytes().zip(c.new.bytes()) {
        let old = advance(a)?;
        ensure!(old > 0. && old == advance(b)?);
        total += old;
        missing |= b.is_ascii_digit() && !set.split('/').any(|s| s == NAMES[(b - b'0') as usize]);
    }
    ensure!((total * size / 1000. - width).abs() < 0.1, "scale");
    if missing {
        Ok(Some(fonts::supply(files, pdf, face, c)?))
    } else {
        Ok(None)
    }
}

fn positions(
    files: &[PathBuf],
    pdf: &Document,
    page: ObjectId,
    data: &[u8],
    c: &Change,
    width: f32,
) -> Result<Vec<Position>> {
    let fonts = pdf.get_page_fonts(page)?;
    let literal = format!("({})", c.old);
    let mut places = data
        .windows(literal.len())
        .enumerate()
        .filter_map(|(i, p)| (p == literal.as_bytes()).then_some(i + 1));
    let mut stack = Vec::new();
    let mut current = None;
    let mut found = Vec::new();
    for op in lopdf::content::Content::decode(data)?.operations {
        let args = &op.operands;
        match op.operator.as_str() {
            "q" => stack.push(current),
            "Q" => current = stack.pop().context("stack")?,
            "Tf" => {
                let [name, size] = args.as_slice() else {
                    anyhow::bail!("Tf")
                };
                current = fonts
                    .get(name.as_name()?)
                    .map(|f| (*f, size.as_float().ok()));
            }
            "TJ" | "Tj" => {
                ensure!(args.len() == 1);
                let parts = if op.operator == "TJ" {
                    args[0].as_array()?
                } else {
                    args
                };
                for part in parts {
                    if let Object::String(bytes, lopdf::StringFormat::Literal) = part
                        && bytes == c.old.as_bytes()
                    {
                        let index = places.next().context("literal")?;
                        if let Some((face, Some(size))) = current
                            && let Ok(font) = check_face(files, pdf, face, c, size, width)
                        {
                            found.push(Position { at: index, font });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    ensure!(
        places.next().is_none() && !found.is_empty(),
        "ambiguous string"
    );
    Ok(found)
}

fn localized(before: &ColorImage, after: &ColorImage, size: [f32; 2], area: [f32; 4]) -> bool {
    if before.size != after.size {
        return false;
    }
    let [l, t, r, b] = area;
    let sx = before.width() as f32 / size[0];
    let sy = before.height() as f32 / size[1];
    let mut changed = false;
    for (i, (x, y)) in before.pixels.iter().zip(&after.pixels).enumerate() {
        if x == y {
            continue;
        }
        let u = (i % before.width()) as f32;
        let v = (i / before.width()) as f32;
        if u < l * sx - 2. || u > r * sx + 2. || v < t * sy - 2. || v > b * sy + 2. {
            return false;
        }
        changed = true;
    }
    changed
}

impl Change {
    pub(crate) fn render(
        &self,
        doc: &Edition,
        base: &ColorImage,
        file: &Path,
        n: usize,
        stop: &AtomicBool,
    ) -> Result<ColorImage> {
        Edition::check_pdf_memory(&doc.pdf)?;
        let area = self.locate(doc, file, n)?;
        ensure!(!stop.load(Ordering::Relaxed));
        let job = lopdf::IncrementalDocument::load(&doc.pdf)?;
        let pdf = job.get_prev_documents();
        let page = pdf.page_iter().nth(n).context("page")?;
        let streams = pdf.get_page_contents(page);
        ensure!(streams.len() == 1);
        let data = pdf.get_page_content(page)?;
        let places = positions(&doc.type_one, pdf, page, &data, self, area[2] - area[0])?;
        let dir = tempdir()?;
        let path = dir.path().join("draft.pdf");
        for Position { at, font } in places {
            ensure!(!stop.load(Ordering::Relaxed));
            let mut next = data.clone();
            next[at..at + self.old.len()].copy_from_slice(self.new.as_bytes());
            let mut test = job.clone();
            if let Some((id, data)) = font {
                test.new_document.objects.insert(id, data.into());
                test.clone().save(&path)?;
                let restored = Edition::raster_pdf(&path, n, stop)?;
                if restored.size != base.size || restored.pixels != base.pixels {
                    continue;
                }
            }
            test.new_document
                .objects
                .insert(streams[0], Stream::new(Dictionary::new(), next).into());
            test.save(&path)?;
            let image = Edition::raster_pdf(&path, n, stop)?;
            if localized(base, &image, doc.pages[n].size, area) {
                return Ok(image);
            }
        }
        anyhow::bail!("changed pixels outside number")
    }
}
