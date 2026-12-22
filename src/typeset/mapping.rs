use std::ops::Range;

#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub bounds: [f32; 4],
    pub block: usize,
    pub row: usize,
}

pub struct Page {
    pub size: [f32; 2],
    pub words: std::sync::Arc<[Word]>,
    pub paint: std::sync::OnceLock<super::paint::Paint>,
}

impl Page {
    pub fn allows_block(&self, anchor: [f32; 3]) -> bool {
        self.paint
            .get()
            .is_some_and(|p| p.allows([0., anchor[1] - 4., self.size[0], self.size[1]]))
    }

    /// PDF-space limit of an inline field, stopping before its neighbouring column or artwork.
    pub fn input_right(&self, words: std::ops::Range<usize>) -> Option<f32> {
        let ink = self
            .words
            .get(words)?
            .iter()
            .map(|w| w.bounds)
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })?;
        let right = self
            .words
            .iter()
            .map(|w| w.bounds)
            .filter(|r| r[0] >= ink[2] && r[1] < ink[3] && r[3] > ink[1])
            .fold(self.size[0], |end, r| end.min(r[0]));
        self.paint.get()?.right_of_text(ink, right)
    }
}

fn invalid_xml(c: char) -> bool {
    (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
}

// Reuse the native word stream on reopening. Position and text come
// from the same verified PDF. Paint and hit targets are rebuilt.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) fn save_words(pages: &[Page], elapsed: std::time::Duration, key: [u8; 32]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut data = Vec::new();
    data.extend_from_slice(&(elapsed.as_micros() as u64).to_le_bytes());
    data.extend_from_slice(&(pages.len() as u32).to_le_bytes());
    for page in pages {
        for v in page.size {
            data.extend_from_slice(&v.to_le_bytes());
        }
        for w in page.words.iter() {
            for n in [w.text.len() + 1, w.block, w.row] {
                data.extend_from_slice(&(n as u32).to_le_bytes());
            }
            for v in w.bounds {
                data.extend_from_slice(&v.to_le_bytes());
            }
            data.extend_from_slice(w.text.as_bytes());
        }
        data.extend_from_slice(&0u32.to_le_bytes());
    }
    let hash = Sha256::new()
        .chain_update(key)
        .chain_update(&data)
        .finalize();
    data.extend_from_slice(&hash);
    data
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub(super) fn saved_words(data: &[u8], key: [u8; 32]) -> Option<(Vec<Page>, std::time::Duration)> {
    use sha2::{Digest, Sha256};
    let (payload, expected) = data.split_last_chunk::<32>()?;
    let hash = Sha256::new()
        .chain_update(key)
        .chain_update(payload)
        .finalize();
    if hash[..] != expected[..] {
        return None;
    }
    let (time, words) = payload.split_first_chunk::<8>()?;
    let elapsed = std::time::Duration::from_micros(u64::from_le_bytes(*time));
    Some((word_map(words).ok()?, elapsed))
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn saved_coordinates_require_the_same_proof_and_an_intact_stream() {
    let page = Page {
        size: [419.75, 512.5],
        words: [Word {
            text: "例 ∇f".into(),
            bounds: [10.125, 20., 53.75, 32.5],
            block: 7,
            row: 9,
        }]
        .into(),
        paint: Default::default(),
    };
    let time = std::time::Duration::from_micros(3520);
    let mut bytes = save_words(std::slice::from_ref(&page), time, [4; 32]);
    let (read, cost) = saved_words(&bytes, [4; 32]).unwrap();
    assert_eq!(cost, time);
    assert_eq!(read[0].size, page.size);
    let word = &read[0].words[0];
    assert_eq!(word.text, page.words[0].text);
    assert_eq!(word.bounds, page.words[0].bounds);
    assert_eq!((word.block, word.row), (7, 9));
    assert!(read[0].paint.get().is_none());
    assert!(saved_words(&bytes, [5; 32]).is_none());
    assert!(saved_words(&bytes[..12], [4; 32]).is_none());
    bytes[24] ^= 1;
    assert!(saved_words(&bytes, [4; 32]).is_none());
}

// The private extractor writes the same page dimensions, block and row
// indices and six-decimal coordinates without converting them to XML.
pub(super) fn word_map(mut input: impl std::io::Read) -> anyhow::Result<Vec<Page>> {
    use std::io::Read;
    fn number(input: &mut impl Read) -> std::io::Result<u32> {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }
    fn coords<const N: usize>(input: &mut impl Read) -> std::io::Result<[f32; N]> {
        let mut xy = [0.; N];
        for v in &mut xy {
            *v = f32::from_bits(number(input)?);
        }
        Ok(xy)
    }
    let mut pages = Vec::new();
    for _ in 0..number(&mut input)? {
        let size = coords(&mut input)?;
        let mut words = Vec::new();
        while let Some(len) = number(&mut input)?.checked_sub(1) {
            let block = number(&mut input)? as usize;
            let row = number(&mut input)? as usize;
            let bounds = coords(&mut input)?;
            let mut text = String::new();
            let got = (&mut input).take(len.into()).read_to_string(&mut text)?;
            anyhow::ensure!(got == len as usize, "PDF 文字记录不完整");
            if text.contains(invalid_xml) {
                text = text.replace(invalid_xml, "\u{fffd}");
            }
            words.push(Word {
                text,
                bounds,
                block,
                row,
            });
        }
        pages.push(Page {
            size,
            words: words.into(),
            paint: Default::default(),
        });
    }
    anyhow::ensure!(!pages.is_empty(), "PDF 没有页面");
    Ok(pages)
}

// pdftotext emits one page element at a time. Release the XML and its DOM
// after each page. Keep the envelope for validation and accept compact XHTML
// from versions that do not put the page terminator on its own line.
pub fn pages(input: impl std::io::Read) -> anyhow::Result<Vec<Page>> {
    use std::io::BufRead;
    let mut input = std::io::BufReader::new(input);
    let mut xml = Vec::new();
    let mut start = None;
    let mut pages = Vec::new();
    loop {
        let line = xml.len();
        if input.read_until(b'\n', &mut xml)? == 0 {
            break;
        }
        if line == 0 && xml == b"LW1\n" {
            return word_map(input);
        }
        match xml[line..].trim_ascii() {
            b"<doc>" => start = Some(xml.len()),
            b"</page>" if let Some(first) = start => {
                append_pages(std::str::from_utf8(&xml[first..])?, &mut pages)?;
                xml.truncate(first);
            }
            _ => {}
        }
    }
    append_pages(std::str::from_utf8(&xml)?, &mut pages)?;
    anyhow::ensure!(!pages.is_empty(), "PDF 没有页面");
    Ok(pages)
}

fn append_pages(xml: &str, pages: &mut Vec<Page>) -> anyhow::Result<()> {
    // Poppler can emit unmapped math glyphs as literal control characters in its XHTML.
    // Keep the word and its bounding box without treating the glyph as source text.
    let clean;
    let xml = if xml.contains(invalid_xml) {
        clean = xml.replace(invalid_xml, "\u{fffd}");
        &clean
    } else {
        xml
    };
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..Default::default()
        },
    )?;
    let number = |node: roxmltree::Node<'_, '_>, attr| -> anyhow::Result<f32> {
        Ok(node
            .attribute(attr)
            .ok_or_else(|| anyhow::anyhow!("PDF 缺少坐标 {attr}"))?
            .parse()?)
    };
    for page in doc.descendants().filter(|n| n.has_tag_name("page")) {
        let mut words = Vec::new();
        for (index, block) in page
            .descendants()
            .filter(|n| n.has_tag_name("block"))
            .enumerate()
        {
            for (row, line) in block
                .children()
                .filter(|n| n.has_tag_name("line"))
                .enumerate()
            {
                for w in line.children().filter(|n| n.has_tag_name("word")) {
                    let word = Word {
                        text: w.text().unwrap_or_default().into(),
                        block: index,
                        row,
                        bounds: [
                            number(w, "xMin")?,
                            number(w, "yMin")?,
                            number(w, "xMax")?,
                            number(w, "yMax")?,
                        ],
                    };
                    #[cfg(target_os = "macos")]
                    if split_sentences(&word, &mut words) {
                        continue;
                    }
                    words.push(word);
                }
            }
        }
        pages.push(Page {
            paint: Default::default(),
            size: [number(page, "width")?, number(page, "height")?],
            words: words.into(),
        });
    }
    Ok(())
}

