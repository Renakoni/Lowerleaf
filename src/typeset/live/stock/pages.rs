//! Literal article bodies. Never pass arbitrary project text to the preview engine.
use super::*;
use crate::project::Inputs;
use std::path::PathBuf;

use crate::typeset::edition::View;
use crate::typeset::edition::standby::write_layout;
use crate::typeset::picture::{Placement, Replacement};

#[derive(Clone)]
struct Article {
    header: String,
    body: String,
    figure: Option<String>,
}

fn literal(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" ,'.:;!?-()".contains(&b))
}

fn drawing(s: &str) -> bool {
    let Some((keys, path)) = s.strip_prefix(r"\draw[").and_then(|s| s.split_once(']')) else {
        return false;
    };
    keys.split(',').all(|k| {
        matches!(
            k.trim(),
            "red" | "green" | "blue" | "black" | "thick" | "thin" | "dashed"
        )
    }) && path.trim_end().ends_with(';')
        && path
            .bytes()
            .all(|c| c.is_ascii_digit() || b" .,-();".contains(&c))
}

fn page_colour(line: &str) -> bool {
    let Some(arg) = line
        .strip_prefix(r"\pagecolor{")
        .and_then(|v| v.strip_suffix('}'))
    else {
        return false;
    };
    let (name, ratio) = arg.split_once('!').unwrap_or((arg, "100"));
    matches!(
        name,
        "red" | "blue" | "green" | "yellow" | "white" | "black" | "cyan" | "magenta" | "gray"
    ) && !ratio.is_empty()
        && ratio.bytes().all(|b| b.is_ascii_digit())
        && ratio.parse::<u8>().is_ok_and(|n| n <= 100)
}

// Accept simple series, never expressions, file sources or code hooks.
fn series<'a>(start: &str, lines: &mut impl Iterator<Item = &'a str>) -> Option<()> {
    let (name, mut opts) = start.strip_prefix(r"\begin{")?.split_once('}')?;
    if !matches!(
        name,
        "axis" | "loglogaxis" | "semilogxaxis" | "semilogyaxis"
    ) {
        return None;
    }
    if let Some(mut s) = opts.trim().strip_prefix('[') {
        loop {
            s = s.trim();
            if s.is_empty() {
                s = lines.next()?;
                continue;
            }
            if let Some(keys) = s.strip_suffix(']') {
                opts = keys;
            } else {
                opts = s.strip_suffix(',')?;
            }
            for key in opts.split(',').filter(|s| !s.trim().is_empty()) {
                let (k, v) = key.trim().split_once('=')?;
                if !matches!(k, "xlabel" | "ylabel") || !literal(v) {
                    return None;
                }
            }
            if s.ends_with(']') {
                break;
            }
            s = lines.next()?;
        }
    } else if !opts.is_empty() {
        return None;
    }
    let end = format!(r"\end{{{name}}}");
    let mut points = 0;
    while let Some(line) = lines.next() {
        if line == end {
            return (points > 0).then_some(());
        }
        if line.is_empty()
            || line
                .strip_prefix(r"\legend{")
                .and_then(|s| s.strip_suffix('}'))
                .is_some_and(literal)
        {
            continue;
        }
        let mut row = line
            .strip_prefix(r"\addplot coordinates")?
            .trim()
            .strip_prefix('{')?;
        loop {
            row = row.trim_start();
            if row == "};" {
                break;
            }
            if row.is_empty() {
                row = lines.next()?;
                continue;
            }
            let (pair, rest) = row.strip_prefix('(')?.split_once(')')?;
            let (x, y) = pair.split_once(',')?;
            points += 1;
            if ![x, y].iter().all(|v| {
                let v = v.trim();
                v.bytes()
                    .all(|b| b.is_ascii_digit() || b".+-eE".contains(&b))
                    && v.parse::<f64>().is_ok_and(f64::is_finite)
            }) {
                return None;
            }
            row = rest;
        }
    }
    None
}

