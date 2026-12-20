//! Stock TeX engines ship plain paragraphs into a private output stream.
//! The first paragraph must reproduce the glyphs already on the page.
pub(super) mod breaks;
mod crop;
mod flow;
pub(super) use flow::Flow;
mod fonts;
pub(super) mod joined;
mod pages;
mod pdf;
mod placement;
mod resume;
mod theorem;
mod xdv;

use super::{
    ColorImage, Edition, Font, Frame, GlyphId, Input, Live, PxScale, Request, Target, Update, egui,
    engine, fs, ink, mpsc, thread,
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shape {
    Paragraph(crate::typeset::edition::LineContext),
    Caption(i32),
    Display(i32, i32),
    Table(i32, Option<i32>),
}

pub(super) struct Proof {
    pub flow: Option<Flow>,
    pub background: Option<Arc<crate::typeset::paint::Paper>>,
    pub wrap: Option<(String, [f32; 3])>,
    pub split: Option<joined::Cut>,
    pub inputs: Arc<crate::project::Inputs>,
    pub offset: usize,
    pub tight_edge: bool,
    pub starts_page: bool,
    pub prior_line: Option<crate::typeset::xdv::Origin>,
    pub column: Option<i64>,
    pub before: String,
    pub after: String,
    pub glyphs: Vec<[f32; 2]>,
    pub rules: Vec<super::Box2>,
    pub shape: Shape,
    pub room: Option<i32>,
    pub size: [f32; 2],
    pub pixels: Arc<ColorImage>,
}

mod syntax;
use placement::Positions;
pub(super) use syntax::Alphabet;

// Only a literal family name reaches fontspec. Options, paths, macros and
// font feature expressions require the document's own context.
fn family<'a>(pre: &'a str, cmd: &str) -> Option<&'a str> {
    let rest = pre.split_once(cmd)?.1.trim_start().strip_prefix('{')?;
    let (name, rest) = rest.split_once('}')?;
    (!name.trim().is_empty()
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-'))
        && !rest.trim_start().starts_with('[')
        && !rest.contains(cmd))
    .then_some(name)
}

// Read only declarations which can be reconstructed from fixed names.
fn package(cmd: &str) -> Option<(&str, &str)> {
    let (options, rest) = cmd.trim_start().split_once('{')?;
    let names = rest.strip_suffix('}')?;
    let opts = if options.is_empty() {
        ""
    } else {
        options.strip_prefix('[')?.strip_suffix(']')?
    };
    Some((opts, names))
}

// A declaration alone does not change a paragraph. Never copy it to
// the private worker. Uses still have to pass the literal input grammar.
fn declaration(cmd: &str) -> bool {
    use crate::tex::tex_group;
    let is_macro = cmd.starts_with(r"\newcommand");
    let Some(rest) = cmd
        .strip_prefix(r"\newcommand")
        .or_else(|| cmd.strip_prefix(r"\DeclareMathOperator"))
    else {
        return false;
    };
    let Some((name, mut body)) = tex_group(rest.strip_prefix('*').unwrap_or(rest), false) else {
        return false;
    };
    if !name
        .strip_prefix('\\')
        .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphabetic()))
    {
        return false;
    }
    if is_macro && let Some((n, tail)) = tex_group(body, true) {
        if !matches!(n.as_bytes(), [b'0'..=b'9']) {
            return false;
        }
        body = tail;
    }
    tex_group(body, false).is_some_and(|(_, tail)| tail.trim().is_empty())
}

pub(super) fn standard(source: &str) -> bool {
    let Some((pre, body)) = source.split_once(r"\begin{document}") else {
        return false;
    };
    !body.contains(r"\twocolumn")
        && Profile::read(source).is_some()
        && pre.lines().all(|line| {
            let cmd = line.split('%').next().unwrap_or_default().trim();
            if let Some((args, names)) = cmd.strip_prefix(r"\usepackage").and_then(package) {
                return names.split(',').all(|name| match name.trim() {
                    "microtype" | "amsthm" | "amsmath" | "amssymb" | "amsfonts" | "graphicx"
                    | "tikz" | "fontspec" | "unicode-math" | "lmodern" | "booktabs" | "cite"
                    | "caption" | "pgfplots" | "circuitikz" | "subcaption" | "multirow"
                    | "natbib" | "wrapfig" | "hyperref" | "bm" | "mathtools" | "enumitem" => {
                        args.is_empty()
                    }
                    "xcolor" => args.is_empty() || args == "table",
                    "fontenc" => args == "T1",
                    "ctex" | "geometry" | "biblatex" => true,
                    _ => false,
                });
            }
            cmd.is_empty()
                || cmd.starts_with(r"\documentclass")
                || [r"\setlength{\textwidth}{", r"\setlength{\textheight}{"]
                    .iter()
                    .any(|p| {
                        cmd.strip_prefix(p)
                            .and_then(|s| s.strip_suffix("pt}"))
                            .is_some_and(|n| n.parse::<u16>().is_ok_and(|x| x > 0 && x < 16384))
                    })
                || cmd.starts_with(r"\newtheorem{")
                || declaration(cmd)
                || matches!(cmd, r"\theoremstyle{plain}" | r"\theoremstyle{definition}")
                || cmd.starts_with(r"\addbibresource{")
                || cmd.starts_with(r"\usetikzlibrary{")
                || cmd.starts_with(r"\pgfplotsset{")
                || matches!(
                    cmd,
                    r"\setmainfont{TeX Gyre Pagella}"
                        | r"\setmainfont{TeX Gyre Termes}"
                        | r"\setmainfont{Times New Roman}"
                        | r"\setmathfont{TeX Gyre Pagella Math}"
                        | r"\pdfvariable suppressoptionalinfo 1023\relax"
                )
        })
}

// Only a final literal paragraph of a simple, single-column article can
// grow without moving other material. Keep custom output routines, lists,
// floats, remaining inputs and macro-defined paragraphs on the full path.
pub(super) fn terminal(source: &str, start: usize, end: usize, updated: &str) -> bool {
    if source[end..].trim() != r"\end{document}" || updated.contains(['\\', '$']) {
        return false;
    }
    !source[start..end].contains(['\\', '$']) && simple_article(&source[..start])
}

fn simple_article(head: &str) -> bool {
    let Some((pre, body)) = head.split_once(r"\begin{document}") else {
        return false;
    };
    let body = body
        .trim_start()
        .strip_prefix(r"\pagestyle{empty}")
        .unwrap_or(body);
    if body.contains(['\\', '$', '{', '}', '%', '^']) {
        return false;
    }
    let blank = crate::project::draft::Template::Blank.source();
    if blank
        .split_once(r"\begin{document}")
        .is_some_and(|(head, _)| pre.lines().eq(head.lines()))
    {
        return true;
    }
    let mut article = false;
    for line in pre.lines() {
        let line = line.split('%').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if let Some((options, "article")) = line.strip_prefix(r"\documentclass").and_then(package) {
            if options.contains("twocolumn") || article {
                return false;
            }
            article = true;
        } else if let Some((args, names)) = line.strip_prefix(r"\usepackage").and_then(package) {
            if !args
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"=., ".contains(&b))
                || !names.split(',').all(|n| {
                    matches!(
                        n.trim(),
                        "geometry"
                            | "amsmath"
                            | "amssymb"
                            | "microtype"
                            | "graphicx"
                            | "ctex"
                            | "fontspec"
                            | "lmodern"
                    )
                })
            {
                return false;
            }
        } else {
            return false;
        }
    }
    article
}

// Blank lines before the edit end the unchanged prefix. Reproduce the
// remaining literal paragraphs together, including their vertical movement.
pub(super) fn tail(before: &str, after: &str, at: usize) -> Option<(usize, usize)> {
    let body = crate::tex::body(before, false)?;
    let mut start = body.start;
    let mut offset = start;
    for line in before.get(start..at)?.split_inclusive('\n') {
        offset += line.len();
        if line.ends_with('\n') && line.trim().is_empty() {
            start = offset;
        }
    }
    let end = body.start + before[body].trim_end().len();
    let old = before.get(start..end)?;
    let new = after
        .strip_prefix(&before[..start])?
        .strip_suffix(&before[end..])?;
    let several = |s: &str| s.lines().any(|l| l.trim().is_empty());
    (!old.is_empty()
        && !new.is_empty()
        && (several(old) || several(new))
        && terminal(before, start, end, new))
    .then_some((start, end))
}

// A literal child can push the calling document's remaining paragraphs down.
// Only join at hard paragraph boundaries. Reuse the single-article checks.
pub(super) struct Continuation<'a> {
    pub parent: &'a Path,
    pub old: String,
    pub new: String,
}

