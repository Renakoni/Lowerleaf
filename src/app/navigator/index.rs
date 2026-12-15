use crate::tex::tex_group;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

pub(super) struct Heading {
    pub(super) file: PathBuf,
    pub(super) level: usize,
    pub(super) title: String,
    pub(super) at: usize,
}
fn group(s: &str, open: char, close: char) -> Option<(&str, &str)> {
    let s = s.trim_start().strip_prefix(open)?;
    let mut depth = 1;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some((&s[..i], &s[i + c.len_utf8()..]));
            }
        }
    }
    None
}
#[derive(Default)]
pub(super) struct Structure {
    pub headings: Vec<Heading>,
    pub figures: usize,
    pub tables: usize,
    pub equations: usize,
}

pub(super) fn outline(
    file: &Path,
    texts: &BTreeMap<PathBuf, String>,
    active: &Path,
    draft: &str,
    seen: &mut HashSet<PathBuf>,
    out: &mut Structure,
) {
    if !seen.insert(file.into()) {
        return;
    }
    let Some(src) = texts
        .get(file)
        .map(|v| if file == active { draft } else { v.as_str() })
    else {
        return;
    };
    let mut pos = 0;
    let mut display_math = false;
    while let Some(i) = src[pos..].find(['\\', '%', '$']) {
        let at = pos + i;
        let rest = &src[at..];
        if rest.starts_with('%') {
            pos = at + rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with('$') {
            pos = at + 1;
            if rest.starts_with("$$") {
                display_math = !display_math;
                out.equations += usize::from(display_math);
                pos += 1;
            }
            continue;
        }
        let n = rest[1..]
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        if n == 0 {
            out.equations += usize::from(rest.starts_with(r"\["));
            pos = at + 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
            continue;
        }
        let name = &rest[1..1 + n];
        pos = at + 1 + n;
        let args = src[pos..].trim_start().trim_start_matches('*');
        if name == "verb" {
            if let Some(c) = args.chars().next()
                && let Some(end) = args[c.len_utf8()..].find(c)
            {
                pos = src.len() - args.len() + end + 2 * c.len_utf8();
            }
            continue;
        }
        let args = tex_group(args, true).map_or(args, |(_, tail)| tail);
        let Some((value, tail)) = tex_group(args, false) else {
            continue;
        };
        if name == "begin"
            && matches!(
                value,
                "verbatim" | "verbatim*" | "lstlisting" | "minted" | "comment"
            )
        {
            let end = format!("\\end{{{value}}}");
            pos = tail
                .find(&end)
                .map_or(src.len(), |i| src.len() - tail.len() + i + end.len());
            continue;
        }
        if name == "begin" {
            match value.trim_end_matches('*') {
                "figure" | "wrapfigure" => out.figures += 1,
                "table" | "longtable" | "wraptable" => out.tables += 1,
                "equation" | "align" | "alignat" | "gather" | "multline" | "displaymath"
                | "eqnarray" | "flalign" => out.equations += 1,
                _ => {}
            }
        }
        if let Some(level) = [
            "part",
            "chapter",
            "section",
            "subsection",
            "subsubsection",
            "paragraph",
            "subparagraph",
        ]
        .iter()
        .position(|&s| s == name)
        {
            out.headings.push(Heading {
                file: file.into(),
                level,
                title: value.split_whitespace().collect::<Vec<_>>().join(" "),
                at,
            });
            pos = src.len() - tail.len();
        } else if matches!(name, "input" | "include") {
            let path = Path::new(value.trim());
            for base in [Path::new(""), file.parent().unwrap_or(Path::new(""))] {
                let mut path = base.join(path);
                if path.extension().is_none() {
                    path.set_extension("tex");
                }
                if texts.contains_key(&path) {
                    outline(&path, texts, active, draft, seen, out);
                    break;
                }
            }
            pos = src.len() - tail.len();
        }
    }
}

pub(super) struct Reference {
    pub(super) key: String,
    pub(super) title: String,
    pub(super) file: PathBuf,
}
pub(super) fn references(file: &Path, src: &str) -> Vec<Reference> {
    let mut refs = Vec::new();
    let mut at = 0;
    while let Some(i) = src[at..].find('@') {
        at += i + 1;
        let rest = &src[at..];
        let n = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let kind = &rest[..n];
        let arg = rest[n..].trim_start();
        let entry = if arg.starts_with('{') {
            group(arg, '{', '}')
        } else {
            group(arg, '(', ')')
        };
        let Some((body, tail)) = entry else { continue };
        at = src.len() - tail.len();
        if matches!(
            kind.to_ascii_lowercase().as_str(),
            "comment" | "string" | "preamble"
        ) {
            continue;
        }
        let Some((key, fields)) = body.split_once(',') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || key.contains(['{', '}', '\\', '%'])
            || key.chars().any(char::is_whitespace)
        {
            continue;
        }
        let mut fields = fields.trim_start();
        let mut title = String::new();
        while let Some((field, rest)) = fields.split_once('=') {
            let rest = rest.trim_start();
            let (val, tail) = if let Some(v) = group(rest, '{', '}') {
                v
            } else if let Some(s) = rest.strip_prefix('"') {
                let Some(v) = s.split_once('"') else { break };
                v
            } else {
                rest.split_once(',').unwrap_or((rest, ""))
            };
            if field.trim().eq_ignore_ascii_case("title") {
                title = val
                    .replace(['{', '}'], "")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                break;
            }
            fields = tail.trim_start().trim_start_matches(',').trim_start();
        }
        refs.push(Reference {
            key: key.into(),
            title,
            file: file.into(),
        });
    }
    refs
}
