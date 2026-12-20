//! Publication captions identified by their printed words and line boxes.
//! The private process receives only fixed instructions and literal text.
use super::*;
use crate::tex::tex_group;
use anyhow::ensure;
use std::{sync::atomic::Ordering, time::Duration};

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Apa,
    Acm,
    Article,
    Tufte,
}

pub(crate) struct Change {
    needle: String,
    line: usize,
    float_end: usize,
    old: String,
    new: String,
}

#[test]
fn class_options_do_not_decide_the_printed_caption() {
    for (class, driver) in [
        ("[sigconf,nonacm]{acmart}", "-pdf"),
        ("[anonymous]{aastex701}", "-pdf"),
        ("[a4paper]{tufte-handout}", "-pdf"),
        ("[man,donotrepeattitle]{apa7}", "-lualatex"),
        ("{localpaper}", "-pdf"),
    ] {
        let source = format!(
            "\\documentclass{class}\n\\begin{{document}}\n\\begin{{figure}}\n\
             \\caption{{Measurements at the eastern station.}}\n\\end{{figure}}"
        );
        assert!(change(&source, &source.replace("eastern", "western"), driver).is_some());
    }
}

#[test]
fn ordinary_captions_share_one_printer_even_with_a_local_class() {
    for class in ["localpaper", "article", "aastex701"] {
        let source = format!(r"\documentclass[a4paper]{{{class}}}");
        let style = Style::hint(&source, "-pdf").expect("prepare a standard printer");
        assert_eq!(style.prefix("1:"), r"\normalsize\noindent Figure 1: ");
        assert_eq!(style.prefix("1."), r"\small\noindent{\bfseries Figure 1.} ");
    }
}

fn plain(s: &str) -> bool {
    s.bytes().all(|b| {
        b.is_ascii_whitespace() || b.is_ascii_alphanumeric() || b".,-:;!?()[]'/".contains(&b)
    })
}

const EMPHASIS: [&str; 3] = [r"\emph", r"\textbf", r"\textit"];

fn fragment(s: &str) -> bool {
    // The edit is relative to the last saved source. A formatting command
    // can arrive together with earlier typing on either side of it.
    let Some(at) = s.find('\\') else {
        return plain(s);
    };
    plain(&s[..at])
        && EMPHASIS.iter().any(|&cmd| {
            s[at..]
                .strip_prefix(cmd)
                .and_then(|body| tex_group(body, false))
                .is_some_and(|(arg, end)| plain(arg) && plain(end))
        })
}

fn url(s: &str) -> bool {
    s.starts_with("https://")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":/.-".contains(&b))
}

impl Style {
    // A class can suggest which printer to start during the full build.
    // Only the caption on the actual page selects the layout.
    fn hint(source: &str, driver: &str) -> Option<Self> {
        let class = source
            .lines()
            .map(|l| l.split('%').next().unwrap().trim())
            .find(|s| s.starts_with(r"\documentclass"))?
            .rsplit_once('{')?
            .1
            .strip_suffix('}')?;
        match (driver, class) {
            ("-lualatex", "apa7") => Some(Self::Apa),
            ("-pdf", "acmart") => Some(Self::Acm),
            ("-pdf", "tufte-handout") => Some(Self::Tufte),
            ("-pdf", _) => Some(Self::Article),
            _ => None,
        }
    }