pub(super) fn continuation<'a>(
    inputs: &'a crate::project::Inputs,
    file: &Path,
    before: &str,
    after: &str,
) -> Option<Continuation<'a>> {
    if inputs.texts.len() != 2
        // Plain text cannot reference a picture. Local class, font and
        // package files can still change the page layout.
        || inputs.paths().any(|p| inputs.has_asset(p)
            && !matches!(p.extension().and_then(|s| s.to_str()), Some("png" | "jpg" | "jpeg")))
    {
        return None;
    }
    let (parent, main) = inputs.texts.iter().find(|(p, _)| *p != file)?;
    let (head, call) = main.split_once(r"\input{")?;
    let (name, rest) = call.split_once('}')?;
    let stem = name.strip_suffix(".tex").unwrap_or(name);
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        || file != Path::new(&format!("{stem}.tex"))
        || !head.ends_with('\n')
        || !matches!(
            head.lines().last()?.trim(),
            "" | r"\begin{document}" | r"\pagestyle{empty}"
        )
    {
        return None;
    }
    let suffix = rest.trim_end().strip_suffix(r"\end{document}")?.trim();
    if !simple_article(head)
        || before.trim().is_empty()
        || after.trim().is_empty()
        || !suffix.is_empty() && !rest.lines().take(2).all(|s| s.trim().is_empty())
        || [before, after, suffix]
            .iter()
            .any(|s| s.contains(['\\', '$', '{', '}', '%', '^']))
    {
        return None;
    }
    let [old, new] = [before, after].map(|s| format!("{}\n\n{suffix}", s.trim_end()));
    Some(Continuation { parent, old, new })
}

struct Profile {
    links: bool,
    alphabet: Alphabet,
    exe: &'static str,
    header: String,
    chinese: bool,
    sample: String,
    infer: bool,
}

fn chinese(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c) || "，。；：、！？（）“”‘’《》【】—…".contains(c)
}

impl Proof {
    fn plain_han(&self) -> bool {
        self.before
            .chars()
            .chain(self.after.chars())
            .all(|c| chinese(c) || c.is_whitespace())
    }
}

fn ctex_option(s: &str) -> bool {
    matches!(
        s,
        "UTF8"
            | "fontset=fandol"
            | "fontset=yinshui"
            | "fontset=windows"
            | "scheme=plain"
            | "scheme=chinese"
            | "zihao=-4"
            | "zihao=5"
    )
}

impl Profile {
    // A local class may select a different CJK font set. Only pass the
    // base class and its recognized literal options to the stock worker.
    fn cjk_base(inputs: &crate::project::Inputs, main: &Path, driver: &str) -> Option<Self> {
        fn directive<'a>(text: &'a str, cmd: &str) -> Option<&'a str> {
            text.lines()
                .find_map(|line| line.split('%').next()?.trim().strip_prefix(cmd))
        }
        let (_, name) = package(directive(&inputs.texts[main], r"\documentclass")?)?;
        let file = main.with_file_name(format!("{name}.cls"));
        let base = directive(inputs.texts.get(&file)?, r"\LoadClass")?;
        let (_, class) = package(base)?;
        if !matches!(class, "ctexbook" | "ctexart" | "ctexrep") {
            return None;
        }
        Self::with_driver(
            &format!("\\documentclass{base}\n\\begin{{document}}"),
            driver,
        )
    }
    fn read(source: &str) -> Option<Self> {
        Self::with_driver(source, engine(source))
    }
    fn with_driver(source: &str, driver: &str) -> Option<Self> {
        let exe = match driver {
            "-pdf" => "pdflatex",
            "-xelatex" => "xelatex",
            _ => "lualatex",
        };
        let (pre, body) = source.split_once(r"\begin{document}")?;
        let lines = pre
            .lines()
            .map(|s| s.split('%').next().unwrap_or_default().trim());
        let class = lines
            .clone()
            .find_map(|s| s.strip_prefix(r"\documentclass"))?;
        let (options, class) = class.trim().split_once('{')?;
        let name = class.split_once('}')?.0;
        let ctex = matches!(name, "ctexart" | "ctexbook" | "ctexrep");
        let els = name == "elsarticle";
        let times = els
            && options
                .trim_matches(['[', ']'])
                .split(',')
                .any(|s| s.trim() == "times");
        if !(matches!(name, "article" | "book" | "report" | "IEEEtran") || els || ctex) {
            return None;
        }
        let mut header = String::from(r"\documentclass");
        if !options.is_empty() {
            let opts = options.strip_prefix('[')?.strip_suffix(']')?;
            if !opts.split(',').all(|s| {
                matches!(
                    s.trim(),
                    "10pt"
                        | "11pt"
                        | "12pt"
                        | "twocolumn"
                        | "oneside"
                        | "twoside"
                        | "a4paper"
                        | "letterpaper"
                ) || name == "IEEEtran" && matches!(s.trim(), "journal" | "conference")
                    || els
                        && matches!(
                            s.trim(),
                            "preprint"
                                | "final"
                                | "1p"
                                | "3p"
                                | "5p"
                                | "authoryear"
                                | "number"
                                | "times"
                        )
                    || ctex && ctex_option(s.trim())
            }) {
                return None;
            }
            header.push_str(options);
        }
        header.push_str(&format!("{{{name}}}\n"));
        let pre = lines.collect::<Vec<_>>().join("\n");
        let packages = pre
            .split(r"\usepackage")
            .skip(1)
            .filter_map(|s| package(s.get(..=s.find('}')?)?));
        let options = |name| {
            packages.clone().find_map(|(opts, names)| {
                names.split(',').any(|n| n.trim() == name).then_some(opts)
            })
        };
        let size = match options("caption") {
            Some("font=small") => Some(r"\small"),
            Some("font=footnotesize") => Some(r"\footnotesize"),
            None if els || name == "IEEEtran" => Some(r"\footnotesize"),
            _ => None,
        };
        if let Some(size) = size {
            header.push_str(&format!("\\def\\LLCaptionFont{{{size}}}\n"));
        }
        if times {
            header.push_str("\\def\\LLphysical{rtxptmr}\n");
        } else if name == "IEEEtran" && exe == "pdflatex" {
            header.push_str("\\def\\LLphysical{ptmr8r}\n");
        }
        let mut chinese = ctex;
        if !ctex && let Some(opts) = options("ctex") {
            let args = opts.split(',').map(str::trim).collect::<Vec<_>>();
            if !opts.is_empty() && !args.iter().copied().all(ctex_option) {
                return None;
            }
            header.push_str(&format!("\\usepackage[{}]{{ctex}}\n", args.join(",")));
            chinese = true;
        }
        if chinese && exe == "pdflatex" {
            header.push_str("\\def\\LLsong{}\\let\\LLcjk\\relax\n");
        } else if exe == "pdflatex"
            && options("CJKutf8") == Some("")
            && let Some(env) = ["CJK*", "CJK"]
                .into_iter()
                .find(|env| body.contains(&format!("\\begin{{{env}}}{{UTF8}}{{gbsn}}")))
        {
            header.push_str(&format!(
                "\\usepackage{{CJKutf8}}\n\\def\\LLcjk{{\\begin{{{env}}}{{UTF8}}{{gbsn}}}}\n"
            ));
            chinese = true;
        }
        if options("fontenc") == Some("T1") {
            header.push_str("\\usepackage[T1]{fontenc}\n");
        }
        if options("lmodern").is_some() {
            header.push_str("\\usepackage{lmodern}\n");
        }
        let font = family(&pre, r"\setmainfont").filter(|_| exe != "pdflatex");
        if let Some(font) = font {
            header.push_str(&format!(
                "\\usepackage{{fontspec}}\n\\setmainfont{{{font}}}\n"
            ));
        }
        for name in ["microtype", "amsmath"] {
            if options(name).is_some() {
                header.push_str(&format!("\\usepackage{{{name}}}\n"));
            }
        }
        let unicode_math = exe != "pdflatex" && options("unicode-math").is_some();
        let ams = options("amsfonts").is_some() || options("amssymb").is_some();
        if unicode_math {
            header.push_str("\\usepackage{unicode-math}\n");
            if let Some(math) = family(&pre, r"\setmathfont") {
                header.push_str(&format!("\\setmathfont{{{math}}}\n"));
            }
        } else if ams {
            header.push_str("\\usepackage{amsfonts}\n");
        }
        let alphabet = Alphabet {
            unicode_math,
            caps: font.is_some() && exe == "xelatex",
            blackboard: unicode_math || ams,
        };
        Some(Self {
            exe,
            header,
            links: options("hyperref").is_some(),
            chinese,
            alphabet,
            sample: if chinese && exe != "pdflatex" {
                "测"
            } else {
                "A"
            }
            .into(),
            infer: false,
        })
    }

    fn literal(&self, s: &str, shape: Shape) -> Option<String> {
        let inserted = matches!(shape, Shape::Paragraph(_)) && s.contains(r"\[");
        if !s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                    || " \t\n\r.,;:!?()-+=/\\{}$^_'`~%#&".contains(c)
                    || (inserted || matches!(shape, Shape::Display(..))) && matches!(c, '[' | ']')
                    || self.chinese && chinese(c)
                    // Precomposed Latin letters are single input characters
                    // in both Unicode engines. Missing glyphs are rejected below.
                    || self.exe != "pdflatex"
                        && matches!(c, '\u{00c0}'..='\u{024f}' | '\u{1e00}'..='\u{1eff}')
                        && c.is_alphabetic()
        }) {
            return None;
        }
        match shape {
            Shape::Display(..) => {
                self.alphabet.display_prefix(s)?;
            }
            Shape::Table(..) => {
                self.alphabet.tabular(s)?;
            }
            Shape::Paragraph(_) => {
                self.alphabet.paragraph(s)?;
            }
            _ => {
                self.alphabet.visible(s)?;
            }
        }
        // Only inject a fixed paragraph boundary after validating the literal.
        if matches!(shape, Shape::Paragraph(_)) && s.lines().any(|l| l.trim().is_empty()) {
            let mut text = String::new();
            let mut start = 0;
            let mut next = false;
            for line in s.lines().map(str::trim) {
                if line.is_empty() {
                    next = true;
                    continue;
                }
                if !text.is_empty() {
                    if next {
                        // A blank line cannot split a formula or a macro argument.
                        self.alphabet.visible(&text[start..])?;
                        text.push_str(r"\LLnext ");
                        start = text.len();
                    } else {
                        text.push(' ');
                    }
                }
                text.push_str(line);
                next = false;
            }
            self.alphabet.visible(&text[start..])?;
            return (!text.is_empty()).then_some(text);
        }
        let mut text = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return None;
        }
        if matches!(shape, Shape::Caption(_)) {
            text.insert_str(0, r"\LLCaptionFont ");
        }
        Some(text)
    }
}

