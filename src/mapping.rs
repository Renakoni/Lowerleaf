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
    pub words: Vec<Word>,
}

pub fn pages(xml: &str) -> anyhow::Result<Vec<Page>> {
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
    let mut pages = Vec::new();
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
            size: [number(page, "width")?, number(page, "height")?],
            words,
        });
    }
    anyhow::ensure!(!pages.is_empty(), "PDF 没有页面");
    Ok(pages)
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

/// SyncTeX narrows the hit to a physical source line. Prove which bytes in that line
/// printed the selected word by aligning the entire visible line in its PDF block.
pub fn locate(source: &str, line: usize, page: &Page, index: usize) -> Option<Range<usize>> {
    let word = page.words.get(index)?;
    let mut range = line_range(source, line)?;
    if let Some(title) = crate::blocks::title(&source[range.clone()]) {
        if word.text.chars().all(|c| c.is_ascii_digit() || c == '.') {
            return None;
        }
        range.end -= 1;
        range.start = range.end - title.len();
    }
    let chars = visible(&source[range.clone()])?;
    let needle: String = chars.iter().map(|c| c.value).collect();
    let mut block = String::new();
    let mut hit = 0..0;
    for (i, w) in page
        .words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.block == word.block)
    {
        let start = block.len();
        block.push_str(&printed(&w.text));
        if i == index {
            hit = start..block.len();
        }
    }
    // Consider overlapping occurrences too. A repeated phrase cannot choose its own occurrence.
    let mut matches = block
        .char_indices()
        .map(|(i, _)| i)
        .filter(|&i| block[i..].starts_with(&needle));
    let start = matches.next()?;
    if matches.next().is_some()
        || hit.start < start
        || hit.end > start + needle.len()
        || hit.is_empty()
    {
        return None;
    }
    let left = block[start..hit.start].chars().count();
    let right = left + block[hit].chars().count();
    let slice = chars.get(left..right)?;
    let (first, last) = (slice.first()?, slice.last()?);
    if first.run != last.run
        || slice
            .windows(2)
            .any(|c| c[0].source.end != c[1].source.start)
    {
        return None;
    }
    Some(range.start + first.source.start..range.start + last.source.end)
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