fn simple(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn width(line: &str) -> Option<&str> {
    let mut arg = line.strip_prefix(r"\includegraphics")?;
    if let Some(value) = arg.strip_prefix("[width=") {
        let (n, tail) = value.split_once(']')?;
        let n = n
            .strip_suffix(r"\linewidth")
            .or_else(|| n.strip_suffix(r"\textwidth"))?;
        if !n.bytes().all(|c| c.is_ascii_digit() || c == b'.')
            || !(0.01..=1.0).contains(&n.parse::<f64>().ok()?)
        {
            return None;
        }
        arg = tail;
    }
    let file = arg.strip_prefix('{')?.strip_suffix('}')?;
    let (stem, ext) = file.split_once('.')?;
    (simple(stem) && matches!(ext, "png" | "jpg" | "jpeg")).then_some(file)
}

fn article(inputs: &Inputs, main: &Path, edit: Option<(&Path, &str)>) -> Option<Article> {
    let source = |path: &Path| match edit {
        Some((p, s)) if path == p => Some(s),
        _ => inputs.texts.get(path).map(String::as_str),
    };
    let (head, tail) = source(main)?.split_once(r"\begin{document}")?;
    let (body, end) = tail.split_once(r"\end{document}")?;
    if !end.trim().is_empty() || head.contains("^^") {
        return None;
    }
    let pre: Vec<_> = head
        .lines()
        .map(|s| s.split('%').next().unwrap_or_default().trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !matches!(
        *pre.first()?,
        r"\documentclass{article}"
            | r"\documentclass[10pt]{article}"
            | r"\documentclass[11pt]{article}"
            | r"\documentclass[12pt]{article}"
            | r"\documentclass[a4paper]{article}"
    ) || !pre[1..].iter().all(|s| {
        matches!(
            *s,
            r"\usepackage{graphicx,xcolor}"
                | r"\usepackage{graphicx}"
                | r"\usepackage{xcolor}"
                | r"\usepackage{tikz}"
                | r"\usepackage{pgfplots}"
        ) || s
            .strip_prefix(r"\pgfplotsset{compat=1.")
            .and_then(|v| v.strip_suffix('}'))
            .is_some_and(|v| (1..=2).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
    }) {
        return None;
    }
    let mut text = String::new();
    for line in body.lines() {
        if let Some(key) = line
            .trim()
            .strip_prefix(r"\input{")
            .and_then(|k| k.strip_suffix('}'))
        {
            let key = key.strip_suffix(".tex").unwrap_or(key);
            if !simple(key) {
                return None;
            }
            text.push_str(source(Path::new(&format!("{key}.tex")))?);
        } else {
            text.push_str(line);
        }
        text.push('\n');
    }
    let mut figure = None;
    let mut vector = false;
    let mut open = false;
    let mut plot = false;
    let charts = pre.contains(&r"\usepackage{pgfplots}");
    let mut lines = text.trim().lines().map(str::trim).peekable();
    if lines.peek().is_some_and(|s| page_colour(s)) {
        lines.next();
    }
    while let Some(s) = lines.next() {
        if plot && charts && s.starts_with(r"\begin{") {
            series(s, &mut lines)?;
            vector = true;
            continue;
        }
        if literal(s)
            || s.strip_suffix(r"\par").is_some_and(literal)
            || matches!(s, r"\par" | r"\clearpage" | r"\newpage" | r"\centering")
        {
            continue;
        }
        if let Some(arg) = s.strip_prefix(r"\begin{figure}") {
            let opts = arg.strip_suffix(r"\centering").unwrap_or(arg).trim();
            if open
                || !(opts.is_empty()
                    || opts
                        .strip_prefix('[')?
                        .strip_suffix(']')?
                        .bytes()
                        .all(|c| b"!htbp".contains(&c)))
            {
                return None;
            }
            open = true;
        } else if open && s == r"\end{figure}" {
            open = false;
        } else if open && let Some(arg) = s.strip_prefix(r"\caption{") {
            let (caption, extra) = arg.split_once('}')?;
            if !literal(caption)
                || (!extra.is_empty()
                    && !literal(extra.strip_prefix(r"\label{")?.strip_suffix('}')?))
            {
                return None;
            }
        } else if let Some(key) = width(s) {
            if !inputs.has_asset(Path::new(key))
                || figure.as_deref().is_some_and(|name| name != key)
            {
                return None;
            }
            figure = Some(key.to_owned());
        } else {
            let mut draw = s;
            if let Some(t) = draw.strip_prefix(r"\begin{tikzpicture}") {
                if plot {
                    return None;
                }
                plot = true;
                draw = t.trim();
            }
            if !plot {
                return None;
            }
            if let Some(t) = draw.strip_suffix(r"\end{tikzpicture}") {
                plot = false;
                draw = t.trim();
            }
            if !draw.is_empty() {
                if !drawing(draw) {
                    return None;
                }
                vector = true;
            }
        }
    }
    (!open && !plot && (vector || figure.is_some()) && (!charts || figure.is_none())).then(|| {
        Article {
            header: pre.join("\n"),
            body: text,
            figure,
        }
    })
}

#[derive(Default)]
struct Resources {
    glyphs: std::collections::BTreeSet<u16>,
    images: std::collections::BTreeSet<Vec<u8>>,
}
fn resources(data: &[u8], name: &[u8], stride: usize) -> Result<Resources> {
    let mut set = Resources::default();
    let mut active = false;
    for op in lopdf::content::Content::decode(data)?.operations {
        let args = &op.operands;
        match op.operator.as_str() {
            "Tf" => {
                ensure!(args.len() == 2 && args[0].as_name()? == name);
                active = true;
            }
            "TJ" | "Tj" => {
                ensure!(active && args.len() == 1);
                let parts = if op.operator == "TJ" {
                    args[0].as_array()?
                } else {
                    args
                };
                for part in parts {
                    if matches!(part, lopdf::Object::Integer(_) | lopdf::Object::Real(_)) {
                        continue;
                    }
                    let text = part.as_str()?;
                    ensure!(text.len() % stride == 0);
                    for code in text.chunks_exact(stride) {
                        set.glyphs.insert(if stride == 2 {
                            u16::from_be_bytes([code[0], code[1]])
                        } else {
                            code[0].into()
                        });
                    }
                }
            }
            "Do" => {
                ensure!(args.len() == 1);
                set.images.insert(args[0].as_name()?.to_vec());
            }
            "BT" | "ET" | "Td" | "Tm" | "q" | "Q" | "cm" | "G" | "g" | "RG" | "rg" | "S" | "l"
            | "m" | "n" | "w" | "d" | "re" | "f" | "k" | "K" => (),
            _ => anyhow::bail!("unsupported drawing operator"),
        }
    }
    ensure!(!set.glyphs.is_empty());
    Ok(set)
}

fn trim(mut data: &[u8]) -> &[u8] {
    while data.last().is_some_and(u8::is_ascii_whitespace) {
        data = &data[..data.len() - 1];
    }
    data
}

// The first shipout can reset both inks to black once more than later
// editions. Accept the duplicate before the text or after a common background.
fn same_paint(current: &[u8], original: &[u8]) -> bool {
    let (current, original) = (trim(current), trim(original));
    if current == original {
        return true;
    }
    let (a, b, reset) = if let Some(args) = current.strip_prefix(b" q ") {
        let Some(i) = args.windows(4).position(|x| x == b" cm ") else {
            return false;
        };
        if !args[..i]
            .iter()
            .all(|x| x.is_ascii_digit() || b" -.".contains(x))
        {
            return false;
        }
        let at = 3 + i + 4;
        let Some(rest) = original.strip_prefix(&current[..at]) else {
            return false;
        };
        (&current[at..], rest, b"0 G 0 g ")
    } else {
        // A solid page background precedes the first text. Match the
        // whole rectangle, including colour and dimensions, byte for byte.
        let end = b" re f\nQ\n";
        let at = current
            .windows(end.len())
            .position(|x| x == end)
            .filter(|&i| {
                current[..i]
                    .iter()
                    .all(|b| b.is_ascii_digit() || b". -\nqkgGrRK".contains(b))
            })
            .map_or(0, |i| i + end.len());
        let Some(rest) = original.strip_prefix(&current[..at]) else {
            return false;
        };
        (&current[at..], rest, b"0 g 0 G\n")
    };
    a.starts_with(reset) && b.strip_prefix(reset) == Some(a)
}

#[derive(Default)]
struct Baseline {
    prior: Vec<u8>,
    font: Vec<u8>,
    stride: usize,
    glyphs: std::collections::BTreeSet<u16>,
    sheets: Vec<(usize, lopdf::ObjectId, std::collections::BTreeSet<Vec<u8>>)>,
}
impl Baseline {
    fn read(req: &Request) -> Result<Self> {
        let pdf = lopdf::Document::load(&req.doc.pdf)?;
        let page = pdf.page_iter().nth(req.page).context("page")?;
        let pages = pdf.get_page_contents(page);
        // xdvipdfmx emits the constant page colour as a separate stream.
        // Keep that first stream, and replace only the foreground.
        let (stream, old) = match pages.as_slice() {
            [stream] => (*stream, pdf.get_page_content(page)?),
            [_, stream]
                if matches!(req.source, Source::Picture(..))
                    && req.old.body.trim_start().starts_with(r"\pagecolor{") =>
            {
                (
                    *stream,
                    pdf.get_object(*stream)?.as_stream()?.get_plain_content()?,
                )
            }
            _ => anyhow::bail!("unexpected layers"),
        };
        ensure!(!pdf.get_dictionary(page)?.has(b"Annots"));
        // Axis ticks can introduce different mathematical fonts.
        // Check the old stream but let TeX finish embedding the new page.
        if req.old.header.contains(r"\usepackage{pgfplots}") {
            return Ok(Self {
                prior: old,
                ..Self::default()
            });
        }
        let fonts = pdf.get_page_fonts(page)?;
        ensure!(fonts.len() == 1);
        let (font, face) = fonts.into_iter().next().unwrap();
        let stride = match face.get(b"Subtype")?.as_name()? {
            b"Type1" => 1,
            b"Type0" if face.get(b"Encoding")?.as_name()? == b"Identity-H" => 2,
            _ => anyhow::bail!("unsupported font"),
        };
        let Resources { mut glyphs, images } = resources(&old, &font, stride)?;
        let mut sheets = vec![(req.page, stream, images)];
        // A float can move onto a page that had no picture. Reuse the
        // resources of another sheet only for the very same embedded font.
        let view = pdf.get_dictionary(page)?;
        for (n, id) in pdf.page_iter().enumerate() {
            if id == page
                || req
                    .doc
                    .pages
                    .get(n)
                    .is_none_or(|p| p.size != req.doc.pages[req.page].size)
            {
                continue;
            }
            let sheet = pdf.get_dictionary(id)?;
            let streams = pdf.get_page_contents(id);
            let fonts = pdf.get_page_fonts(id)?;
            if streams.len() != 1
                || sheet.has(b"Annots")
                || fonts.len() != 1
                || !fonts.get(&font).is_some_and(|f| std::ptr::eq(*f, face))
                || ["MediaBox", "CropBox", "UserUnit", "Rotate"]
                    .iter()
                    .any(|key| sheet.get(key.as_bytes()).ok() != view.get(key.as_bytes()).ok())
            {
                continue;
            }
            if let Ok(other) = resources(&pdf.get_page_content(id)?, &font, stride) {
                glyphs.extend(other.glyphs);
                sheets.push((n, streams[0], other.images));
            }
        }
        // Moving a float can alternate between using its image and no
        // image. Prefer a sheet that can render both without restarting
        // the waiting rasterizer for a different physical page.
        sheets.sort_by_key(|(_, _, images)| images.is_empty());
        Ok(Self {
            prior: old,
            font,
            stride,
            glyphs,
            sheets,
        })
    }

    fn sheet(&self, need: &Resources) -> Option<(usize, lopdf::ObjectId)> {
        if !need.glyphs.is_subset(&self.glyphs) {
            return None;
        }
        self.sheets
            .iter()
            .find(|(_, _, images)| need.images.is_subset(images))
            .map(|(n, stream, _)| (*n, *stream))
    }
}

// A private copy with a final type specimen. The old material is
// shipped first. The additional page only extends the embedded subset.
struct Specimen {
    inputs: Inputs,
    pages: usize,
    bytes: Vec<u8>,
}
impl Specimen {
    fn prepare(s: &Start, stop: &AtomicBool) -> Result<Self> {
        let old = &s.old;
        let sample = concat!(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz\n\n",
            "0123456789 . , ' : ; ! ? ( ) - -- --- ff fi fl ffi ffl\n"
        );
        let body = format!("{}\n\\par\\clearpage\n{sample}", old.body);
        let art = Article {
            body,
            header: old.header.clone(),
            figure: old.figure.clone(),
        };
        let mut machine = Machine::open(&s.root, &s.main, &s.inputs, &art, stop, None)?;
        let pages = machine.initial.as_ref().context("pages")?.1;
        ensure!(pages >= 2);
        machine.close(stop)?;
        let path = machine.dir.path().join("worker.pdf");
        Edition::check_pdf_memory(&path)?;
        Ok(Self {
            inputs: s.inputs.clone(),
            pages,
            bytes: fs::read(path)?,
        })
    }

    fn sheet(&self, p: &Press, need: &Resources) -> Result<lopdf::ObjectId> {
        ensure!(p.page + 1 < self.pages && self.inputs == *p.doc.inputs);
        let pdf = lopdf::Document::load_mem(&self.bytes)?;
        let font = &p.baseline.font;
        let read = |i: usize| -> Result<_> {
            let id = pdf.page_iter().nth(i).context("private page")?;
            let fonts = pdf.get_page_fonts(id)?;
            ensure!(fonts.len() == 1);
            let mut data = pdf.get_page_content(id)?;
            let tag = if p.machine.xe {
                format!("/LLPAGE0:{} BMC EMC ", i + 1)
            } else {
                format!("%LLPAGE0:{}\n", i + 1)
            };
            let start = data
                .windows(tag.len())
                .position(|v| v == tag.as_bytes())
                .context("tag")?;
            data.drain(start..start + tag.len());
            Ok((id, *fonts.get(font).context("font")?, data))
        };
        let (id, face, original) = read(p.page)?;
        let (_, extra, sample) = read(self.pages - 1)?;
        ensure!(std::ptr::eq(face, extra) && trim(&original) == trim(&p.baseline.prior));
        let mut have = resources(&original, font, p.baseline.stride)?;
        have.glyphs
            .extend(resources(&sample, font, p.baseline.stride)?.glyphs);
        ensure!(need.glyphs.is_subset(&have.glyphs) && need.images.is_subset(&have.images));
        let streams = pdf.get_page_contents(id);
        ensure!(streams.len() == 1);
        Ok(streams[0])
    }
}

struct Machine {
    child: ChildGuard,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    lines: mpsc::Receiver<String>,
    dir: tempfile::TempDir,
    xe: bool,
    initial: Option<(String, usize)>,
}
struct Press {
    last_chart: Option<Vec<u8>>,
    pending: Option<View>,
    machine: Machine,
    count: u32,
    offset: u64,
    doc: Arc<Edition>,
    page: usize,
    baseline: Baseline,
}

impl Machine {
    fn open(
        root: &Path,
        main: &Path,
        inputs: &Inputs,
        art: &Article,
        stop: &AtomicBool,
        prior: Option<&Replacement>,
    ) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        if let Some(change) = prior {
            // The disk already contains the replacement. A cold start must
            // reproduce the accepted page using the mirror's original geometry.
            let file = art.figure.as_deref().context("original image")?;
            write_layout(fs::File::create(dir.path().join(file))?, &change.before)?;
        } else if let Some(file) = &art.figure {
            let path = root.join(file);
            ensure!(fs::symlink_metadata(&path)?.is_file());
            ensure!(inputs.same_dependencies(&Inputs::read(root, main)?));
            fs::copy(&path, dir.path().join(file))?;
            ensure!(inputs.same_dependencies(&Inputs::read(root, main)?));
        }
        let (engine, compression) = match engine(&inputs.texts[main]) {
            "-pdf" => (
                "pdflatex",
                r"\pdfcompresslevel=0\pdfobjcompresslevel=0\relax ",
            ),
            "-xelatex" => ("xelatex", ""),
            _ => (
                "lualatex",
                r"\pdfvariable compresslevel=0\pdfvariable objcompresslevel=0\relax ",
            ),
        };
        let xe = engine == "xelatex";
        let src = format!("{compression}{}\n{}", art.header, include_str!("pages.tex"));
        fs::write(dir.path().join("worker.tex"), src)?;
        let mut cmd = crate::typeset::preview_command(engine);
        if xe {
            cmd.arg("-output-driver=xdvipdfmx -q -E -z 0");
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
        let pipe = child.0.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if (line.starts_with("LL") || line.starts_with("Missing character:"))
                    && tx.send(line).is_err()
                {
                    break;
                }
            }
        });
        response(&lines, 40, stop)?;
        let mut machine = Self {
            child,
            #[cfg(windows)]
            _job: job,
            lines,
            dir,
            xe,
            initial: None,
        };
        // Load image data, fonts and the driver during the initial compile.
        // The first request still validates the original page against TeX.
        let pages = machine.run(&art.body, 0, stop)?;
        machine.initial = Some((art.body.clone(), pages));
        Ok(machine)
    }

    fn close(&mut self, stop: &AtomicBool) -> Result<()> {
        let start = Instant::now();
        let stdin = self.child.0.stdin.as_mut().unwrap();
        writeln!(stdin, "0")?;
        stdin.flush()?;
        loop {
            if let Some(status) = self.child.0.try_wait()? {
                ensure!(status.success());
                return Ok(());
            }
            ensure!(!stop.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(8));
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn run(&mut self, body: &str, number: u32, stop: &AtomicBool) -> Result<usize> {
        fs::write(
            self.dir.path().join("llbody.tex"),
            format!("\\def\\LLserial{{{number}}}\n{body}\n"),
        )?;
        let stdin = self.child.0.stdin.as_mut().unwrap();
        writeln!(stdin, "1")?;
        stdin.flush()?;
        let info = response(&self.lines, 8, stop)?;
        ensure!(
            !info
                .iter()
                .any(|line| line.starts_with("Missing character:"))
        );
        let n = info
            .iter()
            .find_map(|s| s.strip_prefix("LLPAGES "))
            .context("page count")?
            .parse::<usize>()?;
        Ok(n)
    }
}

// Only retain the tagged page description. There may be arbitrarily large
// raster streams before or after it in the growing worker PDF.
fn tagged_page(
    mut file: fs::File,
    offset: &mut u64,
    tag: &[u8],
    stop: &AtomicBool,
) -> Result<Vec<u8>> {
    use std::io::{Seek, SeekFrom};
    let mut bytes = [0u8; 65536];
    let mut pos = file.seek(SeekFrom::Start(*offset))?;
    let mut carry = 0;
    let mut begin = None;
    let mut marker = None;
    let mut progress = Instant::now();
    loop {
        ensure!(!stop.load(Ordering::Relaxed));
        let n = file.read(&mut bytes[carry..])?;
        if n == 0 {
            ensure!(
                progress.elapsed() < Duration::from_secs(2),
                "waiting for page stream"
            );
            thread::sleep(Duration::from_millis(3));
            continue;
        }
        progress = Instant::now();
        let window = &bytes[..carry + n];
        let base = pos - carry as u64;
        if marker.is_none() {
            let at = window.windows(tag.len()).position(|s| s == tag);
            let prefix = &window[..at.unwrap_or(window.len())];
            if let Some(i) = prefix.windows(8).rposition(|s| s == b"\nstream\n") {
                begin = Some(base + i as u64 + 8);
            }
            marker = at.map(|i| base + i as u64);
        }
        if let Some(at) = marker {
            let skip = (at + tag.len() as u64).saturating_sub(base) as usize;
            if let Some(i) = window[skip..].windows(10).position(|s| s == b"\nendstream") {
                let begin = begin.context("stream start")?;
                let end = base + (skip + i) as u64;
                // All bytes already present belong to this or an earlier request.
                *offset = file.metadata()?.len();
                file.seek(SeekFrom::Start(begin))?;
                let len = usize::try_from(end - begin)?;
                let mut page = Vec::new();
                page.try_reserve_exact(len)?;
                page.resize(len, 0);
                file.read_exact(&mut page)?;
                let index = usize::try_from(at - begin)?;
                page.drain(index..index + tag.len());
                return Ok(page);
            }
        }
        pos += n as u64;
        let end = window.len();
        carry = end.min(tag.len().max(10) - 1);
        bytes.copy_within(end - carry..end, 0);
    }
}

#[test]
fn page_after_large_rasters_and_split_stream_markers() -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut file = tempfile::tempfile()?;
    let mut offset = 0;
    let stop = AtomicBool::new(false);
    let tag = b"%LLPAGE2:3\n";
    for (prefix, edge) in [(72 << 20, 4), (65536, 15), (65536, 27)] {
        file.seek(SeekFrom::Start(offset + prefix - edge))?;
        file.write_all(b"\nstream\nq\n%LLPAGE2:3\nQ\nendstream\n")?;
        file.write_all(b"\nstream\ntrailing bytes\nendstream\n")?;
        let end = file.stream_position()?;
        assert_eq!(
            tagged_page(file.try_clone()?, &mut offset, tag, &stop)?,
            b"q\nQ"
        );
        assert_eq!(offset, end);
    }
    Ok(())
}

impl Press {
    fn open(req: &Request, ready: Option<Machine>, stop: &AtomicBool) -> Result<Self> {
        let art = &req.old;
        let machine = if let Some(m) = ready {
            m
        } else {
            let prior = match &req.source {
                Source::Picture(change, _) => Some(change),
                _ => None,
            };
            Machine::open(&req.root, &req.main, &req.doc.inputs, art, stop, prior)?
        };
        let baseline = Baseline::read(req)?;
        let mut press = Self {
            last_chart: None,
            pending: None,
            machine,
            count: 0,
            offset: 0,
            doc: req.doc.clone(),
            page: req.page,
            baseline,
        };
        ensure!(
            trim(&press.typeset(&art.body, stop)?) == trim(&press.baseline.prior),
            "unmatched base"
        );
        Ok(press)
    }

    fn compatible(&self, req: &Request) -> bool {
        if self.count >= 96 {
            return false;
        }
        // The machine still has the file that was present during startup.
        // Subsequent image edits use fresh names. A text edit starts fresh.
        if self.last_chart.is_some() {
            return matches!(req.source, Source::Picture(..))
                && self.page == req.page
                && (Arc::ptr_eq(&self.doc, &req.doc)
                    || req
                        .doc
                        .inputs
                        .replaced_picture(&self.doc.inputs)
                        .is_some_and(|file| {
                            Some(file) == req.old.figure.as_deref().map(Path::new)
                        }));
        }
        if Arc::ptr_eq(&self.doc, &req.doc) {
            return true;
        }
        Self::matches(&self.doc.inputs, req)
    }

    fn matches(old: &Inputs, req: &Request) -> bool {
        let current = &req.doc.inputs;
        old.same_dependencies(current)
            && old.texts[&req.main].split(r"\begin{document}").next()
                == current.texts[&req.main].split(r"\begin{document}").next()
            && article(old, &req.main, None).is_some_and(|last| last.figure == req.old.figure)
    }

    fn rebase(&mut self, req: &Request, stop: &AtomicBool) -> Result<()> {
        if self.page != req.page || !Arc::ptr_eq(&self.doc, &req.doc) {
            let baseline = Baseline::read(req)?;
            self.page = req.page;
            let previous = if let Some(data) = self.last_chart.take() {
                data
            } else {
                self.typeset(&req.old.body, stop)?
            };
            ensure!(same_paint(&previous, &baseline.prior), "edition changed");
            self.baseline = baseline;
            self.doc = req.doc.clone();
        }
        Ok(())
    }

    fn typeset(&mut self, body: &str, stop: &AtomicBool) -> Result<Vec<u8>> {
        // Use the first page stream only for the exact text that produced it.
        let (number, n) =
            if let Some((_, n)) = self.machine.initial.take().filter(|(old, _)| old == body) {
                (0, n)
            } else {
                self.count += 1;
                (self.count, self.machine.run(body, self.count, stop)?)
            };
        ensure!(n > self.page);
        let path = self.machine.dir.path().join("worker.pdf");
        let tag = format!("LLPAGE{number}:{}", self.page + 1);
        let tag = if self.machine.xe {
            format!("/{tag} BMC EMC ")
        } else {
            format!("%{tag}\n")
        }
        .into_bytes();
        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(2) && !stop.load(Ordering::Relaxed));
            if let Ok(file) = fs::File::open(&path) {
                return tagged_page(file, &mut self.offset, &tag, stop);
            }
            thread::sleep(Duration::from_millis(3));
        }
    }

    // Finishing the job lets TeX embed glyphs absent from the old edition.
    // Locate the requested physical sheet by the same tag we read when open.
    fn finish(&mut self, stop: &AtomicBool) -> Result<ColorImage> {
        self.machine.close(stop)?;
        let path = self.machine.dir.path().join("worker.pdf");
        let pdf = lopdf::Document::load(&path)?;
        let tag = format!(
            "LLPAGE{}:{}{}",
            self.count,
            self.page + 1,
            if self.machine.xe { " BMC EMC" } else { "\n" }
        );
        self.count = 96;
        let mut sheets: Vec<_> = pdf.page_iter().enumerate().collect();
        while let Some((n, id)) = sheets.pop() {
            let data = pdf.get_page_content(id)?;
            if data.windows(tag.len()).any(|s| s == tag.as_bytes()) {
                return Edition::raster_pdf(&path, n, stop);
            }
        }
        anyhow::bail!("missing page")
    }

    fn replace(
        &mut self,
        req: &Request,
        bytes: &[u8],
        stop: &Arc<AtomicBool>,
    ) -> Result<Placement> {
        let asset = req.old.figure.as_ref().context("figure")?;
        let (_, ext) = asset.split_once('.').context("suffix")?;
        let mut file = tempfile::Builder::new()
            .prefix("LL")
            .suffix(&format!(".{ext}"))
            .tempfile_in(self.machine.dir.path())?;
        let new = file
            .path()
            .file_name()
            .and_then(|s| s.to_str())
            .context("picture")?;
        // A caption or label may itself contain the exact file name.
        let mut body = String::new();
        for line in req.old.body.split_inclusive('\n') {
            if width(line.trim()) == Some(asset.as_str()) {
                body.push_str(&line.replace(asset, new));
            } else {
                body.push_str(line);
            }
        }
        ensure!(body != req.old.body);
        write_layout(&mut file, bytes)?;
        let _path = file.into_temp_path();
        let data = self.typeset(&body, stop)?;
        let need = resources(&data, &self.baseline.font, self.baseline.stride)?;
        let (_, stream, original) = self
            .baseline
            .sheets
            .iter()
            .find(|s| s.0 == self.page)
            .context("page")?;
        ensure!(
            original.len() == 1
                && need.images.len() == 1
                && need.glyphs.is_subset(&self.baseline.glyphs)
        );
        // Only change the one recognized image operand. Preserve the
        // original printer's precision in every text and placement command.
        let operand = |name: &[u8]| -> Result<Vec<u8>> {
            ensure!(name.iter().all(u8::is_ascii_alphanumeric));
            Ok([b"/".as_slice(), name, b" Do"].concat())
        };
        let from = operand(need.images.first().unwrap())?;
        let to = operand(original.first().unwrap())?;
        let mut matches = data
            .windows(from.len())
            .enumerate()
            .filter(|(_, w)| *w == from);
        let (at, _) = matches.next().context("placement")?;
        ensure!(matches.next().is_none());
        let mut data = data;
        data.splice(at..at + from.len(), to);
        self.last_chart = Some(data.clone());
        let view = self.pending.take().filter(|v| v.page == self.page);
        self.pending = View::prepare(self.page, stop.clone()).ok();
        Ok(Placement {
            view,
            data,
            stream: *stream,
        })
    }

    fn picture(
        &mut self,
        body: &str,
        stop: &Arc<AtomicBool>,
        specimen: Option<&Specimen>,
    ) -> Result<Option<ColorImage>> {
        let data = self.typeset(body, stop)?;
        if self.baseline.sheets.is_empty() {
            return self.finish(stop).map(Some);
        }
        let need = resources(&data, &self.baseline.font, self.baseline.stride)?;
        let (n, stream, mut pdf) = if let Some((n, stream)) = self.baseline.sheet(&need) {
            (n, stream, lopdf::IncrementalDocument::load(&self.doc.pdf)?)
        } else if let Some(extra) = specimen
            && let Ok(stream) = extra.sheet(self, &need)
        {
            (
                self.page,
                stream,
                lopdf::IncrementalDocument::load_from(extra.bytes.as_slice())?,
            )
        } else {
            return self.finish(stop).map(Some);
        };
        pdf.new_document.objects.insert(
            stream,
            lopdf::Stream::new(lopdf::Dictionary::new(), data).into(),
        );
        let mut bytes = Vec::new();
        pdf.save_to(&mut bytes)?;
        let ready = self.pending.take().filter(|v| v.page == n);
        let image = if let Some(view) = ready
            && let Ok(result) = view.draw(&bytes)
        {
            result
        } else {
            ensure!(!stop.load(Ordering::Relaxed));
            let path = self.machine.dir.path().join("page.pdf");
            fs::write(&path, bytes)?;
            Edition::raster_pdf(&path, n, stop)?
        };
        self.pending = View::prepare(n, stop.clone()).ok();
        Ok(Some(image))
    }
}