pub(super) struct Worker {
    trial: pages::Trial,
    pub(super) warm_body: bool,
    pub(super) latin_modern: bool,
    pub(super) alphabet: Alphabet,
    pub(super) headers: theorem::Headers,
    pub(super) titles: bool,
    cancel: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.thread.take().unwrap().join();
    }
}

// Match one printed line of a standard article. No sectioning command
// or label is evaluated by the private process.
pub(super) fn heading(
    doc: &Edition,
    page: usize,
    area: super::Box2,
    old: &str,
    new: &str,
) -> Option<(String, String)> {
    fn parts(s: &str) -> Option<(&str, &str, Option<&str>)> {
        let (cmd, rest) = s.trim().strip_suffix('}')?.split_once('{')?;
        let (title, key) = match rest.split_once(r"}\label{") {
            Some((title, key)) if !key.is_empty() && !key.contains(['{', '}', '\\']) => {
                (title, Some(key))
            }
            None => (rest, None),
            _ => return None,
        };
        if title.trim().is_empty()
            || !title
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" ,.-:()".contains(&c))
        {
            return None;
        }
        Some((cmd, title, key))
    }
    let (cmd, a, key) = parts(old)?;
    let (next, b, next_key) = parts(new)?;
    if (cmd, key) != (next, next_key) {
        return None;
    }
    // An article can repeat the heading in a running head or contents.
    // Only the edited occurrence will be repainted on the current page.
    let letters = |s: &str| {
        s.bytes()
            .filter(u8::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase() as char)
            .collect::<String>()
    };
    let needle = letters(a);
    let all: String = doc.pages[page]
        .words
        .iter()
        .map(|w| w.text.as_str())
        .collect();
    if needle.is_empty()
        || letters(&crate::typeset::mapping::printed(&all))
            .matches(&needle)
            .count()
            != 1
    {
        return None;
    }
    let style = match cmd.strip_suffix('*').unwrap_or(cmd) {
        r"\section" => "LLSection",
        r"\subsection" => "LLSubsection",
        r"\subsubsection" => "LLMinor",
        _ => return None,
    };
    let number = if cmd.ends_with('*') {
        ""
    } else if let Some(label) = key {
        doc.theorem_number(label)?
    } else {
        let word = doc.pages[page]
            .words
            .iter()
            .filter(|w| {
                let [x, y, r, b] = w.bounds;
                (area[0]..area[2]).contains(&((x + r) * 0.5))
                    && (area[1]..area[3]).contains(&((y + b) * 0.5))
            })
            .min_by(|a, b| a.bounds[0].total_cmp(&b.bounds[0]))?;
        if !word
            .text
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        &word.text
    };
    let prefix = format!(r"\{style}{{{number}}}");
    Some((format!("{prefix}{a}"), format!("{prefix}{b}")))
}

pub(super) fn start(
    inputs: &crate::project::Inputs,
    root: &Path,
    main: &Path,
    ctx: egui::Context,
    doc: Option<&Edition>,
) -> Option<Live> {
    let source = &inputs.texts[main];
    let driver = inputs.driver(main);
    let mut profile = Profile::with_driver(source, driver).or_else(|| {
        // For unknown classes, use the captured Lua font or infer the
        // CJK body size. The old glyphs must still match the proof.
        if !inputs
            .texts
            .iter()
            .any(|(p, s)| crate::project::is_tex(p) && s.chars().any(chinese))
        {
            if driver != "-lualatex" {
                return None;
            }
            return Profile::with_driver("\\documentclass{article}\n\\begin{document}", driver);
        }
        let mut p = Profile::cjk_base(inputs, main, driver).or_else(|| {
            // Unknown classes may use another CJK font set than the installed
            // ctex default. Wait for the recorder before starting this worker.
            #[cfg(target_os = "linux")]
            if driver != "-pdf"
                && let Some(set) = doc?.cjk_fontset
            {
                return Profile::with_driver(
                    &format!("\\documentclass[UTF8,fontset={set}]{{ctexart}}\n\\begin{{document}}"),
                    driver,
                );
            }
            Profile::with_driver("\\documentclass[UTF8]{ctexart}\n\\begin{document}", driver)
        })?;
        p.infer = true;
        p.header.push_str("\\def\\LLinfer{}\n");
        Some(p)
    })?;
    // In pdfTeX the first character in each block of 256 loads a new
    // metric file. Pay that cost once in the worker's initial shipout.
    if profile.chinese && profile.exe == "pdflatex" {
        let mut banks = [false; 256];
        for (path, s) in &inputs.texts {
            if crate::project::is_tex(path) {
                for c in s.chars().filter(|&c| chinese(c)) {
                    let used = &mut banks[c as usize >> 8];
                    if !*used {
                        profile.sample.push(c);
                        *used = true;
                    }
                }
            }
        }
    }
    if doc.is_some_and(|doc| doc.roman_fonts == (true, false)) {
        if profile.exe != "pdflatex" && !profile.header.contains(r"\usepackage[T1]{fontenc}") {
            profile.header.push_str("\\usepackage[T1]{fontenc}\n");
        }
        profile.header.push_str("\\usepackage{lmodern}\n");
    }
    let latin_modern = profile.header.contains(r"\usepackage{lmodern}")
        && (profile.exe == "pdflatex" || profile.header.contains(r"\usepackage[T1]{fontenc}"));
    let main = main.to_owned();
    let alphabet = profile.alphabet;
    let (input, edits) = mpsc::channel();
    let (output, frames) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let (trial, reading) =
        pages::Trial::warm(inputs, root, &main, &ctx, &cancel).unwrap_or_default();
    let sample = resume::Sample::plan(root, &main, source, &profile);
    let warm_body = profile.infer && profile.exe != "pdflatex" && reading.is_none();
    let thread = thread::spawn(move || {
        // Do not start a second idle engine while the article alone
        // can handle the first edit.
        let first = if let Some(reading) = reading {
            let Ok(first @ Input::Edit(_)) = edits.recv() else {
                return;
            };
            reading.store(false, Ordering::Relaxed);
            Some(first)
        } else {
            None
        };
        let result = serve(
            profile,
            &main,
            first,
            edits,
            output,
            ctx,
            stop.clone(),
            sample,
        );
        #[cfg(test)]
        if let Err(e) = &result
            && !stop.load(Ordering::Relaxed)
        {
            eprintln!("resident TeX: {e:#}");
        }
        let _ = result;
    });
    Some(Live {
        input,
        frames,
        waiting: None,
        resident: Worker {
            trial,
            warm_body,
            latin_modern,
            cancel,
            thread: Some(thread),
            headers: theorem::Headers::read(source),
            titles: standard(source)
                && source
                    .split_once(r"\begin{document}")
                    .is_some_and(|(pre, _)| {
                        pre.lines().any(|l| {
                            l.trim().starts_with(r"\documentclass")
                                && l.trim().ends_with("{article}")
                        })
                    }),
            alphabet,
        },
        serial: 0,
        submitted: None,
    })
}

