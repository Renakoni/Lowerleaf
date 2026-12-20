pub(crate) mod caption;
mod context;
pub(crate) mod digits;
pub(crate) mod han;
mod labels;
pub(crate) mod links;
#[cfg(test)]
mod maps;
#[cfg(windows)]
mod navigator;
#[cfg(windows)]
pub(crate) mod reader;
mod reuse;
mod review;
pub(crate) mod standby;
mod synctex;
pub(in crate::typeset) mod vertical;
use super::{
    mapping::{self, Page},
    paint::Paint,
    process::{capture, drain, stream},
};
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result};
pub use review::ReviewMark;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, OnceLock, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};
pub use synctex::Hit;
pub(in crate::typeset) use synctex::{Column, LineContext, Row};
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
            let data = capture(cmd, input.into(), &stop, 12);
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
// outputs as well. Skip history if the state is incomplete.
pub(super) type Auxiliary = std::collections::BTreeMap<PathBuf, Vec<u8>>;

#[cfg(windows)]
type Opening = (usize, thread::JoinHandle<Option<reader::PageReader>>);

type PageWords = (usize, mpsc::Receiver<(usize, Page)>);

// Reading the private snapshot and drawing the requested page can proceed
// alongside verification. Only a validated snapshot reaches the editor.
pub(super) struct Snapshot<'a> {
    pdf_file: &'a Path,
    #[cfg(any(windows, target_os = "linux"))]
    mirror: &'a Path,
    dir: Arc<TempDir>,
    pdf: PathBuf,
    #[cfg(windows)]
    opening: Option<Opening>,
    words: Option<PageWords>,
    sync: SyncIndex,
    sheets: usize,
}

impl<'a> Snapshot<'a> {
    pub fn read(
        pdf_file: &'a Path,
        mirror: &'a Path,
        inputs: &Inputs,
        _opening: Option<usize>,
    ) -> Result<Self> {
        let dir = Arc::new(tempdir()?);
        let pdf = dir.path().join("proof.pdf");
        fs::copy(pdf_file, &pdf).context("无法读取排版生成的 PDF")?;
        #[cfg(windows)]
        let (opening, words) = _opening
            .map(|page| reader::PageReader::opening(dir.clone(), pdf.clone(), page))
            .unzip();
        #[cfg(not(windows))]
        let words = None;
        let (sync, sheets) = sync_index(
            &pdf_file.with_extension("synctex"),
            &dir.path().join("proof.synctex"),
            mirror,
            inputs,
        )
        .context("PDF 已生成，无法建立 SyncTeX 源码索引")?;
        Ok(Self {
            pdf_file,
            #[cfg(any(windows, target_os = "linux"))]
            mirror,
            dir,
            pdf,
            #[cfg(windows)]
            opening,
            words,
            sync,
            sheets,
        })
    }
}

// The last pass already has both records in memory. Keep that exact
// snapshot through indexing, dependency tracking and the next edit.
pub(super) struct PassFiles {
    pub provisional: bool,
    pub recorder: String,
    pub auxiliary: Option<Auxiliary>,
    pub environment: Option<[u8; 32]>,
    pub verified: Option<[u8; 32]>,
}

impl PassFiles {
    pub fn read(pdf: &Path) -> Self {
        Self {
            provisional: false,
            recorder: fs::read_to_string(pdf.with_extension("fls")).unwrap_or_default(),
            auxiliary: auxiliary_state(pdf),
            environment: None,
            verified: None,
        }
    }
}

pub(super) fn auxiliary_state(pdf: &Path) -> Option<Auxiliary> {
    let dir = pdf.parent()?;
    if dir.file_name()? != ".lowerleaf" {
        return None;
    }
    let mut files = std::collections::BTreeMap::new();
    for file in super::compiler::output_entries(dir) {
        let file = file.ok()?;
        if file.file_type().is_dir() {
            continue;
        }
        let path = file.path();
        if [
            "pdf",
            "xdv",
            "synctex",
            "synctex(busy)",
            "fls",
            "log",
            "blg",
        ]
        .iter()
        .any(|ext| path == pdf.with_extension(ext))
        {
            continue;
        }
        let name = path.strip_prefix(dir).ok()?;
        if name == Path::new(".ll-context")
            || name == Path::new(".ll-vertical")
            || name
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with("fdb_"))
        {
            continue;
        }
        files.insert(name.to_owned(), fs::read(path).ok()?);
    }
    if !files.contains_key(Path::new(pdf.with_extension("aux").file_name()?)) {
        return None;
    }
    Some(files)
}