// One entry per printed character. Runs distinguish the inside/outside of a formatting command.
// Unknown commands invalidate the whole line: their output may be identical to literal text.
struct Character {
    value: char,
    source: Range<usize>,
    run: usize,
}

fn visible(line: &str) -> Option<Vec<Character>> {
    let mut chars = line.char_indices().peekable();
    let mut out = Vec::new();
    let (mut depth, mut run) = (0u32, 0usize);
    while let Some((at, c)) = chars.next() {
        match c {
            '%' => break,
            '\\' => {
                let (start, next) = chars.next()?;
                if next == ' ' {
                    continue;
                }
                if "%&#_$".contains(next) {
                    out.push(Character {
                        value: next,
                        source: at..start + 1,
                        run,
                    });
                    continue;
                }
                while chars.next_if(|(_, c)| c.is_ascii_alphabetic()).is_some() {}
                let (end, brace) = chars.next()?;
                if brace != '{'
                    || !matches!(
                        &line[start..end],
                        "emph" | "textbf" | "textit" | "textrm" | "textsf" | "textnormal"
                    )
                {
                    return None;
                }
                depth += 1;
                run += 1;
            }
            '}' => {
                depth = depth.checked_sub(1)?;
                run += 1;
            }
            // Keep numeric inline math as read-only alignment context.
            // Generated glyphs never own a writable source range.
            '$' => {
                let end = line[at + 1..].find('$')? + at + 1;
                let math = line[at + 1..end]
                    .replace(r"\times", "×")
                    .replace(r"\%", "%");
                if !math.chars().any(|c| c.is_ascii_digit()) {
                    return None;
                }
                for value in math.chars().filter(|c| !c.is_whitespace()) {
                    if !value.is_ascii_digit() && !"×%:.".contains(value) {
                        return None;
                    }
                    out.push(Character {
                        value,
                        source: at..at,
                        run,
                    });
                }
                while chars.next_if(|(i, _)| *i <= end).is_some() {}
                run += 1;
            }
            '~' => {}
            '-' if chars.next_if(|&(_, c)| c == '-').is_some() => {
                let em = chars.next_if(|&(_, c)| c == '-').is_some();
                out.push(Character {
                    value: if em { '—' } else { '–' },
                    source: at..at,
                    run,
                });
                run += 1;
            }
            '{' | '&' | '#' | '_' | '^' => return None,
            '\'' => out.push(Character {
                value: '’',
                source: at..at,
                run,
            }),
            c if c.is_whitespace() => {}
            c => out.push(Character {
                value: c,
                source: at..at + c.len_utf8(),
                run,
            }),
        }
    }
    (depth == 0 && !out.is_empty()).then_some(out)
}