struct Base {
    draft: Option<(String, Layout)>,
    placed: bool,
    split: Option<joined::Cut>,
    witness: joined::Witness,
    positions: Positions,
    text: String,
    page: Arc<ColorImage>,
    origin: [f32; 2],
    shape: Shape,
    layout: Layout,
    old: super::Box2,
    rules: Vec<super::Box2>,
    glyphs: Vec<ink::Placed>,
}

struct Run<'a> {
    target: &'a Target,
    base: &'a Base,
    layout: &'a Layout,
    boxed: bool,
    removing: bool,
    split: bool,
}

impl Base {
    // A changed overflow can hide a new line break in a different paragraph
    // context (e.g. a minipage). Only keep already verified, untouched lines.
    fn unchanged_overflow(&self, layout: &Layout, new: &[ink::Placed], density: f32) -> bool {
        self.layout.overflow == layout.overflow
            && self.layout.overflow.iter().all(|&[_, top, bottom]| {
                let y0 = (self.origin[1] + top) * density;
                let y1 = (self.origin[1] + bottom) * density;
                let on_line = |g: &&ink::Placed| g.bounds[1] < y1 && g.bounds[3] > y0;
                let mut old = self.glyphs.iter().filter(on_line).peekable();
                old.peek().is_some() && old.eq(new.iter().filter(on_line))
            })
    }
}

// In the unmodified article class an overfull line can extend into the
// margin. Only do so when we control the entire remaining flow and still
// validate every pixel boundary and obstacle in crop::changed.
fn plain_tail(proof: &Proof, main: &Path) -> bool {
    proof.room.is_some()
        && proof
            .inputs
            .texts
            .get(main)
            .and_then(|text| text.split_once(r"\begin{document}"))
            .is_some_and(|(pre, _)| {
                pre.lines()
                    .map(|s| s.split('%').next().unwrap_or_default().trim())
                    .filter(|line| !line.is_empty())
                    .eq([r"\documentclass{article}"])
            })
}

// A page can arrive while the worker is handing a draft to TeX. Keep the
// newest source edit together with any pages already loaded for that edit.
fn receive(
    first: Input,
    edits: &mpsc::Receiver<Input>,
    pending: &mut Option<Box<Request>>,
    prime: &mut Option<(i32, i32)>,
) -> bool {
    for input in std::iter::once(first).chain(edits.try_iter()) {
        match input {
            Input::Edit(edit) => *pending = Some(edit),
            Input::Prime(size) => *prime = Some(size),
            Input::Page(id, page, image) => {
                if let Some(edit) = pending.as_mut().filter(|e| e.serial == id) {
                    let t = &mut edit.target;
                    let flow = t.proof.as_mut().unwrap().flow.as_mut().unwrap();
                    flow.next[page - t.page - 1] = Some(image);
                }
            }
            _ => return false,
        }
    }
    true
}

