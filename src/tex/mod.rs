pub mod blocks;
mod format;
pub mod lists;

pub use format::Format;
use std::ops::Range;

// Only hide unambiguous, standalone document delimiters. A nonstandard master is
// still editable in full source view and an included chapter can be written as-is.
pub fn body(source: &str, chapter: bool) -> Option<Range<usize>> {
    if chapter {
        return Some(0..source.len());
    }
    let mut offset = 0;
    let mut start = None;
    let mut end = None;
    for line in source.split_inclusive('\n') {
        let code = line.split('%').next()?.trim();
        match code {
            "\\begin{document}" if start.is_none() && end.is_none() => {
                start = Some(offset + line.len())
            }
            "\\end{document}" if start.is_some() && end.is_none() => end = Some(offset),
            "\\begin{document}" | "\\end{document}" => return None,
            _ => {}
        }
        offset += line.len();
    }
    let (start, end) = (start?, end?);
    let content = &source[start..end];
    let content = content
        .strip_suffix("\r\n")
        .or_else(|| content.strip_suffix('\n'))
        .unwrap_or(content);
    Some(start..start + content.len())
}

// Visit TeX control symbols and math delimiters as units, including across an edit.
pub(crate) fn tokens(text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
    let mut at = 0;
    let mut math = false;
    std::iter::from_fn(move || {
        let rest = &text[at..];
        let c = rest.chars().next()?;
        let len = if rest.starts_with("$$") {
            2
        } else if c == '\\' {
            1 + rest[1..]
                .chars()
                .next()
                .filter(|n| !n.is_alphabetic())
                .map_or(0, char::len_utf8)
        } else {
            c.len_utf8()
        };
        let token = &rest[..len];
        let item = (at, token, math);
        match token {
            "$" | "$$" => math = !math,
            "\\(" | "\\[" => math = true,
            "\\)" | "\\]" => math = false,
            _ => {}
        }
        at += len;
        Some(item)
    })
}

// TeX ignores braces in comments. In an optional argument a braced group
// can itself contain a closing square bracket.
pub(crate) fn tex_group(s: &str, optional: bool) -> Option<(&str, &str)> {
    let rest = s
        .trim_start()
        .strip_prefix(if optional { '[' } else { '{' })?;
    let mut depth = 0usize;
    let mut comment = false;
    for (i, token, _) in tokens(rest) {
        if comment {
            comment = token != "\n";
        } else {
            match token {
                "%" => comment = true,
                "}" if depth == 0 && !optional => return Some((&rest[..i], &rest[i + 1..])),
                "]" if depth == 0 && optional => return Some((&rest[..i], &rest[i + 1..])),
                "{" => depth += 1,
                "}" => depth = depth.checked_sub(1)?,
                _ => {}
            }
        }
    }
    None
}

fn punctuation(s: &str) -> bool {
    matches!(s, "%" | "&" | "#" | "_")
}

// Comments, arbitrary macros and structured environments have their own rules for
// punctuation. Show their original source rather than interpreting those rules.
pub(crate) fn raw_markup(text: &str, existing: bool) -> bool {
    tokens(text).any(|(at, t, math)| {
        if math {
            return false;
        }
        if t == "%" {
            return existing;
        }
        if t != "\\" {
            return false;
        }
        let tail = &text[at + 1..];
        let name = &tail[..tail.bytes().take_while(u8::is_ascii_alphabetic).count()];
        !matches!(
            name,
            "" | "section"
                | "subsection"
                | "subsubsection"
                | "emph"
                | "textbf"
                | "textit"
                | "title"
                | "maketitle"
                | "item"
        ) && !(matches!(name, "begin" | "end")
            && ["{abstract}", "{itemize}", "{enumerate}"]
                .iter()
                .any(|env| tail[name.len()..].starts_with(env)))
    })
}

pub(crate) fn prose_projection(raw: &str) -> (String, Vec<usize>) {
    let mut text = String::with_capacity(raw.len());
    let mut offsets = Vec::new();
    for (i, token, math) in tokens(raw) {
        if !math && token.strip_prefix('\\').is_some_and(punctuation) {
            offsets.push(i);
            text.push_str(&token[1..]);
        } else {
            offsets.extend(token.char_indices().map(|(j, _)| i + j));
            text.push_str(token);
        }
    }
    offsets.push(raw.len());
    (text, offsets)
}

// A typed escape can collapse to a single visible character. Keep both ends of
// the selection anchored to the same prose characters when backslashes change.
pub(crate) fn projected_index(before: &str, after: &str, index: usize) -> usize {
    let mut letters = 0;
    let mut slashes = 0;
    for c in before.chars().take(index) {
        if c == '\\' {
            slashes += 1;
        } else {
            letters += 1;
            slashes = 0;
        }
    }
    let mut dest = after.chars();
    let mut at = 0;
    while letters > 0 {
        let Some(c) = dest.next() else {
            return at;
        };
        at += 1;
        letters -= usize::from(c != '\\');
    }
    at + dest.take(slashes).take_while(|c| *c == '\\').count()
}

pub(crate) fn update_prose(raw: &str, old: &str, new: &str, offsets: &[usize]) -> String {
    let head = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let old_end = old.chars().count();
    let new_end = new.chars().count();
    let tail = old
        .chars()
        .rev()
        .zip(new.chars().rev())
        .take((old_end - head).min(new_end - head))
        .take_while(|(a, b)| a == b)
        .count();
    let insert: String = new.chars().skip(head).take(new_end - head - tail).collect();
    let prefix = &raw[..offsets[head]];
    let joined = format!("{prefix}{insert}");
    let literal_input = !raw_markup(&insert, false);
    let mut result = String::with_capacity(joined.len());
    for (at, token, math) in tokens(&joined) {
        if literal_input && at >= prefix.len() && !math && punctuation(token) {
            result.push('\\');
        }
        result.push_str(token);
    }
    result.push_str(&raw[offsets[old_end - tail]..]);
    result
}

pub fn byte_index(text: &str, mut index: usize) -> usize {
    // Each scalar takes at least one byte. Count a guaranteed prefix with
    // the standard library's bulk counter, then advance through the residue.
    let mut at = 0usize;
    while index >= 4 && at < text.len() {
        let end = text.floor_char_boundary(at.saturating_add(index));
        index -= text[at..end].chars().count();
        at = end;
    }
    text[at..]
        .char_indices()
        .nth(index)
        .map_or(text.len(), |(i, _)| at + i)
}

#[test]
fn byte_index_matches_unicode_scalar_offsets() {
    for s in ["", "a\r\n中🙂\u{301}é", &"字✨🚀\\foo{分隔}\n".repeat(300)] {
        for (i, offset) in s
            .char_indices()
            .map(|(n, _)| n)
            .chain([s.len(); 3])
            .enumerate()
        {
            assert_eq!(byte_index(s, i), offset);
        }
        assert_eq!(byte_index(s, usize::MAX), s.len());
    }
}

pub(crate) fn displayed(tex: &str) -> (String, Vec<usize>) {
    if raw_markup(tex, true) {
        (tex.into(), Vec::new())
    } else {
        prose_projection(tex)
    }
}