// PDF extraction sometimes represents one printed glyph by a Unicode ligature.
pub fn printed(s: &str) -> String {
    s.replace('ﬀ', "ff")
        .replace('ﬁ', "fi")
        .replace('ﬂ', "fl")
        .replace('ﬃ', "ffi")
        .replace('ﬄ', "ffl")
}

/// Extend a verified hit only across literal, adjacent source text on the same PDF row.
/// Markup, source newlines and nontrivial whitespace are edit boundaries.
pub fn editable_run(
    source: &str,
    locate_neighbor: impl Fn(usize) -> Option<Range<usize>>,
    page: &Page,
    index: usize,
    token: Range<usize>,
) -> (Range<usize>, Range<usize>, usize) {
    let anchor = &page.words[index];
    let mut words = index..index + 1;
    let mut bytes = token.clone();
    if source[token.clone()] == printed(&anchor.text) {
        let neighbor = |i: usize| {
            let word = page.words.get(i)?;
            if (word.block, word.row) != (anchor.block, anchor.row) {
                return None;
            }
            let range = locate_neighbor(i)?;
            (source[range.clone()] == printed(&word.text)).then_some(range)
        };
        while let Some(i) = words.start.checked_sub(1)
            && let Some(prev) = neighbor(i)
            && matches!(source.get(prev.end..bytes.start), Some("" | " "))
        {
            words.start = i;
            bytes.start = prev.start;
        }
        while let Some(next) = neighbor(words.end)
            && matches!(source.get(bytes.end..next.start), Some("" | " "))
        {
            words.end += 1;
            bytes.end = next.end;
        }
    }
    let offset = source[bytes.start..token.start].chars().count();
    (words, bytes, offset)
}

