use super::{ColorImage, Edition, Page, Paint, ppm_parts};
use crate::{platform::command, typeset::texlive};
use anyhow::Result;
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::io::OwnedHandle,
    process::{Child, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::Duration,
};

// One sequential reader per worker. Pin the private PDF until its process
// closes, even if a new edition arrives while a page is in flight.
pub(crate) struct PageReader {
    child: Child,
    _job: Option<OwnedHandle>,
    dir: Arc<tempfile::TempDir>,
    pages: mpsc::Receiver<(ColorImage, Option<Paint>)>,
}

impl PageReader {
    fn start(
        dir: Arc<tempfile::TempDir>,
        pdf: &std::path::Path,
        mut words: Option<mpsc::Sender<(usize, Page)>>,
    ) -> Option<Self> {
        let mut renderer = texlive::rasterizer()?;
        renderer.env_remove("LOWERLEAF_FIRST_WORDS");
        if words.is_some() {
            renderer.env("LOWERLEAF_FIRST_WORDS", "1");
        }
        let mut child = renderer
            .env("LOWERLEAF_PAGE_INK", "2")
            .arg("-lowerleaf-samples")
            .arg(pdf)
            .args(["-lowerleaf-pages", "-scale-to"])
            .arg(Edition::RASTER_EDGE.to_string())
            .arg(pdf)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let job = crate::platform::windows::job(&child).ok();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let (send, pages) = mpsc::sync_channel(0);
        thread::spawn(move || {
            let mut rgb = Vec::new();
            while let Ok(image) = frame(&mut output, &mut rgb, words.take()) {
                if send.send(image).is_err() {
                    break;
                }
            }
        });
        Some(Self {
            child,
            _job: job,
            dir,
            pages,
        })
    }

    // Start drawing from the immutable proof while its text and SyncTeX
    // are indexed. Only the requested page can collect this response.
    pub(super) fn opening(
        dir: Arc<tempfile::TempDir>,
        pdf: std::path::PathBuf,
        page: usize,
    ) -> (super::Opening, super::PageWords) {
        let (tx, words) = mpsc::channel();
        let job = thread::spawn(move || {
            let mut reader = Self::start(dir, &pdf, Some(tx))?;
            reader.send(page).ok()?;
            Some(reader)
        });
        ((page, job), (page, words))
    }

    fn send(&mut self, page: usize) -> Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{}", page + 1)?;
        Ok(())
    }

    fn receive(&mut self, doc: &Edition, page: usize) -> Result<ColorImage> {
        let (image, paint) = self.pages.recv_timeout(Duration::from_secs(40))?;
        if let Some(mut paint) = paint {
            doc.pages[page].paint.get_or_init(|| {
                if doc.driver == "-xelatex" {
                    paint.lines =
                        super::super::xdv::Lines::read(&doc.pdf, page).unwrap_or_default();
                }
                paint
            });
        }
        Ok(image)
    }

    pub(crate) fn draw(
        slot: &mut Option<Self>,
        doc: &Arc<Edition>,
        page: usize,
    ) -> Result<ColorImage> {
        let mut sent = false;
        if let Some((_, job)) = doc
            .opening
            .lock()
            .unwrap()
            .take()
            .filter(|(n, _)| *n == page)
        {
            *slot = job.join().ok().flatten();
            sent = true;
        } else if !slot.as_ref().is_some_and(|r| Arc::ptr_eq(&r.dir, &doc.dir)) {
            *slot = Self::start(doc.dir.clone(), &doc.pdf, None);
        }
        if let Some(reader) = slot {
            if (sent || reader.send(page).is_ok())
                && let Ok(image) = reader.receive(doc, page)
            {
                return Ok(image);
            }
            // A JPEG/JPX page closes the stream. Restart on the next page.
            *slot = None;
        }
        Edition::raster_command(
            command("pdftoppm"),
            &doc.pdf,
            page,
            &AtomicBool::new(false),
            None,
        )
    }
}

impl Drop for PageReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn points<const N: usize>(input: &mut impl BufRead, count: u16) -> Result<Vec<[f32; N]>> {
    let mut points = vec![[0.; N]; count as usize];
    for v in points.iter_mut().flatten() {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes)?;
        *v = f32::from_le_bytes(bytes);
    }
    Ok(points)
}