    // Links keep their printed characters only. Labels have no ink.
    fn text(body: &str) -> Option<(String, String)> {
        if body.trim().is_empty() || body.lines().any(|s| s.trim().is_empty()) {
            return None;
        }
        let joined = body.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
        let mut rest = joined.as_str();
        let (mut view, mut code) = (String::new(), String::new());
        while !rest.is_empty() {
            let i = rest.find(['\\', '$']).unwrap_or(rest.len());
            let text = &rest[..i];
            if !plain(text) {
                return None;
            }
            view.push_str(text);
            code.push_str(text);
            rest = &rest[i..];
            if rest.is_empty() {
                break;
            }
            if let Some(s) = rest.strip_prefix(r"\&") {
                code.push_str(r"\&");
                view.push('&');
                rest = s;
            } else if let Some(cmd) = EMPHASIS.into_iter().find(|&c| rest.starts_with(c)) {
                let (arg, t) = tex_group(&rest[cmd.len()..], false)?;
                if !plain(arg) {
                    return None;
                }
                view.push_str(arg);
                code.push_str(&format!("{cmd}{{{arg}}}"));
                rest = t;
            } else if let Some(s) = rest.strip_prefix('$') {
                let (letter, t) = s.split_once('$')?;
                if letter.len() != 1 || !letter.as_bytes()[0].is_ascii_alphabetic() {
                    return None;
                }
                view.push_str(letter);
                code.push('$');
                code.push_str(letter);
                code.push('$');
                rest = t;
            } else if let Some(s) = rest.strip_prefix(r"\href") {
                let (link, t) = tex_group(s, false)?;
                let (arg, t) = tex_group(t, false)?;
                if !url(link) || !plain(arg) {
                    return None;
                }
                view.push_str(arg);
                code.push_str(&format!(r"\textcolor[cmyk]{{1,1,0,0}}{{{arg}}}"));
                rest = t;
            } else if let Some(s) = rest.strip_prefix(r"\url") {
                let (arg, t) = tex_group(s, false)?;
                if !url(arg) {
                    return None;
                }
                view.push_str(arg);
                code.push_str(&format!(r"\url{{{arg}}}"));
                rest = t;
            } else {
                let s = rest.strip_prefix(r"\label")?;
                let (label, t) = tex_group(s, false)?;
                if !t.is_empty()
                    || !label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b":-._".contains(&c))
                {
                    return None;
                }
                rest = t;
            }
        }
        view.retain(|c| !c.is_ascii_whitespace());
        Some((code.trim().into(), view.replace('\'', "’")))
    }
}

pub(crate) fn change(before: &str, after: &str, driver: &str) -> Option<Change> {
    if !matches!(driver, "-pdf" | "-lualatex") {
        return None;
    }
    let (a, b) = mapping::changed_bytes(before, after);
    let start = before[..a.start].rfind(r"\caption{")?;
    if !before[..start].rsplit('\n').next()?.trim().is_empty()
        || (before.contains(r"\documentclass") && !before[..start].contains(r"\begin{document}"))
    {
        return None;
    }
    let at = start + r"\caption".len();
    let (old, tail) = tex_group(before.get(at..)?, false)?;
    let (new, end) = tex_group(after.get(at..)?, false)?;
    if tail != end
        || old.is_empty()
        || before.matches(old).count() != 1
        || !fragment(&before[a])
        || !fragment(&after[b])
    {
        return None;
    }
    let prefix = &before[..start];
    let open = prefix.rfind(r"\begin{figure")?;
    let rest = &tail[..tail.find(r"\end{figure")?];
    if !prefix[..open].rsplit('\n').next()?.trim().is_empty()
        || !(prefix[open..].starts_with(r"\begin{figure}")
            || prefix[open..].starts_with(r"\begin{figure*}"))
        || prefix[open..].contains(r"\end{figure")
        || rest.contains(r"\begin{figure")
    {
        return None;
    }
    if prefix.contains(r"\fontfamily")
        || before.lines().any(|l| {
            let line = l.split('%').next().unwrap();
            [
                r"\if",
                r"\If",
                r"\listoffigures",
                r"\catcode",
                r"\captionsetup",
                r"\setmainfont",
                r"{fontspec}",
                r"\DeclareFont",
                r"\renewcommand{\rmdefault",
                r"\DeclareCaption",
                r"\begin{comment}",
                r"\renewcommand{\caption",
                r"\renewcommand{\text",
                r"\def\text",
                r"\DeclareTextFontCommand",
                r"\renewcommand*{\caption",
                r"\def\caption",
                r"\let\caption",
                r"\newenvironment{figure",
                r"\renewenvironment{figure",
            ]
            .iter()
            .any(|c| line.contains(c))
        })
    {
        return None;
    }
    let index = before.len() - tail.len();
    let line = 1 + before[..index].bytes().filter(|&b| b == b'\n').count();
    let float_end = line + rest.bytes().filter(|&b| b == b'\n').count();
    let (old, needle) = Style::text(old)?;
    let (new, _) = Style::text(new)?;
    (old != new && !needle.is_empty()).then_some(Change {
        needle,
        line,
        float_end,
        old,
        new,
    })
}

