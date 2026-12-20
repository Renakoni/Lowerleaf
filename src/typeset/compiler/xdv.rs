//! Preview one page of the completed XDV. The converter still
//! sees every page, including colours and specials set on other pages.
use super::*;
use std::io::{Seek, Write};

fn number(bytes: &[u8], at: usize, len: usize) -> Option<usize> {
    Some(
        bytes
            .get(at..at + len)?
            .iter()
            .fold(0, |n, b| (n << 8) | usize::from(*b)),
    )
}

// Only omit anonymous drawings. A named resource or a Form may later be
// painted on a different page. Leave unknown special protocols to the full run.
fn drawing(payload: &[u8]) -> Option<bool> {
    let s = payload.trim_ascii();
    if s.starts_with(b"PSfile=\"") || s.starts_with(b"pdf:image bbox ") {
        return (!s.contains(&b'@')).then_some(true);
    }
    // A PDF dictionary can follow a command without whitespace.
    let name = s.split(|b| b.is_ascii_whitespace() || *b == b'<').next()?;
    match name {
        b"color" | b"background" | b"pdf:pagesize" | b"pdf:docinfo" | b"pdf:dest"
        | b"pdf:majorversion" | b"pdf:minorversion" | b"dvipdfmx:config" | b"pdf:outline"
        | b"pdf:docview" | b"pdf:bann" | b"pdf:eann" => Some(false),
        _ => None,
    }
}

// Return the first page whose drawings were omitted. The opening can be
// scrolled up to that boundary without showing a hole in a figure.
fn omit(bytes: &mut [u8], target: usize) -> Option<usize> {
    scan(bytes, Some(target), |_, _| {})
}

// A converter reading stdin looks one opcode beyond EOP. Seeing the
// following BOP also confirms that this page was completely written.
pub(super) fn prefix(bytes: &mut [u8]) -> Option<(usize, usize)> {
    // A single page has no following BOP. After the DVI trailer padding
    // appears, let the native converter handle unfamiliar specials too.
    let mut end = bytes.ends_with(&[223; 4]).then_some((1, bytes.len()));
    scan(bytes, None, |pages, at| {
        if pages > 0 {
            end = Some((pages, at));
        }
    });
    end
}

fn scan(
    bytes: &mut [u8],
    target: Option<usize>,
    mut boundary: impl FnMut(usize, usize),
) -> Option<usize> {
    if !bytes.starts_with(&[247, 7]) {
        return None;
    }
    let mut pos = 15 + usize::from(*bytes.get(14)?);
    let mut page = 0;
    let mut inside = false;
    let mut previous = u32::MAX as usize;
    let mut first = None;
    loop {
        let start = pos;
        let op = usize::from(*bytes.get(pos)?);
        pos += 1;
        pos += match op {
            0..=127 | 138 | 141 | 142 | 147 | 152 | 161 | 166 | 171..=234 | 250 | 251 => 0,
            128..=131 => op - 127,
            132 | 137 => 8,
            133..=136 => op - 132,
            139 if !inside && number(bytes, pos + 40, 4)? == previous => {
                boundary(page, pos);
                previous = start;
                inside = true;
                44
            }
            140 if inside => {
                inside = false;
                page += 1;
                0
            }
            143..=156 => (op - 143) % 5 + 1,
            157..=170 => (op - 157) % 5 + 1,
            235..=238 => op - 234,
            239..=242 if inside => {
                let size = op - 238;
                let len = number(bytes, pos, size)?;
                let end = (pos + size).checked_add(len)?;
                if drawing(bytes.get(pos + size..end)?)? && target.is_some_and(|p| p != page) {
                    // DVI NOP, including the opcode and length field.
                    // All page offsets and back pointers remain intact.
                    bytes[start..end].fill(138);
                    first.get_or_insert(page);
                }
                size + len
            }
            243..=246 => {
                let header = op - 242 + 12;
                header + 2 + number(bytes, pos + header, 1)? + number(bytes, pos + header + 1, 1)?
            }
            248 if !inside
                && target.is_some_and(|p| p < page)
                && number(bytes, pos, 4)? == previous
                && number(bytes, pos + 26, 2)? == page =>
            {
                return first;
            }
            252 => {
                let flags = number(bytes, pos + 8, 2)?;
                if flags & !0x7300 != 0 {
                    return None;
                }
                15 + number(bytes, pos + 10, 1)? + 4 * (flags & 0x7200).count_ones() as usize
            }
            253 | 254 => {
                let text = if op == 254 {
                    2 + 2 * number(bytes, pos, 2)?
                } else {
                    0
                };
                text + 6 + 10 * number(bytes, pos + text + 4, 2)?
            }
            _ => return None,
        };
    }
}

// A page edit can overlap converter startup with XeLaTeX. The pipe stays
// empty until the compiler requests conversion of the final XDV.
pub(super) struct Waiting {
    input: std::io::PipeWriter,
    page: std::sync::mpsc::Receiver<Cover>,
}

impl Waiting {
    pub(super) fn start(root: PathBuf, page: usize, stop: Arc<AtomicBool>) -> Option<Self> {
        let (reader, input) = std::io::pipe().ok()?;
        let page = render_async(move || convert(reader.into(), &root, page, 0, &stop));
        Some(Self { input, page })
    }
}

