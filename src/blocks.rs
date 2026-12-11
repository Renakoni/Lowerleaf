use std::ops::Range;

// The thin space belongs to the displayed heading prefix. An ordinary space in
// existing prose is never interpreted as markup merely by opening the file.
const LABEL: char = '\u{2002}';
const BREAK: char = '↵';
const SPACE: &str = "\u{200b}";
const GAP: &str = r"\vspace{\baselineskip}";
const NAMES: [&str; 5] = [
    "section",
    "subsection",
    "subsubsection",
    "paragraph",
    "subparagraph",
];
// Invisible edit markers distinguish the two run-in styles without inventing a number.
const RUN_IN: [char; 2] = ['\u{2063}', '\u{2064}'];

fn run_in(line: &str) -> Option<(usize, &str)> {
    RUN_IN
        .iter()
        .enumerate()
        .find_map(|(i, marker)| line.strip_prefix(*marker).map(|s| (3 + i, s)))
}

#[derive(Clone, Copy)]
pub enum Action {
    Body,
    Enter,
    Paragraph,
    LineBreak,
    Space,
}

#[derive(Clone, Copy, Default)]
pub struct Context {
    numbers: [u32; 3],
    numbered: bool,
    env: usize,
    braces: usize,
    math: bool,
}

fn heading(line: &str) -> Option<(usize, &str)> {
    NAMES.iter().enumerate().find_map(|(i, name)| {
        let title = line
            .strip_prefix('\\')?
            .strip_prefix(name)?
            .strip_prefix('{')?
            .strip_suffix('}')?;
        // Only project a single argument. Preserve labels, comments and custom markup.
        let mut depth = 0usize;
        for (_, t, _) in super::writing::tokens(title) {
            match t {
                "{" => depth += 1,
                "}" => depth = depth.checked_sub(1)?,
                "%" => return None,
                _ => {}
            }
        }
        (depth == 0).then_some((i, title))
    })
}

fn source_heading(line: &str) -> Option<(usize, &str)> {
    let rest = line
        .strip_prefix(r"\setcounter{section}{1}")
        .unwrap_or(line);
    let rest = rest
        .strip_prefix(r"\setcounter{subsection}{1}")
        .unwrap_or(rest);
    heading(rest)
}
pub fn title(line: &str) -> Option<&str> {
    source_heading(line).map(|(_, s)| s)
}
pub fn source_scale(line: &str) -> f32 {
    source_heading(line)
        .and_then(|(level, _)| SCALES.get(level).copied())
        .unwrap_or(1.)
}

pub fn paper_text(source: &str, line: Range<usize>, chapter: bool, byte: usize) -> Option<usize> {
    let body = super::writing::body(source, chapter)?;
    if line.start < body.start || line.end > body.end {
        return None;
    }
    let ctx = Context::at(source, line.start, body, chapter);
    let raw = &source[line.clone()];
    let title = ctx.read_heading(raw).map(|(_, t)| t);
    let content = title.unwrap_or(raw);
    if !ctx.plain()
        || super::writing::tokens(content).any(|(_, t, m)| {
            m || (t.starts_with('\\') && !matches!(t, r"\%" | r"\&" | r"\_" | r"\#"))
                || t.starts_with('$')
                || matches!(t, "{" | "}" | "%")
        })
    {
        return None;
    }
    let from = title.map_or(0, |t| raw.len() - t.len() - 1);
    let to = byte.checked_sub(line.start + from)?.min(content.len());
    let prefix = ctx.show(raw).len() - content.len();
    Some(
        ctx.show(raw)[..prefix].chars().count()
            + super::writing::prose_projection(content.get(..to)?)
                .0
                .chars()
                .count(),
    )
}

fn label(line: &str) -> Option<(usize, &str)> {
    let (prefix, title) = line.split_once(LABEL)?;
    let depth = prefix.split('.').count();
    (depth <= 3
        && prefix
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
    .then_some((depth - 1, title))
}
const SCALES: [f32; 3] = [1.32, 1.17, 1.07];
pub fn heading_scale(line: &str) -> f32 {
    label(line).map_or(1., |(level, _)| SCALES[level])
}

pub fn at_label_edge(text: &str, at: usize) -> bool {
    let line = text[..at].rsplit('\n').next().unwrap_or("");
    label(line)
        .or_else(|| run_in(line))
        .is_some_and(|(_, title)| title.is_empty())
}
pub fn typeset_line(line: &str) -> std::borrow::Cow<'_, str> {
    if label(line).is_some() {
        line.replacen(LABEL, " ", 1).into()
    } else if let Some((level, title)) = run_in(line) {
        format!("{}{title}", if level == 3 { '\u{200a}' } else { LABEL }).into()
    } else if line.trim_end_matches('\n') == SPACE || line.trim_end_matches('\n').ends_with(BREAK) {
        line.replace([BREAK, '\u{200b}'], " ").into()
    } else {
        line.into()
    }
}