struct Request {
    doc: Arc<Edition>,
    root: PathBuf,
    main: PathBuf,
    page: usize,
    serial: u64,
    old: Article,
    body: String,
    source: Source,
}

enum Source {
    Text(PathBuf, String),
    Picture(Replacement, mpsc::Sender<Placement>),
}

impl Request {
    // File notifications can arrive after the request. Do not show a
    // speculative sheet across changes to a different input or the image.
    fn current(&self) -> bool {
        let old = &self.doc.inputs;
        let Ok(now) = Inputs::read(&self.root, &self.main) else {
            return false;
        };
        let Source::Text(file, text) = &self.source else {
            return false;
        };
        old.dirs == now.dirs
            && old.same_dependencies(&now)
            && now
                .texts
                .iter()
                .all(|(p, v)| old.texts.get(p) == Some(v) || (p == file && v == text))
    }
}

struct ResultPage {
    serial: u64,
    doc: Arc<Edition>,
    page: usize,
    image: ColorImage,
}

struct Start {
    reading: Option<Arc<AtomicBool>>,
    root: PathBuf,
    main: PathBuf,
    inputs: Inputs,
    old: Article,
}

struct Channel {
    edits: mpsc::Sender<Request>,
    pages: mpsc::Receiver<ResultPage>,
}
impl Channel {
    fn open(ctx: egui::Context, stop: Arc<AtomicBool>, start: Option<Start>) -> Self {
        let (edits, queue) = mpsc::channel::<Request>();
        let (out, pages) = mpsc::channel();
        thread::spawn(move || {
            let start = start.map(Arc::new);
            let (tx, rx) = mpsc::channel();
            if let Some(s) = start.clone().filter(|s| s.reading.is_some()) {
                let flag = stop.clone();
                thread::spawn(move || {
                    if let Ok(specimen) = Specimen::prepare(&s, &flag) {
                        let _ = tx.send(specimen);
                    }
                });
            }
            let mut specimen = None;
            let mut reading = start.as_ref().and_then(|s| s.reading.clone());
            let mut standby = start.and_then(|s| {
                let engine =
                    Machine::open(&s.root, &s.main, &s.inputs, &s.old, &stop, None).ok()?;
                Some((s.inputs.clone(), engine))
            });
            let mut active: Option<Press> = None;
            loop {
                let burst = active.as_ref().is_some_and(|s| s.pending.is_some());
                let first =
                    match queue.recv_timeout(Duration::from_secs(if burst { 1 } else { 30 })) {
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if burst {
                                active.as_mut().unwrap().pending = None;
                                continue;
                            }
                            // Keep one ready engine while reading. Once the user
                            // edits, release a second idle worker as usual.
                            if reading.as_ref().is_some_and(|v| v.load(Ordering::Relaxed)) {
                                continue;
                            }
                            active = None;
                            standby = None;
                            continue;
                        }
                        Ok(r) => r,
                    };
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                reading = None;
                let req = queue.try_iter().last().unwrap_or(first);
                let result = (|| -> Result<Option<ColorImage>> {
                    if !active.as_ref().is_some_and(|s| s.compatible(&req)) {
                        active = None;
                        let ready = standby
                            .take()
                            .and_then(|(inputs, m)| Press::matches(&inputs, &req).then_some(m));
                        active = Some(Press::open(&req, ready, &stop)?);
                    }
                    let press = active.as_mut().unwrap();
                    press.rebase(&req, &stop)?;
                    if let Source::Picture(change, tx) = &req.source {
                        let placement = press.replace(&req, &change.after, &stop)?;
                        let _ = tx.send(placement);
                        return Ok(None);
                    }
                    if let Ok(done) = rx.try_recv() {
                        specimen = Some(done);
                    }
                    press.picture(&req.body, &stop, specimen.as_ref())
                })();
                match result {
                    Ok(Some(image)) => {
                        if !req.current() {
                            continue;
                        }
                        if out
                            .send(ResultPage {
                                image,
                                doc: req.doc.clone(),
                                serial: req.serial,
                                page: req.page,
                            })
                            .is_err()
                        {
                            return;
                        }
                        ctx.request_repaint();
                        if active.as_ref().is_some_and(|press| press.count >= 96)
                            && !stop.load(Ordering::Relaxed)
                        {
                            active = None;
                            standby = Machine::open(
                                &req.root,
                                &req.main,
                                &req.doc.inputs,
                                &req.old,
                                &stop,
                                None,
                            )
                            .ok()
                            .map(|m| ((*req.doc.inputs).clone(), m));
                        }
                    }
                    Ok(None) => (),
                    Err(_err) => {
                        #[cfg(test)]
                        eprintln!("article guard: {_err:#}");
                        active = None;
                    }
                }
            }
        });
        Self { edits, pages }
    }
}