fn serve(
    profile: Profile,
    main: &Path,
    mut waiting: Option<Input>,
    edits: mpsc::Receiver<Input>,
    output: mpsc::Sender<Update>,
    ctx: egui::Context,
    stop: Arc<AtomicBool>,
    sample: Option<resume::Sample>,
) -> Result<()> {
    let restart = || Session::new(&profile, stop.clone(), None).map(|(worker, _)| worker);
    let mut prime = None;
    let mut pending = None;
    // A newly inferred body size can load another set of fonts. Keep the
    // measured boxes available during both startup and this second warm-up.
    let preview_until_ready = |bank: &mut resume::Bank,
                               ready: thread::ScopedJoinHandle<'_, Result<Session>>,
                               mut first: Option<Input>,
                               pending: &mut Option<Box<Request>>,
                               prime: &mut Option<(i32, i32)>| {
        while (first.is_some() || !ready.is_finished()) && !stop.load(Ordering::Relaxed) {
            let edit = if let Some(edit) = first.take() {
                edit
            } else {
                match edits.recv_timeout(Duration::from_millis(8)) {
                    Ok(edit) => edit,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            };
            if !receive(edit, &edits, pending, prime) {
                break;
            }
            let Some(request) = pending.as_ref() else {
                continue;
            };
            let mut need = None;
            if let Some(frames) = bank.preview(request, &profile, &mut need) {
                let _ = output.send(Update::Patch(request.serial, frames));
                ctx.request_repaint();
            }
            if let Some(page) = need {
                let _ = output.send(Update::NeedPage(request.serial, page));
                ctx.request_repaint();
            }
        }
        ready.join().map_err(|_| anyhow::anyhow!("TeX start"))?
    };
    let (mut session, mut bank) = if let Some(sample) = sample {
        if let Some((mut bank, refresh)) = sample.load(&profile) {
            let mut measured = None;
            let worker = thread::scope(|scope| -> Result<Session> {
                let start = || {
                    let (worker, fresh) =
                        Session::new(&profile, stop.clone(), refresh.then_some(sample))?;
                    measured = fresh;
                    Ok(worker)
                };
                let ready = scope.spawn(start);
                preview_until_ready(&mut bank, ready, waiting.take(), &mut pending, &mut prime)
            })?;
            waiting = pending
                .take()
                .map(Input::Edit)
                .or_else(|| prime.take().map(Input::Prime));
            (worker, measured.or_else(|| profile.chinese.then_some(bank)))
        } else {
            Session::new(&profile, stop.clone(), Some(sample))?
        }
    } else {
        (restart()?, None)
    };
    let mut bases: Vec<Option<Base>> = Vec::new();
    let mut settings = breaks::Settings::default();
    let mut cache = flow::Cache::default();
    thread::scope(|scope| {
        let mut next = None;
        'requests: while !stop.load(Ordering::Relaxed) {
            // The private output stream grows on every shipout. Prepare a
            // replacement while serving edits, with a hard cap on overlap.
            if session.count >= 2048 && next.is_none() {
                next = Some(scope.spawn(restart));
            }
            let first = if let Some(edit) = waiting.take() {
                edit
            } else if let Some(worker) = &next {
                if worker.is_finished() || session.count >= 8192 {
                    session = next
                        .take()
                        .unwrap()
                        .join()
                        .map_err(|_| anyhow::anyhow!("TeX restart"))??;
                    #[cfg(test)]
                    eprintln!("Lowerleaf resident handover");
                    cache = flow::Cache::default();
                    bases.clear();
                    continue;
                }
                match edits.recv_timeout(Duration::from_millis(100)) {
                    Ok(edit) => edit,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                }
            } else {
                let Ok(edit) = edits.recv() else { break };
                edit
            };
            if !receive(first, &edits, &mut pending, &mut prime) {
                return Ok(());
            }
            if let Some((em, leading)) = prime.take()
                && (pending.is_none() || bank.is_some())
            {
                let profile = &profile;
                if bank.as_ref().and_then(resume::Bank::body_size) == Some(em) {
                    session.resize = None;
                }
                let warm = move || {
                    let body = session.resize.as_mut().map(|r| r.command(profile));
                    let sample = format!(
                        r"\LLsize{{{em}}}{{{leading}}}{}",
                        body.as_ref().unwrap_or(&profile.sample)
                    );
                    let layout = session.measure(
                        &sample,
                        Shape::Paragraph(Default::default()),
                        false,
                        -1,
                    )?;
                    if let Some(mut record) = session.resize.take() {
                        record.save(session.dir.path(), profile, layout);
                    }
                    Ok(session)
                };
                session = if let Some(bank) = &mut bank {
                    let first = pending.take().map(Input::Edit);
                    thread::scope(|s| {
                        preview_until_ready(bank, s.spawn(warm), first, &mut pending, &mut prime)
                    })?
                } else {
                    warm()?
                };
            }
            let Some(request) = pending.take() else {
                continue;
            };
            let first = &request.target;
            let others = first.others_in_flow();
            let count = 1 + others.len();
            let targets = std::iter::once(first).chain(others);
            // Keep the measured font and break model for literal Han text.
            // Unsupported shapes or mismatched old ink go to the live engine.
            if let Some(bank) = &mut bank
                && targets
                    .clone()
                    .all(|t| t.proof.as_ref().is_some_and(Proof::plain_han))
            {
                let mut need = None;
                if let Some(frames) = bank.preview(&request, &profile, &mut need) {
                    let _ = output.send(Update::Patch(request.serial, frames));
                    if let Some(page) = need {
                        let _ = output.send(Update::NeedPage(request.serial, page));
                        pending = Some(request);
                    }
                    ctx.request_repaint();
                    continue;
                }
            }
            // A new edit above the current paragraph changes its index.
            // Keep its measurement with its original place on the proof.
            if count != bases.len()
                || targets
                    .clone()
                    .zip(&bases)
                    .any(|(t, b)| b.as_ref().is_some_and(|b| b.old != t.old))
            {
                bases = targets
                    .clone()
                    .map(|t| {
                        let at = bases
                            .iter()
                            .position(|b| b.as_ref().is_some_and(|b| b.old == t.old))?;
                        bases.swap_remove(at)
                    })
                    .collect();
            }
            let mut runs = Vec::with_capacity(count);
            for (t, previous) in targets.zip(&mut bases) {
                let Some(proof) = t.proof.as_ref() else {
                    continue 'requests;
                };
                if profile.links && proof.before.contains(r"\LL") {
                    continue 'requests;
                }
                let removing = proof.flow.is_some() && proof.after.trim().is_empty();
                let mut after = if removing {
                    String::new()
                } else if let Some(text) = profile.literal(&proof.after, proof.shape) {
                    text
                } else {
                    continue 'requests;
                };
                let mut before = if t.rows == 0 {
                    String::new()
                } else if let Some(text) = profile.literal(&proof.before, proof.shape) {
                    text
                } else {
                    continue 'requests;
                };
                // SyncTeX records absolute sp on both PDF backends. Starting
                // the first line at the same abscissa preserves Td/Tm rounding.
                let column = if matches!(session.decoder, Decoder::Pdf(_)) {
                    proof
                        .column
                        .filter(|n| (0..100_000_000).contains(n))
                        .unwrap_or(-1)
                } else {
                    -1
                };
                let mut boxed = false;
                if t.rows != 0 && matches!(proof.shape, Shape::Paragraph(_)) {
                    // An unchanged page does not distinguish ordinary text from a minipage.
                    // Validate the literal first, then prepend only a fixed private instruction.
                    let Some(setup) = settings.resolve(proof, main, &request.file) else {
                        continue 'requests;
                    };
                    if [r"\LLSection{", r"\LLSubsection{", r"\LLMinor{"]
                        .iter()
                        .any(|s| before.starts_with(s))
                    {
                        if !setup.is_empty() {
                            continue 'requests;
                        }
                        boxed = true;
                    }
                    if let Some((cmd, _)) = &proof.wrap {
                        if !setup.is_empty() {
                            continue 'requests;
                        }
                        before.insert_str(0, cmd);
                        after.insert_str(0, cmd);
                    }
                    if setup.is_empty() && proof.tight_edge {
                        continue 'requests;
                    }
                    if !setup.is_empty() {
                        // A minipage can end before the next visible line. Preserve
                        // its natural height and depth without outer baseline glue.
                        boxed = true;
                        before.insert_str(0, setup);
                        after.insert_str(0, setup);
                    }
                }
                if proof.split.is_some() && boxed {
                    continue 'requests;
                }
                let combined = !boxed && proof.flow.is_some() && before.contains(r"\LLnext");
                let multiline =
                    !boxed && proof.flow.is_some() && t.rows > 1 && proof.split.is_none();
                if combined || removing || proof.split.is_some() || multiline {
                    before.insert_str(0, r"\LLflow ");
                }
                if !boxed && (proof.flow.is_some() || proof.split.is_some()) {
                    after.insert_str(0, r"\LLflow ");
                }
                if profile.infer {
                    let Some(flow) = &proof.flow else {
                        continue 'requests;
                    };
                    let Some((em, leading)) =
                        flow.doc.cjk_body(t.page, &request.file, flow.lines.end().1)
                    else {
                        continue 'requests;
                    };
                    let setup = format!(r"\LLsize{{{em}}}{{{leading}}}");
                    before.insert_str(0, &setup);
                    after.insert_str(0, &setup);
                } else if !profile.chinese
                    && !boxed
                    && let Some(flow) = &proof.flow
                    && let Some(context) = flow.doc.contexts.get(flow.lines.end())
                    && context.start == flow.lines.start().1
                    && !proof.before.contains(['\\', '$'])
                {
                    before.insert_str(0, &context.setup);
                    after.insert_str(0, &context.setup);
                }
                if !previous.as_ref().is_some_and(|b| {
                    b.text == before
                        && b.split == proof.split
                        && b.old == t.old
                        && b.shape == proof.shape
                        && b.rules == proof.rules
                        && Arc::ptr_eq(&b.page, &proof.pixels)
                }) {
                    let mut positions = Positions::default();
                    let mut placed = combined;
                    let (layout, origin, glyphs, witness) = if t.rows == 0 {
                        // Calibrate the private shipout against the empty line's
                        // baseline and indent. No old glyphs need to be removed.
                        let probe = session.measure("A", proof.shape, false, column)?;
                        let [a] = probe.marks.as_slice() else {
                            continue 'requests;
                        };
                        if probe.rows != 1 || probe.dimensions[1] != 0 {
                            continue 'requests;
                        }
                        let origin = [t.first[0] - a.x, t.first[1] - a.y];
                        (probe, origin, Vec::new(), joined::Witness::default())
                    } else {
                        let mut layout = session.measure(&before, proof.shape, boxed, column)?;
                        if combined
                            && proof
                                .flow
                                .as_ref()
                                .unwrap()
                                .original(t, &mut layout)
                                .is_none()
                        {
                            continue 'requests;
                        }
                        let Some(witness) = layout.visible(proof.split.as_ref()) else {
                            continue 'requests;
                        };
                        let origin = layout.anchor(proof, t, &mut cache.ink).or_else(|| {
                            if !multiline || combined {
                                return None;
                            }
                            proof.flow.as_ref()?.original(t, &mut layout)?;
                            placed = true;
                            layout.anchor(proof, t, &mut cache.ink)
                        });
                        let Some(origin) = origin else {
                            continue 'requests;
                        };
                        if matches!(session.decoder, Decoder::Xdv(_)) {
                            positions = layout.remember(proof, origin[0]);
                        } else {
                            positions = layout.pdf_rows(proof, origin[1]);
                        }
                        layout.adjust(&positions);
                        let Some(glyphs) = layout.outlines(origin, proof.size, &mut cache.ink)
                        else {
                            continue 'requests;
                        };
                        (layout, origin, glyphs, witness)
                    };
                    *previous = Some(Base {
                        draft: None,
                        placed,
                        split: proof.split.clone(),
                        witness,
                        positions,
                        text: before,
                        page: proof.pixels.clone(),
                        origin,
                        shape: proof.shape,
                        layout,
                        old: t.old,
                        rules: proof.rules.clone(),
                        glyphs,
                    });
                }
                let base = previous.as_mut().unwrap();
                let split = after.contains(r"\LLnext");
                if matches!(proof.shape, Shape::Paragraph(_))
                    && after.contains(r"\[")
                    && (boxed || proof.flow.is_none() || proof.split.is_some() || count > 1)
                {
                    continue 'requests;
                }
                let layout = if removing {
                    &base.layout
                } else {
                    // Adjacent drafts usually change just one of the spans.
                    if base.draft.as_ref().is_none_or(|(s, _)| s != &after) {
                        let layout = session.measure(&after, proof.shape, boxed, column)?;
                        base.draft = Some((after, layout));
                    }
                    &base.draft.as_ref().unwrap().1
                };
                runs.push(Run {
                    target: t,
                    base,
                    layout,
                    boxed,
                    removing,
                    split,
                });
            }
            if runs.iter().any(|r| r.layout.rows == 0) || count > 1 && runs.iter().any(|r| r.boxed)
            {
                continue;
            }
            let run = &runs[0];
            let (t, base, layout) = (run.target, run.base, run.layout);
            let proof = t.proof.as_ref().unwrap();
            let total = |[height, depth]: [i32; 2]| i64::from(height) + i64::from(depth);
            let fits = |layout: &Layout| {
                layout.rows == t.rows && base.layout.dimensions == layout.dimensions
                    || proof.room.is_some_and(|room| {
                        total(layout.dimensions) - total(base.layout.dimensions) <= i64::from(room)
                    })
            };
            if !run.boxed
                && let Some(flow) = &proof.flow
                && (count > 1
                    // A continuation can gain descenders without changing
                    // the vbox height. Use its actual line boundaries.
                    || flow.after_display
                    || run.removing
                    || !fits(layout)
                    || proof.split.is_some()
                    || !base.layout.overflow.is_empty()
                    || !layout.overflow.is_empty()
                    || run.split
                    || proof.after.contains(r"\[")
                    || base.placed)
            {
                let mut need = None;
                let frames = flow.reflow(&runs, &mut cache, &mut need);
                if let Some(frames) = frames {
                    if output.send(Update::Patch(request.serial, frames)).is_err() {
                        return Ok(());
                    }
                    ctx.request_repaint();
                    if need.is_none() {
                        continue;
                    }
                }
                if let Some(page) = need {
                    // A page turn or another keystroke invalidates this
                    // continuation. A cache hit only needs placement.
                    if output.send(Update::NeedPage(request.serial, page)).is_err() {
                        return Ok(());
                    }
                    pending = Some(request);
                    ctx.request_repaint();
                    continue;
                }
            }
            if count > 1 || base.placed || run.removing {
                continue;
            }
            let mut layout = layout.clone();
            let Some(witness) = layout.visible(proof.split.as_ref()) else {
                continue;
            };
            if witness != base.witness {
                continue;
            }
            layout.adjust(&base.positions);
            if layout.rows > 0
                && fits(&layout)
                && let Some(glyphs) = layout.outlines(base.origin, proof.size, &mut cache.ink)
                && (base.unchanged_overflow(&layout, &glyphs, t.grid.density)
                    || plain_tail(proof, main))
                && let Some(mut frame) = crop::changed(
                    t,
                    &base.glyphs,
                    glyphs,
                    proof.size,
                    matches!(session.decoder, Decoder::Xdv(_)),
                )
            {
                if let Some((_, band)) = proof.wrap
                    && !frame.avoid(band, t.grid.density)
                {
                    continue;
                }
                frame.verified_rules.clone_from(&proof.rules);
                let frame = t.grid.align(frame);
                if output
                    .send(Update::Patch(request.serial, vec![(t.page, frame)]))
                    .is_err()
                {
                    return Ok(());
                }
                ctx.request_repaint();
            }
        }
        Ok(())
    })
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Session {
    child: ChildGuard,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    lines: mpsc::Receiver<String>,
    bytes: Option<fs::File>,
    dir: tempfile::TempDir,
    stop: Arc<AtomicBool>,
    decoder: Decoder,
    resize: Option<resume::Sample>,
    count: usize,
}

enum Decoder {
    Pdf(pdf::Text),
    Xdv(xdv::Xdv),
}

fn response(rx: &mpsc::Receiver<String>, seconds: u64, stop: &AtomicBool) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    let start = Instant::now();
    loop {
        ensure!(!stop.load(Ordering::Relaxed) && start.elapsed().as_secs() < seconds);
        let line = match rx.recv_timeout(Duration::from_millis(16)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            result => result?,
        };
        if line == "LLREADY" {
            return Ok(lines);
        }
        lines.push(line);
    }
}