// Use the original integer coordinates, including those of deferred floats.
// They belong to a generated file, which is excluded from editor navigation.
fn origin(
    doc: &Edition,
    file: &Path,
    page: usize,
    rows: &[[f32; 4]],
    deferred: bool,
    lines: [usize; 2],
) -> Option<([i32; 3], usize)> {
    use std::io::{BufRead, BufReader};
    let path = doc.dir.path().join("proof.synctex");
    let mut sync = BufReader::new(fs::File::open(path).ok()?);
    let mut tags = std::collections::BTreeSet::new();
    let start = format!("{{{}", page + 1);
    let mut buffer = String::new();
    loop {
        buffer.clear();
        if sync.read_line(&mut buffer).ok()? == 0 {
            return None;
        }
        let line = buffer.trim_end();
        if line == start {
            break;
        }
        if let Some(t) = line.strip_prefix("Input:") {
            let (key, path) = t.split_once(':')?;
            let key = key.parse::<usize>().ok()?;
            let ours = if deferred {
                path.ends_with(".fff") && Path::new(path).file_stem() == file.file_stem()
            } else {
                doc.sync.aliases.get(&key).is_some_and(|(_, p)| p == file)
            };
            if ours {
                tags.insert(key);
            }
        }
        if let Some(value) = line
            .strip_prefix("X Offset:")
            .or_else(|| line.strip_prefix("Y Offset:"))
            && value.trim() != "0"
        {
            return None;
        }
    }
    const BP: f32 = 65781.76;
    let mut found = vec![None; rows.len()];
    for record in sync.lines() {
        let record = record.ok()?;
        if record.starts_with('}') {
            break;
        }
        if !record.starts_with('(') {
            continue;
        }
        let mut fields = record[1..].split(':');
        let (id, line) = fields.next()?.split_once(',')?;
        let tag = id.parse::<usize>().ok()?;
        let line = line.split(',').next()?.parse::<usize>().ok()?;
        if !tags.contains(&tag) || (!deferred && !lines.contains(&line)) {
            continue;
        }
        let (x, y) = fields.next()?.split_once(',')?;
        let x = x.parse::<i32>().ok()?;
        let y = y.parse::<i32>().ok()?;
        let mut size = fields.next()?.split(',');
        let w = size.next()?.parse::<i32>().ok()?;
        let height = size.next()?.parse::<i32>().ok()?;
        if x <= 0 || y <= 0 || w <= 0 || height <= 0 {
            continue;
        }
        for (&[l, t, r, b], slot) in rows.iter().zip(&mut found) {
            if (t..=b).contains(&(y as f32 / BP))
                && (x as f32 / BP - l).abs() < 1.5
                && (x as f32 + w as f32) / BP + 2. > r
            {
                let key = (tag, line, x, w, y);
                if slot.is_some_and(|v| v != key) {
                    return None;
                }
                *slot = Some(key);
            }
        }
    }
    let (tag, line, x, w, y) = (*found.first()?)?;
    found
        .iter()
        .all(|s| s.is_some_and(|(t, l, a, b, _)| (t, l, a, b) == (tag, line, x, w)))
        .then_some(([x, y, w], line))
}

