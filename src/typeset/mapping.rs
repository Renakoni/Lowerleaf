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
    let invalid = |c: char| {
        (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || matches!(c, '\u{fffe}' | '\u{ffff}')
    };
    let clean;
    let xml = if xml.contains(invalid) {
        clean = xml.replace(invalid, "\u{fffd}");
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
                    words.push(Word {
                        text: w.text().unwrap_or_default().into(),
                        block: index,
                        row,
                        bounds: [
                            number(w, "xMin")?,
                            number(w, "yMin")?,
                            number(w, "xMax")?,
                            number(w, "yMax")?,
                        ],
                    });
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
            '{' | '$' | '&' | '#' | '_' | '^' | '~' => return None,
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
    line: usize,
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
            let range = locate(source, line, page, i)?;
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
struct SourceLine {
    base: usize,
    title: bool,
    chars: Vec<Character>,
    needle: String,
}
impl SourceLine {
    fn new(source: &str, mut range: Range<usize>) -> Option<Self> {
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

    fn visit(&self, words: &[Word], mut visit: impl FnMut(usize, Range<usize>)) {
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
                    if full
                        && !word.is_empty()
                        && let Some(range) = self.source_word(&words[i], first, end)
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
    let mut result = None;
    SourceLine::new(source, line_range(source, line)?)?.visit(&page.words[lo..hi], |i, range| {
        if lo + i == index {
            result = Some(range);
        }
    });
    result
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