impl Session {
    fn new(
        profile: &Profile,
        stop: Arc<AtomicBool>,
        mut record: Option<resume::Sample>,
    ) -> Result<(Self, Option<resume::Bank>)> {
        let dir = tempfile::tempdir()?;
        fs::write(
            dir.path().join("worker.tex"),
            profile.header.clone() + include_str!("paragraph.tex"),
        )?;
        let mut cmd = crate::typeset::preview_command(profile.exe);
        let xe = profile.exe == "xelatex";
        if xe {
            cmd.args(["-no-pdf", "-cnf-line=dvi_buf_size=1024"]);
        } else if profile.exe == "lualatex" {
            cmd.arg("-cnf-line=max_print_line=1024");
        }
        let mut child = ChildGuard(
            cmd.current_dir(dir.path())
                .args([
                    "-halt-on-error",
                    "-interaction=scrollmode",
                    "-no-shell-escape",
                    "worker.tex",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        #[cfg(windows)]
        let job = crate::platform::windows::job(&child.0)?;
        let stdout = child.0.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            let mut hyphens = None;
            for raw in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                if raw.starts_with(b"LLHB") {
                    hyphens = Some(String::from("LLV H "));
                    continue;
                } else if let Some(s) = &mut hyphens {
                    if raw.starts_with(b"LLHE") {
                        let _ = tx.send(hyphens.take().unwrap());
                    } else {
                        s.push_str(String::from_utf8_lossy(&raw).trim_end_matches('\r'));
                    }
                    continue;
                }
                if (raw.starts_with(b"LL")
                    || raw.starts_with(b"Missing character:")
                    || raw.starts_with(br"Overfull \hbox"))
                    && tx
                        .send(String::from_utf8_lossy(&raw).trim_end().to_owned())
                        .is_err()
                {
                    break;
                }
            }
        });
        // Parse TeX Live's file database in parallel with the engine. Send
        // the real font names only after TeX has selected the math families.
        let fonts = thread::scope(|scope| -> Result<fonts::Fonts> {
            let (input, mut names) = std::io::pipe()?;
            #[cfg(windows)]
            let mut lookup = crate::typeset::texlive::lookup();
            #[cfg(not(windows))]
            let mut lookup = crate::platform::command("kpsewhich");
            lookup
                .current_dir(dir.path())
                .args(["-interactive", "cmr10.tfm"]);
            let paths =
                scope.spawn(|| crate::typeset::process::capture(lookup, input.into(), &stop, 75));
            let header = response(&lines, 60, &stop)?;
            fonts::Fonts::read(&header, |files| {
                for file in files {
                    writeln!(names, "{file}").ok()?;
                }
                drop(names);
                let bytes = paths.join().ok()?.ok()?;
                if let Some(r) = &mut record {
                    r.paths.clone_from(&bytes);
                }
                Some(bytes)
            })
            .inspect(|_| {
                if let Some(r) = &mut record {
                    r.header = header;
                }
            })
            .context("font mapping")
        })?;
        let sample = if let Some(r) = &mut record {
            r.command(profile)
        } else if !fonts.gbsn.is_empty() {
            fonts.gbsn.clone()
        } else {
            profile.sample.clone()
        };
        let decoder = if xe {
            Decoder::Xdv(xdv::Xdv::new(fonts))
        } else {
            Decoder::Pdf(pdf::Text(fonts))
        };
        let mut session = Self {
            child,
            lines,
            dir,
            stop,
            bytes: None,
            decoder,
            resize: None,
            count: 0,
            #[cfg(windows)]
            _job: job,
        };
        let measured = session.measure(&sample, Shape::Paragraph(Default::default()), false, -1);
        if measured.is_err() && record.is_some() && !session.stop.load(Ordering::Relaxed) {
            // An unsupported test box must not take the ordinary worker down.
            let stop = session.stop.clone();
            drop(session);
            return Self::new(profile, stop, None);
        }
        let measured = measured?;
        let bank = record
            .as_mut()
            .and_then(|r| r.save(session.dir.path(), profile, measured));
        if profile.infer && bank.is_some() {
            session.resize = record;
        }
        Ok((session, bank))
    }