#[test]
fn long_caption_can_change_at_the_end() {
    let old = format!(
        "\\begin{{figure}}\n\\caption{{{}end.}}\n\\end{{figure}}",
        "sentence ".repeat(700)
    );
    assert!(change(&old, &old.replace("end.", "finish."), "-pdf").is_some());
    assert!(change(&old, &old.replace("end.", r"\input{bad}"), "-pdf").is_none());
}

fn numbered(number: &str, deferred: bool) -> bool {
    let digits = if deferred {
        number
    } else if let Some(id) = number.strip_suffix(['.', ':']) {
        id
    } else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

impl Change {
    fn locate(
        &self,
        doc: &Edition,
        file: &Path,
        page: usize,
    ) -> Option<(Style, String, [i32; 3], usize)> {
        let words = &doc.pages.get(page)?.words;
        let (matched, _) = mapping::paragraph_words(words, &self.needle)?;
        let i = *matched.first()?;
        let label = words.get(i.checked_sub(2)?)?;
        let number = &words[i - 1];
        if label.text != "Figure" || (label.row, label.block) != (number.row, number.block) {
            return None;
        }
        let deferred = doc.driver == "-lualatex";
        if !numbered(&number.text, deferred) {
            return None;
        }
        let range = if deferred {
            if label.bounds[3] >= words[i].bounds[1]
                || (label.bounds[0] - words[i].bounds[0]).abs() > 1.
            {
                return None;
            }
            i
        } else {
            if (label.row, label.block) != (words[i].row, words[i].block) {
                return None;
            }
            i - 2
        };
        if matched.len() != matched.last()? - i + 1 {
            return None;
        }
        let mut rows = Vec::new();
        for line in
            words[range..=*matched.last()?].chunk_by(|a, b| (a.block, a.row) == (b.block, b.row))
        {
            let mut bounds = line[0].bounds;
            for word in line {
                let [l, t, r, b] = word.bounds;
                bounds = [
                    bounds[0].min(l),
                    bounds[1].min(t),
                    bounds[2].max(r),
                    bounds[3].max(b),
                ];
            }
            rows.push(bounds);
        }
        if (rows.len() == 1) != deferred {
            return None;
        }
        let (position, line) = origin(
            doc,
            file,
            page,
            &rows,
            deferred,
            [self.line, self.float_end],
        )?;
        let style = if deferred {
            Style::Apa
        } else if line != self.line {
            // A margin caption is emitted when the float closes.
            number.text.ends_with(':').then_some(Style::Tufte)?
        } else if number.text.ends_with('.') || doc.roman_fonts.1 {
            Style::Article
        } else {
            Style::Acm
        };
        Some((style, number.text.clone(), position, rows.len()))
    }
}

impl Style {
    fn header(self) -> &'static str {
        match self {
            // apa7's default fonts use T1 Latin Modern, including under LuaTeX.
            Self::Apa => {
                r"\documentclass[12pt]{article}\usepackage{lmodern}\usepackage[T1]{fontenc}\AtBeginDocument{\pagewidth=8.5in\pageheight=11in}"
            }
            Self::Acm => r"\documentclass[sigconf]{acmart}",
            Self::Article => r"\documentclass{article}\usepackage{xcolor}",
            Self::Tufte => r"\documentclass{tufte-handout}",
        }
    }

    fn prefix(self, number: &str) -> String {
        match self {
            Self::Apa => r"\raggedright\itshape\noindent ".into(),
            Self::Acm => format!(r"\normalsize\frenchspacing\bfseries\noindent Figure {number} "),
            Self::Article if number.ends_with('.') => {
                format!(r"\small\noindent{{\bfseries Figure {number}}} ")
            }
            Self::Article => format!(r"\normalsize\noindent Figure {number} "),
            Self::Tufte => {
                format!(
                    r"\@tufte@caption@font\@tufte@caption@justification\noindent Figure {number} "
                )
            }
        }
    }
}

mod worker;
pub(crate) use worker::Warm;