pub fn line_range(text: &str, one_based: usize) -> Option<Range<usize>> {
    let mut pos = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if i + 1 == one_based {
            return Some(pos..pos + line.trim_end_matches(['\r', '\n']).len());
        }
        pos += line.len();
    }
    None
}

/// Match the complete visible phrase, tolerating discretionary line-end hyphens
/// and a second column interleaved by Poppler. Ambiguous placements do not bind.
pub fn paragraph_words(words: &[Word], needle: &str) -> Option<(Vec<usize>, [f32; 4])> {
    sequence_words(words, needle, false)
}

pub(super) fn sequence_words(
    words: &[Word],
    needle: &str,
    across_blocks: bool,
) -> Option<(Vec<usize>, [f32; 4])> {
    let mut hit = None;
    for (i, w) in words.iter().enumerate() {
        let mut rest = needle;
        let mut matched = Vec::new();
        let mut hyphen_row = None;
        for (j, next) in words
            .iter()
            .enumerate()
            .skip(i)
            .take_while(|(_, n)| across_blocks || n.block == w.block)
        {
            let printed = printed(&next.text);
            let full = rest.strip_prefix(&printed);
            let suffix = full.or_else(|| {
                rest.strip_prefix(printed.strip_suffix(['-', '‐'])?)
                    .filter(|s| !s.is_empty())
            });
            if let Some(suffix) = suffix
                && hyphen_row != Some(next.row)
            {
                matched.push(j);
                hyphen_row = full.is_none().then_some(next.row);
                rest = suffix;
            } else if j == i {
                break;
            }
            // Poppler sometimes interleaves two columns inside a single block.
            // Skipped words must all lie outside the matched paragraph's rectangle.
            if rest.is_empty() {
                let bounds = matched.iter().map(|&k| words[k].bounds).reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                })?;
                if words[i..=j].iter().enumerate().any(|(offset, word)| {
                    let [l, t, r, b] = word.bounds;
                    matched.binary_search(&(i + offset)).is_err()
                        && (bounds[0]..bounds[2]).contains(&((l + r) * 0.5))
                        && (bounds[1]..bounds[3]).contains(&((t + b) * 0.5))
                }) {
                    break;
                }
                if hit.is_some() {
                    return None;
                }
                hit = Some((matched, bounds));
                break;
            }
        }
    }
    hit
}

// Align a physical source line once per PDF block. A page can contain hundreds of
// words, all sharing the same source scan and printed block during a keystroke.
pub(super) struct SourceLine {
    base: usize,
    title: bool,
    chars: Vec<Character>,
    needle: String,
}
impl SourceLine {
    pub(super) fn new(source: &str, mut range: Range<usize>) -> Option<Self> {
        let title = crate::tex::blocks::title(&source[range.clone()]);
        if let Some(text) = title {
            range.end -= 1;
            range.start = range.end - text.len();
        }
        let chars = visible(&source[range.clone()])?;
        let needle = chars.iter().map(|c| c.value).collect();
        Some(Self {
            base: range.start,
            title: title.is_some(),
            chars,
            needle,
        })
    }