    fn measure(&mut self, text: &str, shape: Shape, boxed: bool, column: i64) -> Result<Layout> {
        // Only the initial calibration pages may enter the saved sample.
        if self.resize.is_some() && !text.contains(r"\LLsample{") {
            self.resize = None;
        }
        let (style, width, indent, above, below) = match shape {
            Shape::Paragraph(p) if boxed => (4, p.width, p.indent, -1, -1),
            Shape::Paragraph(p) => (
                3,
                p.width,
                p.indent,
                p.previous_depth.unwrap_or(-1),
                p.next_height.unwrap_or(-1),
            ),
            Shape::Table(w, Some(i)) => (0, w, i, -1, -1),
            Shape::Caption(w) | Shape::Table(w, None) => (1, w, 0, -1, -1),
            Shape::Display(w, i) => (2, w, i, -1, -1),
        };
        if let Decoder::Pdf(pdf) = &self.decoder
            && !pdf.0.gbsn.is_empty()
            && text.chars().filter(|&c| chinese(c)).any(|c| {
                !pdf.0
                    .faces
                    .contains_key(&format!("gbsnu{:02x}", c as u32 >> 8))
            })
        {
            // Missing subfonts may prompt TeX to generate a metric file. Avoid
            // starting that work or losing the current interactive session.
            return Ok(Layout {
                xdv: false,
                display: None,
                vertical: Vec::new(),
                marks: Vec::new(),
                rules: Vec::new(),
                dimensions: [0; 2],
                rows: 0,
                overflow: Vec::new(),
            });
        }
        let stdin = self.child.0.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            "{style} {width} {indent} {above} {below} {column} {text}"
        )?;
        stdin.flush()?;
        self.count += 1;
        let lines = response(&self.lines, 5, &self.stop)?;
        if let Some(record) = &mut self.resize {
            record.header.extend(
                lines
                    .iter()
                    .filter(|line| {
                        line.starts_with("LLTFM ")
                            || line.starts_with("LLW ")
                            || line.starts_with("LLFONT ")
                    })
                    .cloned(),
            );
        }
        if lines.iter().any(|s| s.starts_with("LLTFM ")) {
            let fonts = match &mut self.decoder {
                Decoder::Pdf(pdf) => &mut pdf.0,
                Decoder::Xdv(xdv) => &mut xdv.fonts,
            };
            // Only the first use of a new design size needs a file lookup.
            fonts.extend(&lines, |files| {
                #[cfg(windows)]
                let mut lookup = crate::typeset::texlive::lookup();
                #[cfg(not(windows))]
                let mut lookup = crate::platform::command("kpsewhich");
                lookup.current_dir(self.dir.path()).args(files);
                let bytes =
                    crate::typeset::process::capture(lookup, Stdio::null(), &self.stop, 15).ok()?;
                if let Some(record) = &mut self.resize {
                    record.paths.extend_from_slice(&bytes);
                }
                Some(bytes)
            });
        }
        let info = lines
            .iter()
            .find_map(|line| line.strip_prefix("LLBOX "))
            .context("box")?;
        let mut values = info.split(',');
        ensure!(values.next() == Some(self.count.to_string().as_str()));
        let rows = values.next().context("line count")?.parse()?;
        let dimensions = [
            values.next().context("height")?.parse()?,
            values.next().context("depth")?.parse()?,
        ];
        if self.bytes.is_none() {
            let name = match self.decoder {
                Decoder::Pdf(_) => "worker.pdf",
                Decoder::Xdv(_) => "worker.xdv",
            };
            self.bytes = Some(fs::File::open(self.dir.path().join(name))?);
        }
        let mut data = Vec::new();
        self.bytes.as_mut().unwrap().read_to_end(&mut data)?;
        let mut rules = Vec::new();
        let mut overflow = Vec::new();
        let marks = match &mut self.decoder {
            Decoder::Pdf(pdf) => {
                // A complete but unsupported page must not poison later edits.
                let end = format!("\n%LLEND{}\n", self.count);
                ensure!(data.windows(end.len()).any(|s| s == end.as_bytes()));
                for info in lines.iter().filter_map(|l| l.strip_prefix("LLCJK ")) {
                    pdf.0.cjk(info);
                }
                for info in lines.iter().filter_map(|l| l.strip_prefix("LLFONT ")) {
                    pdf.0.lua(info);
                }
                Some(
                    pdf.decode(&data, self.count, &mut rules, &mut overflow)
                        .unwrap_or_default(),
                )
            }
            Decoder::Xdv(xdv) => xdv.decode(&data, self.count, &mut rules, &mut overflow),
        }
        .context("glyph stream")?;
        // Consume the shipout even when it cannot be displayed. The next request
        // must start at the correct stream offset (including XDV font definitions).
        let warnings = lines
            .iter()
            .filter(|l| l.starts_with(r"Overfull \hbox"))
            .count();
        let valid = !marks.is_empty()
            && !lines.iter().any(|l| l.starts_with("Missing character:"))
            && warnings == overflow.len()
            && (warnings == 0 || matches!(shape, Shape::Paragraph(_)));
        let vertical: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                if self.count == 1 && (l.starts_with("LLCJK ") || l.starts_with("LLFONT ")) {
                    Some(l.clone())
                } else {
                    l.strip_prefix("LLV ").map(str::to_owned)
                }
            })
            .collect();
        Ok(Layout {
            xdv: matches!(self.decoder, Decoder::Xdv(_)),
            display: text
                .contains(r"\[")
                .then(|| flow::Display::read(&vertical, rows))
                .flatten(),
            vertical,
            marks,
            rules,
            dimensions,
            overflow,
            rows: if valid { rows } else { 0 },
        })
    }
}

#[derive(Clone, PartialEq)]
struct Mark {
    device: Option<placement::Glyph>,
    font: ink::Face,
    id: GlyphId,
    x: f32,
    y: f32,
    em: [f32; 2],
}

impl Mark {
    fn new(font: &ink::Face, id: GlyphId, x: f32, y: f32, em: [f32; 2]) -> Option<Self> {
        (font.has(id)
            && em.iter().all(|n| (1.0..=30.).contains(n))
            && x.is_finite()
            && y.is_finite())
        .then(|| Self {
            device: None,
            font: font.clone(),
            id,
            x,
            y,
            em,
        })
    }
}

#[derive(Clone)]
struct Layout {
    xdv: bool,
    display: Option<flow::Display>,
    vertical: Vec<String>,
    marks: Vec<Mark>,
    overflow: Vec<[f32; 3]>,
    rules: Vec<super::Box2>,
    dimensions: [i32; 2],
    rows: usize,
}

impl Layout {
    fn outlines(
        &self,
        origin: [f32; 2],
        size: [f32; 2],
        cache: &mut ink::Cache,
    ) -> Option<Vec<ink::Placed>> {
        let pixels = Edition::RASTER_EDGE as f64 / f64::from(size[0].max(size[1]));
        let density = pixels as f32;
        let mut outlines = Vec::with_capacity(self.marks.len());
        for g in &self.marks {
            let font = &g.font;
            let scale = PxScale {
                x: density * g.em[0],
                y: density * g.em[1],
            };
            // Match Splash's phase before converting to single precision.
            let x = ((f64::from(g.x) + f64::from(origin[0])) * pixels * 4.).floor();
            outlines.push(cache.place(
                font,
                g.id,
                scale,
                x as f32 / 4.,
                (g.y + origin[1]) * density,
            )?);
        }
        for &r in &self.rules {
            outlines.push(ink::rule(r, origin, density, self.xdv)?);
        }
        Some(outlines)
    }