impl Change {
    pub(crate) fn render(
        &self,
        doc: &Edition,
        base: &ColorImage,
        file: &Path,
        n: usize,
        stop: &Arc<AtomicBool>,
        warm: Warm,
    ) -> Result<ColorImage> {
        ensure!(!doc.reads_file_details && !stop.load(Ordering::Relaxed));
        let (style, id, [x, y, w], rows) = self.locate(doc, file, n).context("caption position")?;
        for body in [&self.old, &self.new] {
            ensure!(style == Style::Article || !body.contains(r"\textcolor"));
            ensure!(style == Style::Acm || !body.contains(r"\url"));
        }
        let size = doc.pages[n].size;
        let fit = |prefix: &str| {
            ensure!(!stop.load(Ordering::Relaxed));
            let mut source = String::new();
            for body in [&self.old, &self.new] {
                source.push_str(&format!("\\LLone{{{x}}}{{{y}}}{{{w}}}{{{prefix}{body}}}\n"));
            }
            let pair = warm.pair(style, source, rows, size, stop)?;
            paint(base, size, y, pair, stop)
        };
        let prefix = style.prefix(&id);
        let result = fit(&prefix);
        // The separator may use the label font or the following text font.
        // The printed caption must match with the same choice for both texts.
        if result.is_err()
            && let Some(label) = prefix.strip_suffix("} ")
        {
            return fit(&format!("{label} }}"));
        }
        result
    }
}

fn paint(
    base: &ColorImage,
    size: [f32; 2],
    y: i32,
    pair: worker::Pair,
    stop: &AtomicBool,
) -> Result<ColorImage> {
    // Crop on integer pixel boundaries, keeping a margin for overshoot.
    let scale = Edition::RASTER_EDGE as f64 / f64::from(size[0].max(size[1]));
    let to_pixel = |sp: i64| (sp as f64 * scale / 65781.76).round() as usize;
    let top = to_pixel(i64::from(y) - i64::from(pair.height)).saturating_sub(32);
    let bottom = (to_pixel(i64::from(y) + i64::from(pair.depth)) + 32).min(base.height());
    ensure!(top < bottom);
    ensure!(!stop.load(Ordering::Relaxed));
    let dir = tempdir()?;
    let pdf = dir.path().join("render.pdf");
    fs::write(&pdf, pair.pdf)?;
    // Both pages use the same paper size and the same binary PPM header.
    let mut cmd = command("pdftoppm");
    cmd.args(["-f", "1", "-l", "2", "-scale-to"])
        .arg(Edition::RASTER_EDGE.to_string())
        .arg("-y")
        .arg(top.to_string())
        .arg("-H")
        .arg((bottom - top).to_string())
        .arg(pdf);
    let data = capture(cmd, std::process::Stdio::null(), stop, 10)?;
    let (a, b) = data.split_at(data.len() / 2);
    combine(base, top, &ppm(a)?, &ppm(b)?)
}

// Require exact reproduction inside a one-pixel border around all old and new ink.
fn combine(base: &ColorImage, y0: usize, old: &ColorImage, new: &ColorImage) -> Result<ColorImage> {
    ensure!(
        old.size == new.size && base.width() == old.width() && y0 + old.height() <= base.height()
    );
    let [w, h] = old.size;
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    let white = eframe::egui::Color32::WHITE;
    for (i, (&a, &b)) in old.pixels.iter().zip(&new.pixels).enumerate() {
        if a != white || b != white {
            left = left.min(i % w);
            right = right.max(i % w + 1);
            top = top.min(i / w);
            bottom = bottom.max(i / w + 1);
        }
    }
    ensure!(left > 0 && right < w && top > 0 && bottom < h && left < right && top < bottom);
    let mut output = base.clone();
    for y in top - 1..=bottom {
        let span = y * w + left - 1..y * w + right + 1;
        let target = span.start + y0 * w..span.end + y0 * w;
        ensure!(
            base.pixels[target.clone()] == old.pixels[span.clone()],
            "original caption pixels"
        );
        output.pixels[target].copy_from_slice(&new.pixels[span]);
    }
    Ok(output)
}