#[derive(Default)]
pub(super) struct Trial {
    last: u64,
    worker: Option<Channel>,
}

fn eligible(inputs: &Inputs) -> bool {
    inputs.texts.keys().all(|p| crate::project::is_tex(p))
}

impl Trial {
    pub(super) fn warm(
        inputs: &Inputs,
        root: &Path,
        main: &Path,
        ctx: &egui::Context,
        stop: &Arc<AtomicBool>,
    ) -> Option<(Self, Option<Arc<AtomicBool>>)> {
        if !eligible(inputs) {
            return None;
        }
        let old = article(inputs, main, None)?;
        let reading = (!old.header.contains(r"\usepackage{pgfplots}"))
            .then(|| Arc::new(AtomicBool::new(true)));
        let start = Start {
            reading: reading.clone(),
            root: root.into(),
            main: main.into(),
            inputs: inputs.clone(),
            old,
        };
        Some((
            Self {
                last: 0,
                worker: Some(Channel::open(ctx.clone(), stop.clone(), Some(start))),
            },
            reading,
        ))
    }
}

fn pair(main: &Path, doc: &Edition, edit: (&Path, &str)) -> Option<(Article, String)> {
    let inputs = &doc.inputs;
    if !eligible(inputs)
        || !inputs.texts.contains_key(edit.0)
        || Edition::check_pdf_memory(&doc.pdf).is_err()
    {
        return None;
    }
    if main == edit.0 && engine(&inputs.texts[main]) != engine(edit.1) {
        return None;
    }
    let old = article(inputs, main, None)?;
    let new = article(inputs, main, Some(edit))?;
    if old.header != new.header || old.figure != new.figure || old.body == new.body {
        return None;
    }
    Some((old, new.body))
}