    // Match every glyph on the real page before trusting a synthetic paragraph.
    fn anchor(&self, p: &Proof, t: &Target, cache: &mut ink::Cache) -> Option<[f32; 2]> {
        if self.rows != t.rows || self.marks.len() != p.glyphs.len() {
            return None;
        }
        let first = self.marks.first()?;
        let x = p.glyphs[0][0] - first.x;
        let y = p.glyphs[0][1] - first.y;
        if self
            .marks
            .iter()
            .zip(&p.glyphs)
            .any(|(g, a)| (g.x + x - a[0]).abs() > 0.15 || (g.y + y - a[1]).abs() > 0.15)
        {
            return None;
        }
        if let Shape::Paragraph(line) = p.shape
            && let Some(edge) = line.overflow_edge
            && p.glyphs.iter().any(|&[gx, gy]| {
                gx > edge
                    && !self.overflow.iter().any(|&[end, top, bottom]| {
                        gx <= end + x + 0.15 && (top + y - 0.15..=bottom + y + 0.15).contains(&gy)
                    })
            })
        {
            return None;
        }
        if self.rules.len() != p.rules.len()
            || self
                .rules
                .iter()
                .zip(&p.rules)
                .any(|(&[l, t, r, b], actual)| {
                    [l + x, t + y, r + x, b + y]
                        .iter()
                        .zip(actual)
                        .any(|(a, b)| (a - b).abs() > 0.15)
                })
        {
            return None;
        }
        if p.background.is_some() {
            return Some([x, y]);
        }
        let density = Edition::RASTER_EDGE as f32 / p.size[0].max(p.size[1]);
        let expected = ink::compose(t, self.outlines([x, y], p.size, cache)?, density)?;
        let [left, top, _, _] = expected.new.map(|v| (v * density).round() as usize);
        let mut both = 0;
        let mut either = 0;
        for j in 0..expected.image.height() {
            for i in 0..expected.image.width() {
                if left + i >= p.pixels.width() || top + j >= p.pixels.height() {
                    return None;
                }
                if let Some((_, [a, b, cut])) = p.wrap {
                    let gx = (left + i) as f32 / density;
                    let gy = (top + j) as f32 / density;
                    if gy < cut && (gx < a - 1. || gx > b + 1.) {
                        if expected.image[(i, j)].a() > 0 {
                            return None;
                        }
                        continue;
                    }
                }
                let a = expected.image[(i, j)].a() >= 128;
                let b = p.pixels[(left + i, top + j)].r() < 128;
                both += usize::from(a && b);
                either += usize::from(a || b);
            }
        }
        (either > 0 && both * 100 >= either * 65).then_some([x, y])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reflow_requires_an_isolated_final_paragraph() {
        let allowed = |preamble: &str, body: &str, last: &str, new: &str| {
            let src = format!(
                "{preamble}\n\\begin{{document}}\n{body}\n\nSample.\n\n{last}\\end{{document}}"
            );
            let at = src.find("Sample.").unwrap();
            terminal(&src, at, at + "Sample.".len(), new)
        };
        let simple = r"\documentclass[11pt]{article}";
        assert!(allowed(
            simple,
            "The first paragraph.",
            "",
            "A longer version."
        ));
        assert!(!allowed(simple, "", "Next paragraph.", "A replacement."));
        assert!(!allowed(simple, r"\raggedright", "", "Longer."));
        assert!(!allowed(simple, r"\input{part}", "", "Shorter."));
        assert!(!allowed(simple, "", "", r"Now \footnote{more}."));
        for head in [
            r"\documentclass{book}",
            r"\documentclass[twocolumn]{article}",
            r"\documentclass{article}\AtEndDocument{Last.}",
            r"\documentclass{article}\foo{article}",
        ] {
            assert!(!allowed(head, "", "", "Next."), "{head}");
        }
    }

    #[test]
    fn only_literal_font_families_enter_the_paragraph_worker() {
        let main = |text| family(text, r"\setmainfont");
        assert_eq!(
            main(r"\setmainfont {TeX Gyre Schola}"),
            Some("TeX Gyre Schola")
        );
        for input in [
            r"\setmainfont{\family}",
            r"\setmainfont{../custom.otf}",
            r"\setmainfont[Scale=1.1]{Example}",
            r"\setmainfont{Example}[Color=blue]",
            r"\setmainfont{First}\setmainfont{Second}",
        ] {
            assert!(main(input).is_none());
        }
    }

    #[test]
    fn a_local_class_can_select_its_ctex_font_set() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let main = Path::new("main.tex");
        fs::write(dir.path().join(main), r"\documentclass{paper}")?;
        let class = dir.path().join("paper.cls");
        fs::write(
            &class,
            "\\LoadClass[zihao=-4,fontset=fandol]{ctexbook}\n\\input{extra}",
        )?;
        let mut inputs = crate::project::Inputs::read(dir.path(), main)?;
        let p = Profile::cjk_base(&inputs, main, "-lualatex").unwrap();
        assert!(p.header.contains("fontset=fandol") && !p.header.contains("input"));
        inputs.texts.insert(
            "paper.cls".into(),
            r"\LoadClass[fontset=\variable]{ctexbook}".into(),
        );
        assert!(Profile::cjk_base(&inputs, main, "-xelatex").is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires TeX Live and the bundled engines"]
    fn math_follows_the_inferred_body_size() -> Result<()> {
        for driver in ["-lualatex", "-xelatex"] {
            let mut p = Profile::with_driver(
                r"\documentclass[UTF8,fontset=fandol]{ctexart}\begin{document}",
                driver,
            )
            .unwrap();
            p.infer = true;
            p.header.push_str("\\def\\LLinfer{}\n");
            let (mut session, _) = Session::new(&p, Arc::new(AtomicBool::new(false)), None)?;
            let shape = Shape::Paragraph(Default::default());
            for size in [12, 10, 12] {
                let setup = format!(r"\LLsize{{{}}}{{{}}}", size * 65536, 18 * 65536);
                session.measure(&format!("{setup}测"), shape, false, -1)?;
                let text = format!(r"{setup}公式 $a_i^2+\frac{{b}}{{c}}$。");
                let layout = session.measure(&text, shape, false, -1)?;
                assert!(layout.rows > 0, "{driver} {size}");
                assert_eq!(layout.rules.len(), 1, "{driver} {size}");
                assert_eq!(layout.marks.len(), 9, "{driver} {size}");
                assert!(layout.marks.iter().any(|m| m.em[1] < size as f32 * 0.9));
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires TeX Live and the bundled engines"]
    fn display_lines_and_penalties_survive_amsmath() -> Result<()> {
        for driver in ["-pdf", "-xelatex", "-lualatex"] {
            let p = Profile::with_driver(
                "\\documentclass{article}\n\\usepackage{amsmath}\n\\begin{document}",
                driver,
            )
            .unwrap();
            let (mut session, _) = Session::new(&p, Arc::new(AtomicBool::new(false)), None)?;
            let shape = Shape::Paragraph(Default::default());
            for (text, count) in [
                (r"Text \[x_i^2+\frac{a}{b}\] next.", 3),
                (r"Text \[x\]", 2),
                (r"\[x\] next.", 3),
            ] {
                let layout = session.measure(&format!(r"\LLflow {text}"), shape, false, -1)?;
                assert_eq!(layout.rows, count, "{driver} {text}");
                let display = layout.display.unwrap();
                assert_eq!(display.row, 1);
                assert_eq!(display.skips[0].cost, 10000);
                assert!(display.skips[1].space > 0);
            }
            let plain = session.measure(r"\LLflow Text.", shape, false, -1)?;
            assert_eq!(plain.rows, 1);
            assert!(plain.display.is_none());
        }
        Ok(())
    }

    #[test]
    fn worker_reconstructs_only_supported_declarations() {
        let profile = Profile::read(
            r"% !TeX program = pdflatex
\documentclass[11pt]{article}
\usepackage{amsmath,amssymb}
\usepackage{CJKutf8}
\usepackage{unknown}
\newcommand{\demo}{\input{foo}}
\begin{document}
\begin{CJK*}{UTF8}{gbsn}",
        )
        .unwrap();
        assert_eq!(profile.exe, "pdflatex");
        assert!(profile.header.contains(r"\usepackage{amsmath}"));
        assert!(!profile.header.contains("unknown") && !profile.header.contains("input"));
        assert!(Profile::read(r"\documentclass[10pt,\relax]{article}\begin{document}").is_none());
        let plain = Shape::Paragraph(Default::default());
        let inserted = r"First \[x_i+\frac{a}{b}\] last.";
        assert!(profile.literal(inserted, plain).is_some());
        assert!(profile.literal(inserted, Shape::Caption(0)).is_none());
        assert!(profile.literal(inserted, Shape::Display(0, 0)).is_none());
        assert!(
            profile
                .literal("First \\[x\n\n+y\\] last.", plain)
                .is_none()
        );
        for valid in [
            r"Measured $\alpha_i + \beta = 2$.",
            "中文标点，。",
            r"Check \emph{this}",
        ] {
            assert!(profile.literal(valid, plain).is_some(), "{valid}");
        }
        let escaped = r"Team's ``test''---A~\&~B, \#1, 75\%, file\_1, \$3";
        assert_eq!(
            profile.alphabet.visible(escaped).unwrap(),
            "Team’s “test”—A & B, #1, 75%, file_1, $3"
        );
        assert!(profile.literal(escaped, plain).is_some());
        assert_eq!(
            profile
                .literal("First $x$.\r\n\r\nSecond.", plain)
                .as_deref(),
            Some(r"First $x$.\LLnext Second.")
        );
        assert!(profile.literal("Before $x\n\n+y$.", plain).is_none());
        assert!(profile.literal("\\emph{One\n\nTwo}", plain).is_none());
        let display = Shape::Display(0, 0);
        let table = Shape::Table(0, None);
        assert!(
            profile
                .literal(r"Estimate \[ \sum_{i=1}^{12} i^2 \]", display)
                .is_some()
        );
        for valid in [
            r"$\sqrt{a_1+b^{2}}$",
            r"$\frac{a_{k+1}}{\beta^2}$",
            r"中文 $\int_0^1\,x$",
        ] {
            assert!(profile.literal(valid, plain).is_some(), "{valid}");
        }
        let unicode = Alphabet {
            unicode_math: true,
            blackboard: true,
            ..Default::default()
        };
        assert_eq!(unicode.visible(r"$\mathbb{R}+\alpha-h$").unwrap(), "ℝ+𝛼−ℎ");
        assert!(unicode.visible(r"$\mathbb{x}$").is_none());
        let long = "研究 Test ".repeat(1500);
        assert_eq!(profile.literal(&long, plain).unwrap(), long.trim_end());
        assert!(
            profile
                .literal(&format!(r"{long}\input{{x}}"), plain)
                .is_none()
        );
        assert!(
            profile
                .literal(r"\begin{tabular}{lr}A & 5 \\ B & $x_1$\end{tabular}", table)
                .is_some()
        );
        for bad in [
            r"\input{foo}",
            r"\csname x\endcsname",
            r"\textbf{\x}",
            r"\emph{",
            r"\unknown{}",
            "30%",
            "a & b",
            "x#1",
            "u_2",
            r"2\% \input{file}",
            r"\\%",
            r"$1~2$",
            "$a^^41$",
            "$a^2^3$",
            "$a^2_1^3$",
            "$a^{}$",
            "$a^{x^2}$",
            "$$",
            "A\n\\end{document}",
            "x\0",
            r"$\frac{x}{}$",
            r"$\frac{x} { }$",
            r"$\frac{}{y}$",
            r"$\frac{x}$",
            r"$\sqrt{}$",
            r"$\sqrt{x^}$",
            r"$\sqrt{\frac{x}{y}}$",
            r"$\frac{a}{\sqrt{b}}$",
            r"$\sqrt{\input{f}}$",
            r"$\frac{a}{^^5c}$",
            r"$\frac{a}{b}^c^d$",
            r"$x_{\unknown}$",
            r"$\sqrt{a}\over b$",
            r"$\sqrt{\mathbf{x^2}}$",
            r"$\lim_{a}\relax$",
            r"$\frac{x}{y}\end{document}$",
            r"\[ \foo \]",
            r"\[ \sum_{i=1}^{12} \] \input{a}",
            r"\[ ^^5c \]",
            r"\[ x \] \[ y \]",
            r"\begin{tabular}{l@{x}r}a & b\end{tabular}",
            r"\begin{tabular}{ll}a\end{tabular}",
            r"\begin{tabular}{ll}a & b\\ \hline \end{tabular}",
            r"\begin{tabular}{ll}\foo & b\end{tabular}",
        ] {
            for shape in [plain, display, table] {
                assert!(profile.literal(bad, shape).is_none(), "{bad}");
            }
        }
    }
}