    pub(super) fn visit(&self, words: &[Word], mut visit: impl FnMut(usize, Range<usize>)) {
        let mut text = String::new();
        let mut ends = Vec::with_capacity(words.len());
        let mut count = 0;
        for word in words {
            if word.text.is_ascii() {
                text.push_str(&word.text);
                count += word.text.len();
            } else {
                let normalized = printed(&word.text);
                text.push_str(&normalized);
                count += normalized.chars().count();
            }
            ends.push(count);
        }
        let Some(at) = text.find(&self.needle) else {
            // For a split column or a typeset hyphen, retain the same markup and
            // byte-contiguity checks. A generated hyphen has no writable byte.
            if let Some((indices, _)) = paragraph_words(words, &self.needle) {
                let mut rest = self.needle.as_str();
                let mut first = 0;
                for i in indices {
                    let word = printed(&words[i].text);
                    let full = rest.starts_with(&word);
                    let part = if full {
                        word.as_str()
                    } else {
                        word.strip_suffix(['-', '‐']).unwrap_or(&word)
                    };
                    let Some(next) = rest.strip_prefix(part) else {
                        return;
                    };
                    let end = first + part.chars().count();
                    if !part.is_empty()
                        && let Some(range) = self.source_word(&words[i], first, end)
                        && (full
                            || self.chars.get(end).is_some_and(|next| {
                                next.source.start + self.base == range.end
                                    && next.value.is_alphabetic()
                                    && part.ends_with(char::is_alphabetic)
                            }))
                    {
                        visit(i, range);
                    }
                    rest = next;
                    first = end;
                }
            }
            return;
        };
        // Include overlapping occurrences when checking ambiguity.
        if text[at + self.needle.chars().next().unwrap().len_utf8()..].contains(&self.needle) {
            return;
        }
        let first = text[..at].chars().count();
        let mut start = 0;
        for (i, end) in ends.into_iter().enumerate() {
            let left = start;
            start = end;
            if left < first || left == end || end > first + self.chars.len() {
                continue;
            }
            if let Some(r) = self.source_word(&words[i], left - first, end - first) {
                visit(i, r);
            }
        }
    }

    fn source_word(&self, word: &Word, start: usize, end: usize) -> Option<Range<usize>> {
        if self.title && word.text.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return None;
        }
        let glyphs = self.chars.get(start..end)?;
        let (a, b) = (glyphs.first()?, glyphs.last()?);
        (a.run == b.run
            && !a.source.is_empty()
            && !b.source.is_empty()
            && glyphs
                .windows(2)
                .all(|w| w[0].source.end == w[1].source.start))
        .then_some(self.base + a.source.start..self.base + b.source.end)
    }
}

pub fn locate(source: &str, line: usize, page: &Page, index: usize) -> Option<Range<usize>> {
    let block = page.words.get(index)?.block;
    let lo = page.words.partition_point(|w| w.block < block);
    let hi = page.words.partition_point(|w| w.block <= block);
    locate_in_block(
        source,
        line_range(source, line)?,
        &page.words[lo..hi],
        index - lo,
    )
}

pub(super) fn locate_in_block(
    source: &str,
    span: Range<usize>,
    words: &[Word],
    index: usize,
) -> Option<Range<usize>> {
    let raw = &source[span.clone()];
    let span = if let Some(body) = raw.trim_start().strip_prefix(r"\caption{") {
        let start = span.end - body.len();
        start..start + body.trim_end().strip_suffix('}')?.len()
    } else {
        span
    };
    let mut found = None;
    let mut count = 0;
    let mut check = |line: &SourceLine| {
        line.visit(words, |i, range| {
            if i == index {
                found = Some(range);
                count += 1;
            }
        });
    };
    if let Some(line) = SourceLine::new(source, span.clone()) {
        check(&line);
    } else {
        let parts = prose_parts(source, span)?;
        for part in &parts {
            // A fragment must identify itself on both sides of the mapping.
            if part.needle.chars().filter(|c| c.is_alphabetic()).count() >= 4
                && !parts
                    .iter()
                    .any(|other| other.base != part.base && other.needle.contains(&part.needle))
            {
                check(part);
            }
        }
    }
    (count == 1).then_some(found).flatten()
}