pub(super) fn preview(
    src: &Path,
    root: &Path,
    page: usize,
    stop: &AtomicBool,
    waiting: Option<Waiting>,
) -> Result<Cover> {
    let mut bytes = fs::read(src)?;
    let limit = omit(&mut bytes, page).context("no off-page XDV shortcut")?;
    if let Some(mut ready) = waiting
        && ready.input.write_all(&bytes).is_ok()
    {
        drop(ready.input);
        drop(bytes);
        return ready.page.recv().context("XDV preview unavailable");
    }
    let mut data = tempfile::tempfile()?;
    data.write_all(&bytes)?;
    data.rewind()?;
    drop(bytes);
    convert(data.into(), root, page, limit, stop)
}

fn convert(
    data: std::process::Stdio,
    root: &Path,
    page: usize,
    limit: usize,
    stop: &AtomicBool,
) -> Result<Cover> {
    let dir = tempdir()?;
    let pdf = dir.path().join("cover.pdf");
    // Two converters in the same project would otherwise share temporary
    // EPS output names, even with the driver's image cache disabled.
    let mut cmd = crate::typeset::texlive::xdv_preview();
    cmd.current_dir(root)
        .env("TMPDIR", dir.path())
        .args(["-E", "-o"])
        .arg(&pdf);
    crate::typeset::process::drain(cmd, data, stop, 40)?;
    let first = Edition::preview_page(&pdf, page, stop)?;
    let next = if page == 0 {
        prefix_reader(dir.into(), limit)
    } else {
        None
    };
    Ok(Cover {
        page: first,
        read: next,
        proof_key: None,
        index: None,
    })
}

#[test]
fn waiting_converter_reads_the_completed_xdv() -> Result<()> {
    use crate::typeset::process::drain;
    let dir = tempdir()?;
    let root = dir.path();
    image::RgbImage::from_pixel(80, 30, image::Rgb([40, 180, 120])).save(root.join("plot.png"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let waiting = Waiting::start(root.to_owned(), 1, stop.clone()).context("pipe")?;
    fs::write(
        root.join("paper.tex"),
        r"\documentclass{article}
\usepackage{graphicx}
\begin{document}
First \includegraphics{plot.png}
\newpage
Second \includegraphics{plot.png}
\end{document}",
    )?;
    let mut tex = command("xelatex");
    tex.current_dir(root)
        .args(["-no-shell-escape", "-halt-on-error", "-no-pdf", "paper.tex"]);
    drain(tex, std::process::Stdio::null(), &stop, 40)?;
    let mut driver = command("xdvipdfmx");
    driver
        .current_dir(root)
        .args(["-E", "-o", "full.pdf", "paper.xdv"]);
    drain(driver, std::process::Stdio::null(), &stop, 40)?;
    let expected = Edition::preview_page(&root.join("full.pdf"), 1, &stop)?;
    let preview = preview(&root.join("paper.xdv"), root, 1, &stop, Some(waiting))?;
    assert!(preview.page == expected && preview.read.is_none() && preview.proof_key.is_none());
    Ok(())
}

#[test]
fn preserve_target_and_cross_page_state() {
    assert_eq!(drawing(b"pdf:bann<</Type /Annot>>"), Some(false));
    assert_eq!(drawing(b"pdf:image @name bbox 0 0 1 1 (icon.png)"), None);
    let mut data = vec![247, 7];
    data.resize(15, 0);
    let mut last = u32::MAX;
    let mut images = Vec::new();
    for arg in [
        &b"PSfile=\"a.eps\" urx=40"[..],
        b"pdf:image bbox 0 0 10 20 (b.png)",
    ] {
        let start = data.len();
        data.push(139);
        data.extend([0; 40]);
        data.extend(last.to_be_bytes());
        last = start as u32;
        data.extend([239, 9]);
        data.extend(b"color pop");
        // A glyph run may contain bytes that look like DVI commands.
        data.extend([254, 0, 1, 239, 42, 0, 0, 0, 0, 0, 1]);
        data.extend([139; 10]);
        let image = data.len();
        data.extend([239, arg.len() as u8]);
        data.extend(arg);
        images.push(image..data.len());
        data.push(140);
    }
    data.push(248);
    data.extend(last.to_be_bytes());
    data.extend([0; 22]);
    data.extend([0, 2]);
    let before = data.clone();
    assert_eq!(prefix(&mut data[..last as usize]), None);
    assert_eq!(prefix(&mut data), Some((1, last as usize + 1)));
    assert_eq!(data, before);
    for page in 0..2 {
        let mut sample = data.clone();
        let mut expected = data.clone();
        expected[images[1 - page].clone()].fill(138);
        assert_eq!(omit(&mut sample, page), Some(1 - page));
        assert_eq!(sample, expected);
    }
    assert_eq!(omit(&mut data.clone(), 2), None);
    for len in 0..data.len() {
        assert_eq!(omit(&mut data[..len].to_vec(), 1), None);
    }
    let i = images[0].start + 2;
    data[i..i + 9].copy_from_slice(b"pdf:bxobj");
    assert_eq!(omit(&mut data, 1), None);
}