impl Context {
    pub fn at(source: &str, start: usize, body: Range<usize>, chapter: bool) -> Self {
        let pre = &source[..body.start];
        let article = pre.lines().any(|l| {
            l.trim_start().starts_with(r"\documentclass")
                && ["{article}", "{ctexart}"]
                    .iter()
                    .any(|c| l.split('%').next().unwrap_or("").trim_end().ends_with(c))
        });
        let mut ctx = Self {
            numbered: !chapter
                && article
                && ![
                    "secnumdepth",
                    r"\thesection",
                    r"\thesubsection",
                    r"\thesubsubsection",
                    r"\setcounter{section}",
                    r"\setcounter{subsection}",
                    r"\setcounter{subsubsection}",
                ]
                .iter()
                .any(|s| pre.contains(s)),
            ..Self::default()
        };
        for line in source[body.start..start].lines() {
            ctx.observe(line);
        }
        ctx
    }
    pub(crate) fn plain(self) -> bool {
        self.env == 0 && self.braces == 0 && !self.math
    }
    fn next(mut self, level: usize) -> Self {
        for i in 0..level {
            if self.numbers[i..].iter().all(|n| *n == 0) {
                self.numbers[i] = 1;
            }
        }
        self.numbers[level] = self.numbers[level].saturating_add(1);
        self.numbers[level + 1..].fill(0);
        self
    }
    fn prefix(self, level: usize) -> String {
        self.next(level).numbers[..=level]
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }
    fn command(self, level: usize, title: &str) -> String {
        let mut cmd = String::new();
        for (i, name) in NAMES[..level].iter().enumerate() {
            if self.numbers[i] == 0 && self.next(level).numbers[i] == 1 {
                cmd.push_str(&format!(r"\setcounter{{{name}}}{{1}}"));
            }
        }
        format!("{cmd}\\{}{{{title}}}", NAMES[level])
    }
    fn read_heading(self, line: &str) -> Option<(usize, &str)> {
        if !self.plain() || !self.numbered {
            return None;
        }
        let mut rest = line;
        for prefix in [r"\setcounter{section}{1}", r"\setcounter{subsection}{1}"] {
            rest = rest.strip_prefix(prefix).unwrap_or(rest);
        }
        let (level, title) = heading(rest)?;
        // Ordinary TeX can intentionally number a subsection 0.1.
        if rest == line || level < self.numbers.len() && self.command(level, title) == line {
            Some((level, title))
        } else {
            None
        }
    }
    fn observe(&mut self, line: &str) {
        if let Some((level, _)) = self.read_heading(line) {
            if level >= self.numbers.len() {
                return;
            }
            if line.starts_with(r"\setcounter") {
                *self = self.next(level);
            } else {
                self.numbers[level] = self.numbers[level].saturating_add(1);
                self.numbers[level + 1..].fill(0);
            }
            return;
        }
        for (at, t, _) in super::writing::tokens(line) {
            match t {
                "%" => break,
                "{" => self.braces += 1,
                "}" => self.braces = self.braces.saturating_sub(1),
                "$" | "$$" => self.math = !self.math,
                r"\(" | r"\[" => self.math = true,
                r"\)" | r"\]" => self.math = false,
                "\\" => {
                    let tail = &line[at + 1..];
                    let name = &tail[..tail.bytes().take_while(u8::is_ascii_alphabetic).count()];
                    match name {
                        "begin" => self.env += 1,
                        "end" => self.env = self.env.saturating_sub(1),
                        "input" | "include" | "appendix" | "chapter" | "setcounter"
                        | "addtocounter" | "renewcommand" => self.numbered = false,
                        "section" | "subsection" | "subsubsection"
                            if !tail[name.len()..].starts_with('*') =>
                        {
                            self.numbered = false
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    fn safe_line(self, line: &str) -> bool {
        self.plain()
            && (label(line).is_some() || line == SPACE || !super::writing::raw_markup(line, false))
    }
    fn show(self, raw: &str) -> String {
        if let Some((level, title)) = self.read_heading(raw) {
            if level >= self.numbers.len() {
                return format!("{}{title}", RUN_IN[level - 3]);
            }
            let mut numbers = self.numbers;
            if raw.starts_with(r"\setcounter") {
                numbers[..level].iter_mut().for_each(|n| *n = (*n).max(1));
            }
            numbers[level] = numbers[level].saturating_add(1);
            let num = numbers[..=level]
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
            return format!("{num}{LABEL}{title}");
        }
        if self.plain() && raw == GAP {
            return SPACE.into();
        }
        if self.plain()
            && let Some(s) = raw.strip_suffix(r"\\")
            && !s.is_empty()
            && !s.ends_with('\\')
            && !super::writing::raw_markup(s, true)
        {
            return format!("{s}{BREAK}");
        }
        raw.to_owned()
    }
    fn encode(self, view: &str) -> String {
        if self.plain() {
            if self.numbered
                && let Some((level, title)) = run_in(view)
            {
                return format!("\\{}{{{title}}}", NAMES[level]);
            }
            if self.numbered
                && let Some((level, title)) = label(view)
            {
                return self.command(level, title);
            }
            if view == SPACE {
                return GAP.into();
            }
            if let Some(text) = view.strip_suffix(BREAK) {
                return format!(r"{text}\\");
            }
        }
        view.into()
    }
}

pub struct Blocks<'a> {
    raw: &'a str,
    pub text: String,
    initial: Context,
}

impl<'a> Blocks<'a> {
    pub fn new(raw: &'a str, initial: Context) -> Self {
        let mut ctx = initial;
        let text = raw
            .split('\n')
            .map(|line| {
                let line = line.trim_end_matches('\r');
                let shown = ctx.show(line);
                ctx.observe(line);
                shown
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self { raw, text, initial }
    }
    /// Map a caret in the block projection back to original UTF-8, skipping generated heading numbers.
    pub fn source_byte(&self, at: usize) -> Option<usize> {
        let mut ctx = self.initial;
        let mut shown_start = 0;
        let mut raw_start = 0;
        for line in self.raw.split('\n') {
            let raw = line.strip_suffix('\r').unwrap_or(line);
            let shown = ctx.show(raw);
            if at <= shown_start + shown.len() {
                let local = at.checked_sub(shown_start)?;
                if !shown.is_char_boundary(local) {
                    return None;
                }
                if shown == raw {
                    return Some(raw_start + local);
                }
                if let Some((_, title)) = ctx.read_heading(raw) {
                    let content = local.checked_sub(shown.len() - title.len())?;
                    return Some(raw_start + raw.len() - 1 - title.len() + content);
                }
                if let Some(t) = raw.strip_suffix(r"\\")
                    && local <= t.len()
                {
                    return Some(raw_start + local);
                }
                return None;
            }
            ctx.observe(raw);
            shown_start += shown.len() + 1;
            raw_start += line.len() + 1;
        }
        None
    }
    // Restore the live field's caret after a menu command changes the TeX wrapper.
    pub fn heading_caret(&self, byte: usize) -> Option<usize> {
        let mut raw_start = 0;
        let mut shown_start = 0;
        for (raw, shown) in self.raw.split('\n').zip(self.text.split('\n')) {
            let line = raw.trim_end_matches('\r');
            if byte <= raw_start + line.len() {
                let local = byte.checked_sub(raw_start)?;
                let offset = if line == shown {
                    local
                } else {
                    let title = title(line)?;
                    let inside = local.checked_sub(line.len() - title.len() - 1)?;
                    shown.len() - title.len() + inside.min(title.len())
                };
                let (display, offsets) = super::writing::displayed(&self.text);
                let at = shown_start + offset;
                return if offsets.is_empty() {
                    Some(display.get(..at)?.chars().count())
                } else {
                    offsets.binary_search(&at).ok()
                };
            }
            raw_start += raw.len() + 1;
            shown_start += shown.len() + 1;
        }
        None
    }
    fn before(&self, text: &str, at: usize) -> Context {
        let mut ctx = self.initial;
        let mut originals = self.raw.lines();
        for line in text[..at].split_terminator('\n') {
            match originals.next() {
                Some(raw)
                    if ctx.show(raw) == line
                        || super::writing::prose_projection(&ctx.show(raw)).0 == line =>
                {
                    ctx.observe(raw)
                }
                _ => ctx.observe(&ctx.encode(line)),
            }
        }
        ctx
    }
    pub fn restore(&self, new: &str, eol: &str, structural: bool) -> String {
        let old: Vec<_> = self.text.split('\n').collect();
        let raw: Vec<_> = self.raw.split('\n').collect();
        let revised: Vec<_> = new.split('\n').collect();
        let head = old.iter().zip(&revised).take_while(|(a, b)| a == b).count();
        let tail = old
            .iter()
            .rev()
            .zip(revised.iter().rev())
            .take(old.len().min(revised.len()) - head)
            .take_while(|(a, b)| a == b)
            .count();
        let mut ctx = self.initial;
        let mut result = String::new();
        for (i, line) in revised.iter().enumerate() {
            let same = if i < head {
                Some(i)
            } else if i >= revised.len() - tail {
                Some(old.len() - (revised.len() - i))
            } else {
                None
            };
            let src = if let Some(j) = same {
                raw[j].trim_end_matches('\r').to_owned()
            } else {
                // Keep an existing 0.x heading's counter semantics when its title changes.
                let old_level = (old.len() == revised.len())
                    .then(|| heading(raw[i].trim_end_matches('\r')))
                    .flatten()
                    .map(|(l, _)| l);
                let previous = raw
                    .get(i)
                    .filter(|_| i < old.len() - tail)
                    .map(|s| s.trim_end_matches('\r'))
                    .unwrap_or("");
                let literal = !structural
                    && ((label(line).is_some() && source_heading(previous).is_none())
                        || (run_in(line).is_some()
                            && !source_heading(previous).is_some_and(|(level, _)| level >= 3))
                        || (line.ends_with(BREAK) && !previous.ends_with(r"\\"))
                        || (*line == SPACE && previous != GAP));
                if literal {
                    line.to_string()
                } else if let Some((level, title)) = label(line)
                    && Some(level) == old_level
                    && ctx.numbered
                {
                    format!("\\{}{{{title}}}", NAMES[level])
                } else {
                    ctx.encode(line)
                }
            };
            result.push_str(&src);
            ctx.observe(&src);
            if i + 1 < revised.len() {
                if let Some(j) = same
                    && j + 1 < raw.len()
                {
                    result.push_str(if raw[j].ends_with('\r') { "\r\n" } else { "\n" });
                } else {
                    result.push_str(eol);
                }
            }
        }
        result
    }

    // Byte coordinates on the displayed buffer. Edits stay on the active line.
    pub fn action(
        &self,
        text: &str,
        selection: Range<usize>,
        action: Action,
    ) -> Option<(Range<usize>, String, usize)> {
        let start = text[..selection.start].rfind('\n').map_or(0, |p| p + 1);
        let end = text[selection.end..]
            .find('\n')
            .map_or(text.len(), |p| p + selection.end);
        if text[selection.clone()].contains('\n') {
            return None;
        }
        let ctx = self.before(text, start);
        let line = &text[start..end];
        if !ctx.safe_line(line) {
            return None;
        }
        let left = &text[start..selection.start];
        let current = label(line).or_else(|| run_in(line));
        if current.is_none() {
            let mut position = ctx;
            position.observe(left);
            if !position.plain() {
                return None;
            }
        }
        let result = match action {
            Action::Body => {
                let (_, title) = current?;
                (start..end, title.to_owned(), title.len())
            }
            Action::Enter | Action::LineBreak | Action::Paragraph if current.is_some() => {
                let (level, title) = current?;
                let content_start = end - title.len();
                if title.trim().is_empty() {
                    (start..end, String::new(), 0)
                } else {
                    let split = selection.start.max(content_start);
                    let right = &text[selection.end.max(content_start)..end];
                    let prefix = if matches!(action, Action::Enter) && level < ctx.numbers.len() {
                        format!("\n{}{LABEL}", ctx.next(level).prefix(level))
                    } else {
                        "\n\n".into()
                    };
                    let caret = split - start + prefix.len();
                    (
                        start..end,
                        format!("{}{prefix}{right}", &text[start..split]),
                        caret,
                    )
                }
            }
            Action::Enter if line.is_empty() && start > 0 => {
                let add = format!("{SPACE}\n\n");
                let len = add.len();
                (selection, add, len)
            }
            Action::Space => {
                let prefix = if left.is_empty() { "" } else { "\n\n" };
                let add = format!("{prefix}{SPACE}\n\n");
                let len = add.len();
                (selection, add, len)
            }
            Action::Enter | Action::LineBreak | Action::Paragraph => {
                let add = if matches!(action, Action::LineBreak)
                    && !left.trim().is_empty()
                    && !left.ends_with(BREAK)
                {
                    format!("{BREAK}\n")
                } else {
                    "\n\n".into()
                };
                let len = add.len();
                (selection, add, len)
            }
        };
        Some(result)
    }

    pub fn recognize(&self, text: &str, caret: usize) -> Option<(Range<usize>, String, usize)> {
        let start = text[..caret].rfind('\n').map_or(0, |p| p + 1);
        let typed = &text[start..caret];
        let prefix = typed.strip_suffix([' ', '　', '、'])?;
        let prefix = label(prefix).map_or(prefix, |(_, typed)| typed);
        let ctx = self.before(text, start);
        if !ctx.plain() || !ctx.numbered {
            return None;
        }
        for (level, md) in ["#", "##", "###"].iter().enumerate() {
            let number = ctx.prefix(level);
            if prefix == *md
                || prefix == format!("{number}.")
                || (prefix == number && (level > 0 || typed.ends_with('、')))
            {
                let label = format!("{number}{LABEL}");
                let len = label.len();
                return Some((start..caret, label, len));
            }
        }
        None
    }
}