#[test]
fn auxiliary_snapshot_keeps_independent_chapter_labels() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join(".lowerleaf");
    fs::create_dir_all(dir.join("part/chapters"))?;
    fs::write(dir.join("main.aux"), b"root")?;
    fs::write(dir.join("part/chapters/main.aux"), b"chapter")?;
    fs::write(dir.join("main.log"), b"log")?;
    let state = auxiliary_state(&dir.join("main.pdf")).context("snapshot")?;
    assert_eq!(state.len(), 2);
    assert_eq!(state[Path::new("main.aux")], b"root");
    assert_eq!(state[Path::new("part/chapters/main.aux")], b"chapter");
    Ok(())
}

pub struct Edition {
    pub(crate) provisional: bool,
    pub(crate) proof_key: Option<[u8; 32]>,
    pub(super) converted: Vec<(PathBuf, Arc<TempDir>)>,
    type_one: Vec<PathBuf>,
    pub(super) roman_fonts: (bool, bool),
    #[cfg(target_os = "linux")]
    pub(super) cjk_fontset: Option<&'static str>,
    pub(super) contexts: HashMap<(usize, usize), context::Paragraph>,
    pub(super) vertical: vertical::Vertical,
    pub(super) xdv_preview: bool,
    #[cfg(windows)]
    pub(super) groups: Option<Arc<super::texlive::GroupCache>>,
    pub(super) recorded_png: standby::Recorded,
    png_pages: OnceLock<standby::PictureIndex>,
    draft: standby::Draft,
    pub(super) tex_peak: u64,
    pub(super) flow: Arc<standby::Flow>,
    pub(crate) auxiliary: Option<Auxiliary>,
    pub(super) shared: Option<[u8; 32]>,
    labels: labels::Labels,
    pub review_marks: Vec<ReviewMark>,
    pub original: Option<Arc<Edition>>,
    review_textures: Mutex<HashMap<usize, Option<eframe::egui::TextureHandle>>>,
    pub inputs: Arc<Inputs>,
    pub(crate) driver: &'static str,
    pub(crate) reads_file_details: bool,
    pub pages: Vec<Page>,
    pub links: OnceLock<Vec<Vec<links::Link>>>,
    text_time: Duration,
    load_time: OnceLock<Duration>,
    word_counts: OnceLock<(usize, usize)>,
    checked_stream: Mutex<Option<(usize, [u8; 32])>>,
    pub pdf: PathBuf,
    dir: Arc<TempDir>,
    #[cfg(windows)]
    opening: Mutex<Option<Opening>>,
    #[cfg(windows)]
    navigator: navigator::Navigator,
    sync: SyncIndex,
}

impl Edition {
    pub const RASTER_EDGE: usize = 1700;

    #[cfg(windows)]
    pub(crate) fn park_navigation(&self) {
        self.navigator.release();
    }

    #[cfg(windows)]
    pub(crate) fn warm_navigation(&self) {
        self.navigator.warm(&self.dir);
    }

    pub(crate) fn same_environment(&self, other: &Self) -> bool {
        self.driver == other.driver && self.shared.is_some() && self.shared == other.shared
    }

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