fn frame(
    input: &mut impl BufRead,
    rgb: &mut Vec<u8>,
    words: Option<mpsc::Sender<(usize, Page)>>,
) -> Result<(ColorImage, Option<Paint>)> {
    let mut header = Vec::new();
    input.read_until(b'\n', &mut header)?;
    if let Some(tx) = words
        && header == b"LP1\n"
    {
        let mut count = [0; 4];
        input.read_exact(&mut count)?;
        let mut pages = super::mapping::word_map(&mut *input)?;
        anyhow::ensure!(pages.len() == 1, "预览文字页数不匹配");
        let _ = tx.send((u32::from_le_bytes(count) as usize, pages.pop().unwrap()));
        header.clear();
        input.read_until(b'\n', &mut header)?;
    }
    // Older renderers and complex pages start directly with the PPM.
    let paint = if header == b"LL1\n" || header == b"LL2\n" {
        let mut counts = [0; 6];
        let bytes = if header == b"LL2\n" { 6 } else { 4 };
        input.read_exact(&mut counts[..bytes])?;
        let glyphs = points(input, u16::from_le_bytes([counts[0], counts[1]]))?;
        let rules = points(input, u16::from_le_bytes([counts[2], counts[3]]))?;
        let blocked = points(input, u16::from_le_bytes([counts[4], counts[5]]))?;
        header.clear();
        input.read_until(b'\n', &mut header)?;
        Some(Paint::streamed(glyphs, rules, blocked))
    } else {
        None
    };
    for _ in 0..2 {
        input.read_until(b'\n', &mut header)?;
    }
    let ([w, h], _) = ppm_parts(&header, Edition::RASTER_EDGE + 1)?;
    rgb.resize(w * h * 3, 0);
    input.read_exact(rgb)?;
    Ok((ColorImage::from_rgb([w, h], rgb), paint))
}

#[test]
fn changing_pages_during_indexing_does_not_swap_frames() -> Result<()> {
    use crate::{project::Inputs, typeset::compiler::Compiler};
    let dir = tempfile::tempdir()?;
    let main = std::path::Path::new("main.tex");
    std::fs::write(
        dir.path().join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}First\newpage Second\end{document}",
    )?;
    let inputs = Arc::new(Inputs::read(dir.path(), main)?);
    let stop = AtomicBool::new(false);
    let doc = Arc::new(Compiler::new()?.compile(dir.path(), main, inputs, &stop)?);
    let mut slot = None;
    for page in [0, 1] {
        let (opening, (_, words)) = PageReader::opening(doc.dir.clone(), doc.pdf.clone(), 1);
        *doc.opening.lock().unwrap() = Some(opening);
        assert!(PageReader::draw(&mut slot, &doc, page)? == doc.raster(page, &stop)?);
        if let Ok((sheets, second)) = words.try_recv() {
            assert_eq!(sheets, 2);
            assert_eq!(second.words[0].text, "Second");
            assert_eq!(second.words[0].bounds, doc.pages[1].words[0].bounds);
        }
        assert!(doc.opening.lock().unwrap().is_none());
    }
    Ok(())
}

#[test]
fn opening_word_map_leaves_the_raster_frame_intact() -> Result<()> {
    let mut stream = b"LP1\n\x03\0\0\0\x01\0\0\0".to_vec();
    stream.extend(595f32.to_le_bytes());
    stream.extend(842f32.to_le_bytes());
    stream.extend(b"\0\0\0\0P6\n1 1\n255\nabc");
    let (tx, rx) = mpsc::channel();
    let (frame, _) = frame(&mut stream.as_slice(), &mut Vec::new(), Some(tx))?;
    let (sheets, page) = rx.try_recv()?;
    assert_eq!(sheets, 3);
    assert_eq!(page.size, [595., 842.]);
    assert!(page.words.is_empty());
    assert_eq!(frame[(0, 0)].r(), b'a');
    Ok(())
}

#[test]
fn adjacent_frames_do_not_consume_another_header() {
    let mut input = &b"P6\n1 1\n255\n\n\t P6\n2 1\n255\nabcdefP6\n1 1\n255\nab"[..];
    let mut rgb = Vec::new();
    assert_eq!(
        frame(&mut input, &mut rgb, None).unwrap().0[(0, 0)].to_array(),
        [10, 9, 32, 255]
    );
    assert_eq!(
        frame(&mut input, &mut rgb, None).unwrap().0[(1, 0)].to_array(),
        [100, 101, 102, 255]
    );
    assert!(frame(&mut input, &mut rgb, None).is_err());
}

#[test]
fn text_and_complex_pages_can_share_the_stream() {
    let mut stream = b"LL1\n\x01\0\x01\0".to_vec();
    for v in [11.5f32, 12., 1., 5., 8., 5.5] {
        stream.extend(v.to_le_bytes());
    }
    stream.extend(b"P6\n1 1\n255\nabcLL2\n\0\0\0\0\x01\0");
    for v in [1.0f32, 2., 10., 12.] {
        stream.extend(v.to_le_bytes());
    }
    stream.extend(b"P6\n1 1\n255\nxyzP6\n1 1\n255\ndef");
    let mut input = stream.as_slice();
    let mut rgb = Vec::new();
    let (image, paint) = frame(&mut input, &mut rgb, None).unwrap();
    let paint = paint.unwrap();
    assert_eq!(image[(0, 0)].r(), b'a');
    assert_eq!(paint.first(), Some([11.5, 12.]));
    assert_eq!(
        paint.rules_in([0., 0., 20., 20.]).next(),
        Some([1., 5., 8., 5.5])
    );
    let (image, paint) = frame(&mut input, &mut rgb, None).unwrap();
    assert_eq!(image[(0, 0)].r(), b'x');
    let paint = paint.unwrap();
    assert!(!paint.allows([0., 1., 2., 5.]));
    assert!(paint.allows([0., 12., 20., 20.]));
    let (image, paint) = frame(&mut input, &mut rgb, None).unwrap();
    assert_eq!(image[(0, 0)].r(), b'd');
    assert!(paint.is_none());
}
