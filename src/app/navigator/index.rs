use crate::tex::tex_group;
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

const LEVELS: [&str; 7] = [
    "part",
    "chapter",
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
];

pub(super) struct Heading {
    pub(super) number: Option<String>,
    toc_title: Option<String>,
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

fn typst_outline(
    file: &Path,
    src: &str,
    texts: &BTreeMap<PathBuf, String>,
    active: &Path,
    draft: &str,
    seen: &mut HashSet<PathBuf>,
    out: &mut Structure,
) {
    use typst_syntax::{LinkedNode, SyntaxKind};
    let root = typst_syntax::parse(src);
    for node in LinkedNode::new(&root).children() {
        let raw = &src[node.range()];
        match node.kind() {
            SyntaxKind::Heading => {
                let depth = raw.bytes().take_while(|c| *c == b'=').count();
                let title = raw[depth..].trim();
                if !title.is_empty() {
                    out.headings.push(Heading {
                        number: None,
                        toc_title: None,
                        file: file.into(),
                        level: depth.saturating_sub(1),
                        title: title.into(),
                        at: node.offset() + raw.find(title).unwrap(),
                    });
                }
            }
            SyntaxKind::ModuleInclude => {
                if let Some(path) = raw
                    .strip_prefix("include")
                    .and_then(|s| s.trim().strip_prefix('"'))
                    .and_then(|s| s.strip_suffix('"'))
                {
                    let target = if let Some(p) = path.strip_prefix('/') {
                        PathBuf::from(p)
                    } else {
                        file.parent().unwrap_or(Path::new("")).join(path)
                    };
                    if let Some((p, _)) = texts.get_key_value(&target) {
                        outline(p, texts, active, draft, seen, out)
                    }
                }
            }
            SyntaxKind::Equation => out.equations += 1,
            SyntaxKind::FuncCall if raw.starts_with("figure(") => out.figures += 1,
            SyntaxKind::FuncCall if raw.starts_with("table(") => out.tables += 1,
            _ => {}
        }
    }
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
    if crate::project::is_typst(file) {
        return typst_outline(file, src, texts, active, draft, seen, out);
    }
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
        let args = src[pos..].trim_start();
        let starred = args.starts_with('*');
        let args = args.trim_start_matches('*');
        if name == "verb" {
            if let Some(c) = args.chars().next()
                && let Some(end) = args[c.len_utf8()..].find(c)
            {
                pos = src.len() - args.len() + end + 2 * c.len_utf8();
            }
            continue;
        }
        let short = tex_group(args, true);
        let args = short.map_or(args, |(_, tail)| tail);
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
        if let Some(level) = LEVELS.iter().position(|&s| s == name) {
            out.headings.push(Heading {
                number: None,
                toc_title: (!starred).then(|| {
                    short
                        .map_or(value, |(s, _)| s)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                }),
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

// Never execute auxiliary TeX. Only accept unambiguous, literal TOC numbers.
pub(super) fn number_headings(headings: &mut [Heading], aux: &BTreeMap<PathBuf, Vec<u8>>) {
    let mut numbers = BTreeMap::new();
    for (file, bytes) in aux {
        if !file.extension().is_some_and(|s| s == "aux") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            continue;
        };
        for line in text.lines() {
            let Some(rest) = line.strip_prefix(r"\@writefile{toc}{\contentsline") else {
                continue;
            };
            let Some((kind, rest)) = tex_group(rest, false) else {
                continue;
            };
            let Some(level) = LEVELS.iter().position(|v| *v == kind) else {
                continue;
            };
            let Some((contents, _)) = tex_group(rest, false) else {
                continue;
            };
            let Some((n, title)) = contents
                .trim()
                .strip_prefix(r"\numberline")
                .and_then(|s| tex_group(s, false))
            else {
                continue;
            };
            if n.is_empty() || !n.chars().all(|c| c.is_alphanumeric() || ".-".contains(c)) {
                continue;
            }
            let key = (
                level,
                title.split_whitespace().collect::<Vec<_>>().join(" "),
            );
            numbers
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(n));
        }
    }
    let mut seen = HashSet::new();
    for h in headings.iter() {
        if let Some(t) = &h.toc_title
            && !seen.insert((h.level, t))
        {
            numbers.remove(&(h.level, t.clone()));
        }
    }
    for h in headings {
        if let Some(t) = &h.toc_title
            && let Some(Some(n)) = numbers.get(&(h.level, t.clone()))
        {
            h.number = Some(n.to_string());
        }
    }
}

#[test]
fn typst_outline_tracks_included_headings() {
    let main = Path::new("paper.typ");
    let src = "= Title\n#include \"chapter.typ\"\n// = false\n";
    let texts = BTreeMap::from([
        (main.into(), src.into()),
        ("chapter.typ".into(), "== 子标题".into()),
    ]);
    let mut out = Structure::default();
    outline(main, &texts, main, src, &mut HashSet::new(), &mut out);
    assert_eq!(
        out.headings
            .iter()
            .map(|h| (h.title.as_str(), h.at))
            .collect::<Vec<_>>(),
        [("Title", 2), ("子标题", 3)]
    );
}

#[test]
fn numbers_follow_aux_and_skip_starred_sections() {
    let main = Path::new("main.tex");
    let source = r"\section*{Preface}\section{Introduction}\input{chapter}";
    let texts = BTreeMap::from([
        (main.to_owned(), source.to_owned()),
        (
            "chapter.tex".into(),
            r"\subsection[Short]{Long title}".into(),
        ),
    ]);
    let mut index = Structure::default();
    outline(main, &texts, main, source, &mut HashSet::new(), &mut index);
    let aux = r"\@writefile{toc}{\contentsline {section}{\numberline {1}Introduction}{1}{}}
\@writefile{toc}{\contentsline {subsection}{\numberline {第一卷.第二编.第三篇.第四章.第五节.第六小节}Short}{2}{}}";
    number_headings(
        &mut index.headings,
        &BTreeMap::from([("main.aux".into(), aux.as_bytes().to_vec())]),
    );
    assert_eq!(
        index
            .headings
            .iter()
            .map(|h| h.number.as_deref())
            .collect::<Vec<_>>(),
        [
            None,
            Some("1"),
            Some("第一卷.第二编.第三篇.第四章.第五节.第六小节")
        ]
    );
    assert_eq!(index.headings[2].title, "Long title");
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