    // LuaTeX can record a cached font instead of the original OpenType file.
    #[cfg(target_os = "linux")]
    fn cjk_fontset(files: &str) -> Option<&'static str> {
        let mut found = None;
        for path in files.lines().filter_map(|s| s.strip_prefix("INPUT ")) {
            let name = path.rsplit('/').next()?;
            let set = match name {
                "fandolsong-regular.luc" | "FandolSong-Regular.otf" => "fandol",
                "yinshuisong-regular.luc" | "YinshuiSong-Regular.ttf" => "yinshui",
                _ => continue,
            };
            if found.is_some_and(|old| old != set) {
                return None;
            }
            found = Some(set);
        }
        found
    }

    pub(super) fn read(
        snapshot: Snapshot<'_>,
        pass: PassFiles,
        driver: &'static str,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
        previous: Option<&Self>,
    ) -> Result<Self> {
        let Snapshot {
            pdf_file,
            #[cfg(any(windows, target_os = "linux"))]
            mirror,
            dir,
            pdf,
            #[cfg(windows)]
            opening,
            words,
            sync,
            sheets,
        } = snapshot;
        // Prepare the first click alongside text extraction. A source-only
        // editing session need not build another scanner after every save.
        #[cfg(windows)]
        let navigator = {
            let nav = navigator::Navigator::default();
            if opening.is_some() && previous.is_none_or(|doc| doc.navigator.used()) {
                nav.warm(&dir);
            }
            nav
        };
        // Reuse compares two whole PDF object graphs. On image-heavy
        // manuscripts Poppler can skip the images and read all words faster.
        let prior = previous
            .filter(|doc| doc.load_time.get().is_none_or(|&t| t < doc.text_time / 2))
            .map(|doc| (doc.pdf.as_path(), doc.pages.as_slice()));
        let started = Instant::now();
        #[cfg(any(windows, target_os = "linux"))]
        let cached = pass.verified.and_then(|key| {
            let bytes = fs::read(mirror.with_file_name("words-v1")).ok()?;
            mapping::saved_words(&bytes, key)
        });
        #[cfg(not(any(windows, target_os = "linux")))]
        let cached = None;
        let mut shared = pass.environment;
        let (pages, elapsed) = if let Some(map) = cached {
            map
        } else {
            // The recorder and the private PDF are independent. Account
            // only for text extraction when deciding on future page reuse.
            let (pages, elapsed) = std::thread::scope(|scope| {
                if !pass.provisional && shared.is_none() {
                    scope.spawn(|| {
                        shared =
                            crate::project::tex_environment(&inputs, pdf_file, &pass.recorder).ok();
                    });
                }
                (
                    read_pages(&pdf, sheets, stop, prior, words),
                    started.elapsed(),
                )
            });
            let pages = pages.context("PDF 已生成，无法提取文字坐标")?;
            #[cfg(any(windows, target_os = "linux"))]
            if let Some(key) = pass.verified {
                let _ = fs::write(
                    mirror.with_file_name("words-v1"),
                    mapping::save_words(&pages, elapsed, key),
                );
            }
            (pages, elapsed)
        };
        // A partial extraction is not a measurement of the whole document.
        let text_time = previous
            .filter(|doc| {
                pages
                    .iter()
                    .zip(&doc.pages)
                    .any(|(a, b)| Arc::ptr_eq(&a.words, &b.words))
            })
            .map_or(elapsed, |doc| doc.text_time);
        #[cfg(test)]
        eprintln!("Lowerleaf word map {} us", started.elapsed().as_micros());
        let files = pass.recorder.as_str();
        let type_one = digits::sources(files);
        let mut recorded_png = standby::recorded_png(files, driver, &inputs);
        if !recorded_png.is_empty() {
            super::picture::bind_images(
                &pdf_file.with_extension("log"),
                &mut recorded_png,
                &inputs,
            );
        }
        let auxiliary = pass.auxiliary;
        let labels = labels::Labels::read(&pdf_file.with_extension("aux"), auxiliary.as_ref());
        Ok(Self {
            #[cfg(windows)]
            navigator,
            provisional: pass.provisional,
            proof_key: pass.verified,
            auxiliary,
            shared,
            converted: Vec::new(),
            roman_fonts: Self::roman_fonts(driver, files, &type_one),
            #[cfg(target_os = "linux")]
            cjk_fontset: Self::cjk_fontset(files),
            contexts: context::read(pdf_file, driver),
            vertical: vertical::Vertical::read(pdf_file),
            type_one,
            recorded_png,
            png_pages: OnceLock::new(),
            draft: Default::default(),
            tex_peak: 0,
            flow: Default::default(),
            xdv_preview: false,
            #[cfg(windows)]
            groups: None,
            labels,
            review_marks: Vec::new(),
            review_textures: Default::default(),
            original: None,
            word_counts: OnceLock::new(),
            links: OnceLock::new(),
            text_time,
            load_time: OnceLock::new(),
            checked_stream: Mutex::default(),
            pages,
            driver,
            reads_file_details: inputs.reads_file_details(),
            inputs,
            pdf,
            dir,
            #[cfg(windows)]
            opening: Mutex::new(opening),
            sync,
        })
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn remember_words(&self, mirror: &Path, key: [u8; 32]) {
        let _ = fs::write(
            mirror.with_file_name("words-v1"),
            mapping::save_words(&self.pages, self.text_time, key),
        );
    }

    pub(crate) fn sources(&self) -> impl Iterator<Item = &PathBuf> {
        self.sync
            .aliases
            .values()
            .map(|(_, path)| path)
            .filter(|path| crate::project::is_tex(path))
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
        Self::paint(&self.pdf, page, stop, None, true)
    }

    // lopdf loads the whole file, then copies the streams. Leave at least
    // the same headroom for the concurrent native build and renderer.
    pub(super) fn check_pdf_memory(_pdf: &Path) -> Result<()> {
        #[cfg(windows)]
        if let Some(free) = crate::platform::windows::available_memory() {
            anyhow::ensure!(_pdf.metadata()?.len() <= free / 4, "PDF preview memory");
        }
        Ok(())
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
        Self::paint(pdf, page, stop, area, false)
    }

    fn paint(
        pdf: &Path,
        page: usize,
        stop: &AtomicBool,
        area: Option<[usize; 4]>,
        _sealed: bool,
    ) -> Result<ColorImage> {
        let raster = |cmd| Self::raster_command(cmd, pdf, page, stop, area);
        // The helper defers pages requiring native JPEG decoders. Only a
        // complete PPM can replace the current proof.
        #[cfg(windows)]
        if let Some(mut cmd) = super::texlive::rasterizer() {
            // Only the immutable edition owns samples shared with later previews.
            if _sealed {
                cmd.arg("-lowerleaf-samples").arg(pdf);
            }
            let page = raster(cmd);
            if page.is_ok() || stop.load(std::sync::atomic::Ordering::Relaxed) {
                return page;
            }
        }
        raster(command("pdftoppm"))
    }

    fn raster_command(
        mut cmd: std::process::Command,
        pdf: &Path,
        page: usize,
        stop: &AtomicBool,
        area: Option<[usize; 4]>,
    ) -> Result<ColorImage> {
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
        ppm(&capture(cmd, std::process::Stdio::null(), stop, 40)?)
    }

    pub(super) fn cover(pdf: &Path, stop: &AtomicBool) -> Result<super::compiler::Cover> {
        Ok(super::compiler::Cover {
            page: Self::preview_page(pdf, 0, stop)?,
            read: None,
            proof_key: None,
            index: None,
        })
    }

    pub(super) fn preview_page(
        pdf: &Path,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<super::PageRaster> {
        let (image, sizes) = Self::preview_span(pdf, page, page, stop)?;
        Ok((image, sizes[0]))
    }

    pub(super) fn preview_span(
        pdf: &Path,
        first: usize,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<super::PageSpan> {
        Self::draw_span(pdf, first, page, stop, None)
    }

    fn draw_span(
        pdf: &Path,
        first: usize,
        page: usize,
        stop: &AtomicBool,
        renderer: Option<std::process::Command>,
    ) -> Result<super::PageSpan> {
        std::thread::scope(|scope| {
            let image = scope.spawn(|| match renderer {
                // A private proof with omitted images must never be drawn bare.
                Some(cmd) => Self::raster_command(cmd, pdf, page, stop, None),
                None => Self::raster_pdf(pdf, page, stop),
            });
            let pages = page_range(pdf, first + 1, Some(page + 1), stop, false, 1)?;
            anyhow::ensure!(pages.len() == page - first + 1, "缺少页面尺寸");
            let sizes: Vec<_> = pages.into_iter().map(|p| p.size).collect();
            anyhow::ensure!(sizes.iter().flatten().all(|v| v.is_finite() && *v > 0.));
            Ok((image.join().ok().context("无法绘制页面")??, sizes))
        })
    }
}

fn page_range(
    pdf: &Path,
    first: usize,
    last: Option<usize>,
    stop: &AtomicBool,
    buffered: bool,
    _width: usize,
) -> Result<Vec<Page>> {
    let extract = |mut cmd: std::process::Command, stdin: bool| {
        cmd.args(["-enc", "UTF-8", "-bbox-layout", "-f"])
            .arg(first.to_string());
        if let Some(n) = last {
            cmd.arg("-l").arg(n.to_string());
        }
        let input = if stdin {
            cmd.arg("-");
            Stdio::from(fs::File::open(pdf)?)
        } else {
            cmd.arg(pdf);
            Stdio::null()
        };
        cmd.arg("-");
        stream(cmd, input, stop, 40, mapping::pages)
    };
    #[cfg(windows)]
    if let Some(mut cmd) = super::texlive::text_extractor() {
        cmd.env("LOWERLEAF_WORD_MAP", _width.to_string());
        let result = extract(cmd, false);
        if result.is_ok() || stop.load(std::sync::atomic::Ordering::Relaxed) {
            return result;
        }
    }
    extract(command("pdftotext"), buffered)
}

// Sheet count is only a scheduling hint. Read through the actual last PDF
// page and fall back to a single extraction if any range is incomplete.
fn read_pages(
    pdf: &Path,
    sheets: usize,
    stop: &AtomicBool,
    previous: Option<(&Path, &[Page])>,
    mut words: Option<PageWords>,
) -> Result<Vec<Page>> {
    let cores = crate::platform::background_parallelism();
    // Opening the same document repeatedly outweighs useful work on
    // short ranges. The bundled reader can split one stream internally.
    let count = (sheets / 24).isqrt().clamp(1, cores);
    #[cfg(windows)]
    let bundled = super::texlive::text_extractor().is_some();
    #[cfg(not(windows))]
    let bundled = false;
    // Keep adjacent changes in the same Poppler process. If the edit spans
    // too many pieces, use the normal balanced split instead.
    let mut ranges = Vec::new();
    let mut reuse = None;
    if let Some((before, old)) = previous
        && old.len() == sheets
        && let Ok(changed) =
            reuse::changed(before, pdf, sheets, old.iter().map(|p| p.words.len()).sum())
        && changed.len() <= sheets / 4
    {
        ranges.extend(
            changed
                .chunk_by(|a, b| a + 1 == *b)
                .map(|chunk| chunk[0]..chunk[chunk.len() - 1] + 1),
        );
        if ranges.len() <= count {
            reuse = Some(old);
        } else {
            ranges.clear();
        }
    }
    if reuse.is_none() && !bundled && count > 1 {
        ranges.extend((0..count).map(|i| sheets * i / count..sheets * (i + 1) / count));
    }
    if reuse.is_none() && sheets == 1 && words.is_some() {
        ranges.push(0..1);
    }
    // Only stock Poppler needs stdin to avoid small Windows reads. Each
    // worker using stdin holds a separate copy of the whole document.
    #[cfg(windows)]
    let buffered = reuse.is_none()
        && !bundled
        && crate::platform::windows::available_memory().is_some_and(|free| {
            pdf.metadata()
                .is_ok_and(|m| m.len() <= free / 8 / count as u64)
        });
    #[cfg(not(windows))]
    let buffered = false;
    if (reuse.is_some() || !ranges.is_empty())
        && let Some(pages) = std::thread::scope(|scope| {
            let jobs = ranges
                .into_iter()
                .map(|range| {
                    let first = range.start + 1;
                    let last = (range.end < sheets).then_some(range.end);
                    let ready = words.take_if(|(page, _)| range.len() == 1 && range.start == *page);
                    let job = scope.spawn(move || {
                        // Never put a stalled renderer on the critical path.
                        // A late or older renderer can finish independently.
                        if let Some((_, rx)) = ready
                            && let Ok((count, page)) = rx.recv_timeout(Duration::from_millis(100))
                            && count == sheets
                        {
                            return Ok(vec![page]);
                        }
                        page_range(pdf, first, last, stop, buffered, 1)
                    });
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
    let stdin = buffered && count <= 1;
    let width = sheets.div_ceil(12).isqrt().clamp(1, cores);
    let result = page_range(pdf, 1, None, stop, stdin, width);
    // Fall back to the filename for tools without stdin support. Retry a
    // Windows access error on this immutable private copy once.
    #[cfg(windows)]
    if let Err(error) = &result
        && (stdin
            || error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.raw_os_error() == Some(5)))
        && !stop.load(std::sync::atomic::Ordering::Relaxed)
    {
        #[cfg(test)]
        eprintln!("Lowerleaf retrying PDF word extraction");
        return page_range(pdf, 1, None, stop, false, 1).context("再次提取文字坐标失败");
    }
    result
}

// The binary P6 stream from pdftoppm has three header lines. Split only
// those lines: a pixel can itself start with whitespace or a newline.
fn ppm_parts(data: &[u8], limit: usize) -> Result<([usize; 2], &[u8])> {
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
            && (1..=limit).contains(&w)
            && (1..=limit).contains(&h),
        "PPM size"
    );
    Ok(([w, h], parts.next().context("PPM data")?))
}

pub(super) fn ppm(data: &[u8]) -> Result<ColorImage> {
    bounded_ppm(data, Edition::RASTER_EDGE + 1)
}

pub(super) fn bounded_ppm(data: &[u8], limit: usize) -> Result<ColorImage> {
    let ([w, h], rgb) = ppm_parts(data, limit)?;
    anyhow::ensure!(rgb.len() == w * h * 3, "PPM length");
    Ok(eframe::egui::ColorImage::from_rgb([w, h], rgb))
}

#[cfg(target_os = "linux")]
#[test]
fn cjk_fontset_requires_an_unambiguous_recorded_input() {
    let cache = "INPUT /tmp/fonts/otl/fandolsong-regular.luc";
    let font = "INPUT /usr/share/fonts/YinshuiSong-Regular.ttf";
    assert_eq!(Edition::cjk_fontset(cache), Some("fandol"));
    assert_eq!(Edition::cjk_fontset(font), Some("yinshui"));
    assert_eq!(Edition::cjk_fontset(&format!("{cache}\n{font}")), None);
    assert_eq!(
        Edition::cjk_fontset("OUTPUT /tmp/FandolSong-Regular.otf"),
        None
    );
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