// Inline math and references have no literal PDF-to-source correspondence.
// Align whole pieces of prose on either side, never formulae or label keys.
// Reject unknown commands, incomplete math, and unbalanced groups.
fn prose_parts(source: &str, span: Range<usize>) -> Option<Vec<SourceLine>> {
    let text = &source[span.clone()];
    let mut parts = Vec::new();
    let mut start = 0;
    let mut tokens = crate::tex::tokens(text);
    let mut push = |a: usize, b: usize| -> Option<()> {
        // Poppler can attach punctuation to the preceding math glyph.
        let part = text[a..b].trim_start_matches([',', '.', ':', ';']);
        if !part.trim().is_empty() {
            parts.push(SourceLine::new(
                source,
                span.start + b - part.len()..span.start + b,
            )?);
        }
        Some(())
    };
    while let Some((i, t, _)) = tokens.next() {
        if i < start {
            continue;
        }
        match t {
            "%" => {
                push(start, i)?;
                return Some(parts);
            }
            "$" | r"\(" => {
                let close = if t == "$" { "$" } else { r"\)" };
                push(start, i)?;
                let (end, _, _) = tokens.find(|(_, t, _)| *t == close)?;
                if crate::tex::tokens(&text[i + t.len()..end]).any(|(_, t, _)| t == "%") {
                    return None;
                }
                start = end + close.len();
            }
            "\\" => {
                let rest = &text[i..];
                if let Some(key) = [r"\ref{", r"\eqref{", r"\cite{"]
                    .into_iter()
                    .find_map(|cmd| rest.strip_prefix(cmd))
                {
                    let (id, tail) = key.split_once('}')?;
                    if id.contains(['{', '\\', '%']) {
                        return None;
                    }
                    push(start, i)?;
                    start = text.len() - tail.len();
                }
            }
            _ => {}
        }
    }
    push(start, text.len())?;
    Some(parts)
}

pub fn edited_word(source: &str, edit: Range<usize>, page: &Page) -> Option<(usize, Range<usize>)> {
    let lo = source[..edit.start].rfind('\n').map_or(0, |i| i + 1);
    let hi = edit.start
        + source[edit.start..]
            .find(['\r', '\n'])
            .unwrap_or(source.len() - edit.start);
    if hi < edit.end {
        return None;
    }
    let line = SourceLine::new(source, lo..hi)?;
    let mut result = None;
    let mut count = 0;
    let mut offset = 0;
    for block in page.words.chunk_by(|a, b| a.block == b.block) {
        line.visit(block, |i, r| {
            if r.start <= edit.start && edit.end <= r.end {
                count += 1;
                result = Some((offset + i, r));
            }
        });
        if count > 1 {
            return None;
        }
        offset += block.len();
    }
    result
}