impl super::super::Live {
    pub(crate) fn reflow(
        &self,
        doc: &Arc<Edition>,
        page: usize,
        root: &Path,
        main: &Path,
        after: &Arc<Inputs>,
    ) -> Option<impl FnMut(&Replacement) -> Option<Placement> + use<>> {
        let channel = self.resident.trial.worker.as_ref()?.edits.clone();
        if !eligible(&doc.inputs) {
            return None;
        }
        let old = article(&doc.inputs, main, None)?;
        let changed = after.replaced_picture(&doc.inputs)?;
        if Some(changed) != old.figure.as_deref().map(Path::new) {
            return None;
        }
        let (root, main, doc) = (root.to_owned(), main.to_owned(), doc.clone());
        Some(move |change: &Replacement| {
            let (reply, rx) = mpsc::channel();
            channel
                .send(Request {
                    doc: doc.clone(),
                    root: root.clone(),
                    main: main.clone(),
                    page,
                    serial: 0,
                    old: old.clone(),
                    body: String::new(),
                    source: Source::Picture(change.clone(), reply),
                })
                .ok()?;
            rx.recv().ok()
        })
    }

    pub(crate) fn has_page_worker(&self) -> bool {
        self.resident.trial.worker.is_some()
    }

    pub fn can_repage(&self, main: &Path, doc: &Edition, edit: (&Path, &str)) -> bool {
        pair(main, doc, edit).is_some()
    }

    pub fn article(
        &mut self,
        ctx: &egui::Context,
        root: &Path,
        main: &Path,
        doc: &Arc<Edition>,
        page: usize,
        edit: (&Path, &str),
    ) -> Option<ColorImage> {
        let worker = &mut self.resident;
        let trial = &mut worker.trial;
        if trial.last != self.serial {
            trial.last = self.serial;
            let (old, body) = pair(main, doc, edit)?;
            let channel = trial
                .worker
                .get_or_insert_with(|| Channel::open(ctx.clone(), worker.cancel.clone(), None));
            channel
                .edits
                .send(Request {
                    doc: doc.clone(),
                    root: root.into(),
                    main: main.into(),
                    page,
                    serial: self.serial,
                    old,
                    body,
                    source: Source::Text(edit.0.to_owned(), edit.1.to_owned()),
                })
                .ok()?;
        }
        let candidate = trial.worker.as_ref()?.pages.try_iter().last()?;
        (candidate.serial == self.serial
            && candidate.page == page
            && Arc::ptr_eq(&candidate.doc, doc))
        .then_some(candidate.image)
    }
}
