pub(crate) mod caption;
pub(crate) mod digits;
pub(crate) mod han;
mod labels;
#[cfg(test)]
#[path = "../../../research/bench/maps.rs"]
mod maps;
mod reuse;
mod review;
pub(crate) mod standby;
mod synctex;
use super::{
    mapping::{self, Page},
    paint::Paint,
    process::{capture, stream},
};
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result};
pub use review::ReviewMark;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool, mpsc},
    thread,
};
pub use synctex::Hit;
pub(in crate::typeset) use synctex::LineContext;
use synctex::{SyncIndex, sync_index};
use tempfile::{TempDir, tempdir};

use eframe::egui::ColorImage;
// Keep one pipe for an immediately following edit. Each view still uses a
// fresh renderer and the same native rasterizer as the full-page proof.
pub(super) struct View {
    pub(super) page: usize,
    pipe: std::io::PipeWriter,
    result: mpsc::Receiver<Result<ColorImage>>,
}

impl View {
    pub(super) fn prepare(page: usize, stop: Arc<AtomicBool>) -> Result<Self> {
        let (input, pipe) = std::io::pipe()?;
        let (tx, result) = mpsc::channel();
        thread::spawn(move || {
            let mut cmd = command("pdftoppm");
            let n = (page + 1).to_string();
            cmd.args(["-f", &n, "-l", &n, "-scale-to"])
                .arg(Edition::RASTER_EDGE.to_string())
                .args(["-singlefile", "-"]);
            let data = capture(cmd, input.into(), &stop, 12, 10 * 1024 * 1024);
            let _ = tx.send(data.and_then(|d| ppm(&d)));
        });
        Ok(Self { page, pipe, result })
    }

    pub(super) fn draw(mut self, bytes: &[u8]) -> Result<ColorImage> {
        self.pipe.write_all(bytes)?;
        drop(self.pipe);
        self.result.recv()?
    }
}