/// Smallest replacement with both ends on UTF-8 boundaries. Shared suffixes may
/// begin in the middle of a code point (even when the two strings are valid).
pub fn changed_bytes(before: &str, after: &str) -> (Range<usize>, Range<usize>) {
    // Compare unchanged stretches in bulk, then locate the individual byte.
    // The suffix can share bytes with the prefix in a repeated word.
    const CHUNK: usize = 1024;
    let (a, b) = (before.as_bytes(), after.as_bytes());
    let common = a
        .as_chunks::<CHUNK>()
        .0
        .iter()
        .zip(b.as_chunks::<CHUNK>().0)
        .take_while(|(a, b)| a == b)
        .count()
        * CHUNK;
    let prefix = common
        + a[common..]
            .iter()
            .zip(&b[common..])
            .take_while(|(a, b)| a == b)
            .count();
    let start = before.floor_char_boundary(prefix);
    let (a, b) = (&a[start..], &b[start..]);
    let common = a
        .rchunks_exact(CHUNK)
        .zip(b.rchunks_exact(CHUNK))
        .take_while(|(a, b)| a == b)
        .count()
        * CHUNK;
    let suffix = common
        + a[..a.len() - common]
            .iter()
            .rev()
            .zip(b[..b.len() - common].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
    (
        start..before.ceil_char_boundary(before.len() - suffix),
        start..after.ceil_char_boundary(after.len() - suffix),
    )
}

pub(super) type Change = (Range<usize>, Range<usize>);

// A draft can still contain an unsaved edit many pages away. Bound the
// diff by unchanged lines outside this page, keeping *all* edits inside.
// Preserve separate byte offsets for the PDF source and the current draft.
pub(super) fn page_edit(
    before: &str,
    after: &str,
    (mut old, mut new): Change,
    page: Range<usize>,
) -> Change {
    let anchor = |line: &str| {
        let unique = |s: &str| {
            let at = s.find(line)?;
            (s.rfind(line) == Some(at)).then_some(at)
        };
        Some((unique(before)?, unique(after)?))
    };
    let body = |s: &&str| !s.trim().is_empty() && !s.trim_start().starts_with('\\');
    if old.start < page.start
        && let Some(line) = before[..page.start].lines().rfind(body)
        && let Some((a, b)) = anchor(line)
        && old.contains(&a)
        && new.contains(&b)
    {
        old.start = a;
        new.start = b;
    }
    if old.end > page.end
        && let Some(line) = before[page.end..].lines().find(body)
        && let Some((a, b)) = anchor(line)
        && old.contains(&a)
        && new.contains(&b)
    {
        old.end = a;
        new.end = b;
    }
    let (a, b) = changed_bytes(&before[old.clone()], &after[new.clone()]);
    (
        old.start + a.start..old.start + a.end,
        new.start + b.start..new.start + b.end,
    )
}

// Match whole, unchanged paragraphs in source order. Blank lines on
// both sides keep a split or join inside one of the edited spans.
pub(super) fn separated(before: &str, after: &str, (old, new): Change) -> Vec<Change> {
    fn middle(s: &str, span: Range<usize>) -> impl Iterator<Item = (usize, &str)> {
        let mut offset = span.start;
        // The common prefix may already include the first blank line.
        let mut start = s[..offset]
            .strip_suffix('\n')
            .filter(|line| line.rsplit('\n').next().unwrap().trim().is_empty())
            .map(|_| offset);
        s[span].split_inclusive('\n').filter_map(move |line| {
            let end = offset;
            offset += line.len();
            if !line.trim().is_empty() {
                return None;
            }
            let at = start.replace(offset)?;
            (at < end).then_some((at, &s[at..end]))
        })
    }
    let mut positions = std::collections::HashMap::new();
    for (i, text) in middle(after, new.clone()) {
        positions
            .entry(text)
            .and_modify(|p| *p = None)
            .or_insert(Some(i));
    }
    let mut spans = Vec::new();
    let (mut a, mut b) = (old.start, new.start);
    let mut flush = |l, r, len| {
        if r < b {
            return;
        }
        let (x, y) = changed_bytes(&before[a..l], &after[b..r]);
        if !x.is_empty() || !y.is_empty() {
            spans.push((a + x.start..a + x.end, b + y.start..b + y.end));
        }
        (a, b) = (l + len, r + len);
    };
    for (i, text) in middle(before, old.clone()) {
        if let Some(&Some(at)) = positions.get(text) {
            flush(i, at, text.len());
        }
    }
    flush(old.end, new.end, 0);
    spans
}

#[test]
fn local_edits_keep_draft_offsets_across_pending_pages() {
    let before = "前文\r\n左界\r\n\r\nFirst word\r\n\r\nLast word\r\n\r\n右界\r\n后文";
    let after =
        "新段\r\n前文\r\n左界\r\n\r\nFirst change\r\n\r\nLast edit\r\n\r\n右界\r\n后文有改动";
    let range = before.find("First").unwrap()..before.find("右界").unwrap();
    let (old, new) = page_edit(before, after, changed_bytes(before, after), range);
    assert_eq!(&before[old], "word\r\n\r\nLast word");
    assert_eq!(&after[new], "change\r\n\r\nLast edit");

    let before = "A\nrepeated\n\nTwo\n\nrepeated\nB";
    let after = "Old\nrepeated\n\nNew\n\nrepeated\nEnd";
    let changes = changed_bytes(before, after);
    let at = before.find("Two").unwrap();
    assert_eq!(
        page_edit(before, after, changes.clone(), at..at + 3),
        changes
    );
}

pub fn escape_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '%' | '$' | '#' | '&' | '_' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

// Poppler can join adjacent Chinese source lines into one "word". Split
// only full-em runs at sentence boundaries. Each fragment still has to
// pass literal source matching and the round trip through SyncTeX.
#[cfg(target_os = "macos")]
fn plain_han(s: &str) -> bool {
    s.contains(|c| matches!(c, '一'..='鿿'))
        && s.chars().all(|c| {
            matches!(
                c,
                '一'..='鿿' | '。' | '！' | '？' | '，' | '、' | '；' | '：'
            )
        })
}

#[cfg(target_os = "macos")]
fn split_sentences(word: &Word, output: &mut Vec<Word>) -> bool {
    let [x, y, r, b] = word.bounds;
    let ends = ['。', '！', '？'];
    if !word.text.trim_end_matches(ends).contains(ends) || !plain_han(&word.text) {
        return false;
    }
    let count = word.text.chars().count();
    let advance = (r - x) / count as f32;
    // Poppler reports the font's vertical extent. This is one em in
    // Fandol Song and about 0.857 em in the system Songti SC.
    if advance <= 0.
        || ![1., 0.857]
            .iter()
            .any(|ratio| ((b - y) / advance - ratio).abs() < 0.02)
    {
        return false;
    }
    let mut left = x;
    for part in word.text.split_inclusive(ends) {
        let right = left + advance * part.chars().count() as f32;
        output.push(Word {
            text: part.into(),
            bounds: [left, y, right, b],
            block: word.block,
            row: word.row,
        });
        left = right;
    }
    true
}

#[cfg(target_os = "macos")]
impl Page {
    pub(crate) fn sentence_tail(&self, index: usize) -> Option<&Word> {
        let first = self.words.get(index)?;
        let next = self.words.get(index + 1)?;
        (first.text.ends_with(['。', '！', '？'])
            && plain_han(&first.text)
            && plain_han(&next.text)
            && (first.block, first.row) == (next.block, next.row)
            && first.bounds[2] == next.bounds[0]
            && first.bounds[1] == next.bounds[1]
            && first.bounds[3] == next.bounds[3])
            .then_some(next)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn joined_sentence(
    text: &str,
    line: usize,
    page: &Page,
    index: usize,
) -> Option<Range<usize>> {
    if line < 2 {
        return None;
    }
    let first = page.words.get(index)?;
    if !plain_han(&first.text) {
        return None;
    }
    // An untitled draft may end directly after its last sentence. In
    // that case LuaTeX-ja attributes the row to the document terminator.
    let line = if text[line_range(text, line)?].trim() == r"\end{document}" {
        let previous = line_range(text, line - 1)?;
        if text[previous.clone()] == first.text && locate(text, line - 1, page, index)? == previous
        {
            return Some(previous);
        }
        line - 1
    } else {
        line
    };
    let next = page.sentence_tail(index)?;
    let before = line_range(text, line - 1)?;
    let after = line_range(text, line)?;
    if text[before.clone()] != first.text
        || text[after.clone()] != next.text
        || locate(text, line, page, index + 1)? != after
        || locate(text, line - 1, page, index)? != before
    {
        return None;
    }
    Some(before)
}