// A return to the same source can settle at another page count when
// TeX reads different page references. Compare the private auxiliary
// outputs as well. Skip history if the state is too large or unsupported.
type Auxiliary = std::collections::BTreeMap<String, Vec<u8>>;
fn auxiliary_state(pdf: &Path) -> Option<Auxiliary> {
    use std::io::Read;
    let dir = pdf.parent()?;
    if dir.file_name()? != ".lowerleaf" {
        return None;
    }
    let mut left = 4 * 1024 * 1024usize;
    let mut files = std::collections::BTreeMap::new();
    for file in fs::read_dir(dir).ok()? {
        let file = file.ok()?;
        if files.len() >= 128 || !file.file_type().ok()?.is_file() {
            return None;
        }
        let path = file.path();
        if ["pdf", "xdv", "synctex", "fls", "fdb_latexmk", "log", "blg"]
            .iter()
            .any(|ext| path == pdf.with_extension(ext))
        {
            continue;
        }
        let mut bytes = Vec::new();
        fs::File::open(&path)
            .ok()?
            .take((left + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        left = left.checked_sub(bytes.len())?;
        files.insert(file.file_name().into_string().ok()?, bytes);
    }
    if !files.contains_key(pdf.with_extension("aux").file_name()?.to_str()?) {
        return None;
    }
    Some(files)
}

pub struct Edition {
    pub(super) converted: Vec<(PathBuf, Arc<TempDir>)>,
    type_one: Vec<PathBuf>,
    pub(super) roman_fonts: (bool, bool),
    recorded_png: Vec<PathBuf>,
    pub(crate) auxiliary: Option<Auxiliary>,
    labels: labels::Labels,
    pub review_marks: Vec<ReviewMark>,
    pub original: Option<Arc<Edition>>,
    review_textures: Mutex<HashMap<usize, Option<eframe::egui::TextureHandle>>>,
    pub inputs: Arc<Inputs>,
    pub(crate) driver: &'static str,
    pub(crate) reads_file_details: bool,
    pub pages: Vec<Page>,
    word_counts: OnceLock<(usize, usize)>,
    checked_stream: Mutex<Option<(usize, [u8; 32])>>,
    pub pdf: PathBuf,
    dir: TempDir,
    sync: SyncIndex,
}

impl Edition {
    pub const RASTER_EDGE: usize = 1700;

    // The class or a package can select Latin Modern without mentioning
    // it in the main file. XeTeX records font metrics before conversion,
    // so the final Type 1 programs need not appear in its recorder.
    fn roman_fonts(driver: &str, files: &str, type_one: &[PathBuf]) -> (bool, bool) {
        let (mut lm, mut other) = (false, false);
        if driver == "-pdf" {
            for file in type_one {
                let Some(stem) = file.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                match stem.trim_end_matches(|c: char| c.is_ascii_digit()) {
                    "lmr" => lm = true,
                    "cmr" | "sfrm" => other = true,
                    _ => {}
                }
            }
        } else if files.contains("t1lmr.fd") {
            for file in files.lines().filter_map(|s| s.strip_prefix("INPUT ")) {
                let Some(name) = Path::new(file).file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Some(metric) = name.strip_suffix(".tfm") {
                    match metric.trim_end_matches(|c: char| c.is_ascii_digit()) {
                        "ec-lmr" => lm = true,
                        "ecrm" => other = true,
                        _ => {}
                    }
                }
                // A T1 face and an explicit Unicode face may both occur.
                other |= name == "fontspec.sty";
            }
            other &= lm;
        }
        (lm, other)
    }

    pub(super) fn read(
        pdf_file: &Path,
        sync_file: &Path,
        mirror: &Path,
        driver: &'static str,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let dir = tempdir()?;
        let pdf = dir.path().join("proof.pdf");
        fs::copy(pdf_file, &pdf).context("无法读取排版生成的 PDF")?;
        let (sync, sheets) = sync_index(
            sync_file,
            &dir.path().join("proof.synctex"),
            mirror,
            &inputs,
        )
        .context("PDF 已生成，无法建立 SyncTeX 源码索引")?;
        let prior = previous.map(|doc| (doc.pdf.as_path(), doc.pages.as_slice()));
        #[cfg(test)]
        let started = std::time::Instant::now();
        let pages =
            read_pages(&pdf, sheets, stop, prior).context("PDF 已生成，无法提取文字坐标")?;
        #[cfg(test)]
        eprintln!("Lowerleaf word map {} us", started.elapsed().as_micros());
        let path = pdf_file.with_extension("fls");
        let files = if path.metadata().is_ok_and(|m| m.len() <= 2 * 1024 * 1024) {
            fs::read_to_string(path).unwrap_or_default()
        } else {
            String::new()
        };
        let type_one = digits::sources(&files);
        Ok(Self {
            auxiliary: auxiliary_state(pdf_file),
            converted: Vec::new(),
            roman_fonts: Self::roman_fonts(driver, &files, &type_one),
            type_one,
            recorded_png: standby::recorded_png(&files, driver, &inputs),
            labels: labels::Labels::read(&pdf_file.with_extension("aux")),
            review_marks: Vec::new(),
            review_textures: Default::default(),
            original: None,
            word_counts: OnceLock::new(),
            checked_stream: Mutex::default(),
            pages,
            driver,
            reads_file_details: inputs.reads_file_details(),
            inputs,
            pdf,
            dir,
            sync,
        })
    }

    pub fn word_counts(&self) -> (usize, usize) {
        *self.word_counts.get_or_init(|| {
            let mut han = 0;
            let mut words = 0;
            for w in self.pages.iter().flat_map(|p| p.words.iter()) {
                let mut word = false;
                for c in w.text.chars() {
                    if matches!(c,'\u{3400}'..='\u{9fff}'|'\u{f900}'..='\u{faff}'|'\u{20000}'..='\u{323af}')
                    {
                        han += 1;
                        word = false;
                    } else if c.is_alphanumeric() {
                        if !word {
                            words += 1;
                        }
                        word = true;
                    } else if c != '\'' && c != '-' {
                        word = false;
                    }
                }
            }
            (words, han)
        })
    }

    pub fn inspect_paint(&self, page: usize) {
        let p = &self.pages[page];
        p.paint.get_or_init(|| {
            let caption = p
                .words
                .windows(2)
                .any(|w| super::live::caption_label(&w[0], &w[1]));
            let read = || Paint::read(&self.pdf, page, p.size, caption);
            if self.driver == "-xelatex" {
                // Prepare the text movement history alongside SVG extraction, never on a keystroke.
                std::thread::scope(|scope| {
                    let lines = scope.spawn(|| super::xdv::Lines::read(&self.pdf, page));
                    let mut paint = read();
                    paint.lines = lines.join().ok().flatten().unwrap_or_default();
                    paint
                })
            } else {
                read()
            }
        });
    }

    pub fn raster(&self, page: usize, stop: &AtomicBool) -> Result<eframe::egui::ColorImage> {
        Self::raster_pdf(&self.pdf, page, stop)
    }
    pub(super) fn raster_pdf(
        pdf: &Path,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<eframe::egui::ColorImage> {
        Self::raster_area(pdf, page, stop, None)
    }

    pub(super) fn raster_area(
        pdf: &Path,
        page: usize,
        stop: &AtomicBool,
        area: Option<[usize; 4]>,
    ) -> Result<eframe::egui::ColorImage> {
        let mut cmd = command("pdftoppm");
        let n = (page + 1).to_string();
        cmd.args(["-f", &n, "-l", &n, "-scale-to"])
            .arg(Self::RASTER_EDGE.to_string())
            .arg("-singlefile");
        if let Some(area) = area {
            for (flag, n) in ["-x", "-y", "-W", "-H"].into_iter().zip(area) {
                cmd.arg(flag).arg(n.to_string());
            }
        }
        cmd.arg(pdf);
        ppm(&capture(
            cmd,
            std::process::Stdio::null(),
            stop,
            40,
            10 * 1024 * 1024,
        )?)
    }

    pub(super) fn cover(pdf: &Path, stop: &AtomicBool) -> Result<super::compiler::Cover> {
        std::thread::scope(|scope| {
            let image = scope.spawn(|| Self::raster_pdf(pdf, 0, stop));
            let pages = page_range(pdf, 1, Some(1), stop)?;
            let size = pages.first().context("缺少首页尺寸")?.size;
            anyhow::ensure!(size.into_iter().all(|v| v.is_finite() && v > 0.));
            Ok((image.join().ok().context("无法绘制首页")??, size))
        })
    }
}

fn page_range(
    pdf: &Path,
    first: usize,
    last: Option<usize>,
    stop: &AtomicBool,
) -> Result<Vec<Page>> {
    let mut cmd = command("pdftotext");
    cmd.args(["-enc", "UTF-8", "-bbox-layout", "-f"])
        .arg(first.to_string());
    if let Some(n) = last {
        cmd.arg("-l").arg(n.to_string());
    }
    cmd.arg(pdf).arg("-");
    stream(cmd, stop, 40, mapping::pages)
}

// Sheet count is only a scheduling hint. Read through the actual last PDF
// page and fall back to a single extraction if any range is incomplete.
fn read_pages(
    pdf: &Path,
    sheets: usize,
    stop: &AtomicBool,
    previous: Option<(&Path, &[Page])>,
) -> Result<Vec<Page>> {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let count = (sheets / 24).min(cores.saturating_sub(1)).min(4);
    // Keep adjacent changes in the same Poppler process. If the edit spans
    // too many pieces, use the normal balanced split instead.
    let mut ranges = Vec::new();
    let mut reuse = None;
    if let Some((before, old)) = previous
        && sheets >= 48
        && old.len() == sheets
        && let Ok(changed) = reuse::changed(before, pdf, sheets)
        && changed.len() <= sheets / 4
    {
        ranges.extend(
            changed
                .chunk_by(|a, b| a + 1 == *b)
                .map(|chunk| chunk[0]..chunk[chunk.len() - 1] + 1),
        );
        if ranges.len() <= count.max(1) {
            reuse = Some(old);
        } else {
            ranges.clear();
        }
    }
    if reuse.is_none() && count > 1 {
        ranges.extend((0..count).map(|i| sheets * i / count..sheets * (i + 1) / count));
    }
    if (reuse.is_some() || !ranges.is_empty())
        && let Some(pages) = std::thread::scope(|scope| {
            let jobs = ranges
                .into_iter()
                .map(|range| {
                    let first = range.start + 1;
                    let last = (range.end < sheets).then_some(range.end);
                    let job = scope.spawn(move || page_range(pdf, first, last, stop));
                    (range, job)
                })
                .collect::<Vec<_>>();
            // Only reuse word coordinates, never old hit targets or paint metadata.
            let mut pages = Vec::with_capacity(sheets);
            let fill = |pages: &mut Vec<Page>, end| {
                if let Some(old) = reuse {
                    pages.extend(old[pages.len()..end].iter().map(|p| Page {
                        size: p.size,
                        words: p.words.clone(),
                        paint: OnceLock::new(),
                    }));
                }
            };
            for (range, job) in jobs {
                let group = job.join().ok()?.ok()?;
                if group.len() != range.len() {
                    return None;
                }
                fill(&mut pages, range.start);
                #[cfg(test)]
                if reuse.is_some() {
                    for index in range {
                        eprintln!("Lowerleaf remapped page {} of {}", index + 1, sheets);
                    }
                }
                pages.extend(group);
            }
            fill(&mut pages, sheets);
            Some(pages)
        })
    {
        return Ok(pages);
    }
    anyhow::ensure!(
        !stop.load(std::sync::atomic::Ordering::Relaxed),
        "排版已取消"
    );
    let result = page_range(pdf, 1, None, stop);
    // Retry a Windows access error on this immutable private copy once.
    // Reuse the same permissions and leave the TeX run untouched.
    #[cfg(windows)]
    if let Err(error) = &result
        && error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.raw_os_error() == Some(5))
        && !stop.load(std::sync::atomic::Ordering::Relaxed)
    {
        #[cfg(test)]
        eprintln!("Lowerleaf retrying PDF word extraction");
        return page_range(pdf, 1, None, stop).context("再次提取文字坐标失败");
    }
    result
}

// The binary P6 stream from pdftoppm has three header lines. Split only
// those lines: a pixel can itself start with whitespace or a newline.
pub(super) fn ppm(data: &[u8]) -> Result<eframe::egui::ColorImage> {
    use anyhow::ensure;
    let mut parts = data.splitn(4, |b| *b == b'\n');
    let mut line =
        || -> Result<&str> { Ok(std::str::from_utf8(parts.next().context("PPM header")?)?.trim()) };
    ensure!(line()? == "P6", "PPM format");
    let mut shape = line()?.split_ascii_whitespace();
    let w = shape.next().context("PPM width")?.parse::<usize>()?;
    let h = shape.next().context("PPM height")?.parse::<usize>()?;
    ensure!(
        shape.next().is_none()
            && line()? == "255"
            && (1..=1701).contains(&w)
            && (1..=1701).contains(&h),
        "PPM size"
    );
    let rgb = parts.next().context("PPM data")?;
    ensure!(rgb.len() == w * h * 3, "PPM length");
    Ok(eframe::egui::ColorImage::from_rgb([w, h], rgb))
}

#[test]
fn binary_ppm_keeps_whitespace_in_first_pixel_and_rejects_bad_lengths() {
    let p = ppm(b"P6\r\n2 1\r\n255\r\n\n\t \x00\xfe\xff").unwrap();
    assert_eq!(p.size, [2, 1]);
    assert_eq!(p[(0, 0)].to_array(), [10, 9, 32, 255]);
    assert_eq!(p[(1, 0)].to_array(), [0, 254, 255, 255]);
    for buf in [
        b"P6\n1 1\n255\nab".as_slice(),
        b"P6\n1 1\n255\nabcd",
        b"P6\n0 1\n255\n",
        b"P6\n1 1 2\n255\nabc",
        b"P6\n9999999999 99999999\n255\n",
        b"P3\n1 1\n255\nabc",
        b"P6\n1 1\n1\nabc",
    ] {
        assert!(ppm(buf).is_err());
    }
}
