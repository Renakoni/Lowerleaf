//! Disposable native preview. Pause on an original source line and resume
//! only with the same prefix. Never promote this PDF or its output files.
mod flow;
mod offpage;
mod session;
use super::*;
use anyhow::ensure;
pub(in crate::typeset) use flow::Flow;
pub(in crate::typeset) use offpage::write_layout;
pub(super) struct PictureIndex {
    pages: Vec<Vec<(lopdf::ObjectId, (u32, u32))>>,
    masked: std::collections::HashSet<lopdf::ObjectId>,
}
use std::{
    io::PipeWriter,
    sync::{Weak, atomic::Ordering},
    time::{Duration, Instant},
};

// On a cold start no recorder exists yet. Use literal file names only to
// estimate whether it is worth delaying PDF generation while labels settle.
#[cfg(windows)]
pub(in crate::typeset) fn heavy_figures(inputs: &Inputs, root: &Path) -> bool {
    let png = |p: &Path| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    };
    if !inputs.paths().any(|p| png(p))
        || inputs.reads_file_details()
        || !inputs.texts.values().any(|s| s.contains(r"\label{"))
        || inputs
            .texts
            .values()
            .any(|s| s.contains("draftmode") || s.contains(r"\openin") || s.contains(r"\pdfximage"))
    {
        return false;
    }
    let mut names = std::collections::HashSet::new();
    let mut pixels = 0u64;
    for path in inputs.graphic_names() {
        if png(path)
            && names.insert(path)
            && let Some(info) = offpage::header(&root.join(path))
        {
            // Plain RGB and gray IDAT are often copied directly. Estimate
            // re-encoding cost only here, never to exclude a preview.
            if matches!(
                info.color_type,
                png::ColorType::Rgb | png::ColorType::Grayscale
            ) && info.trns.is_none()
                && info.source_gamma.is_none()
                && !info.interlaced
            {
                continue;
            }
            pixels += u64::from(info.width) * u64::from(info.height);
            if pixels >= 25_000_000 {
                return true;
            }
        }
    }
    false
}

pub(super) type Recorded = std::collections::BTreeMap<PathBuf, Option<lopdf::ObjectId>>;

// Preserve only the state observed between passes, never a partial write
// or a private proof. The next revision can start on a guess, but even a
// stable guess may select a different fixed point of \pageref.
#[derive(Default)]
pub(super) struct Draft {
    latest: Mutex<Option<(Arc<Inputs>, Auxiliary)>>,
    ready: std::sync::Condvar,
}

impl Edition {
    #[cfg(windows)]
    pub(in crate::typeset) fn remember_draft(&self, inputs: &Arc<Inputs>, pass: &PassFiles) {
        if let Some(state) = &pass.auxiliary
            && self
                .auxiliary
                .as_ref()
                .is_some_and(|a| layout_change(a, state))
        {
            *self.draft.latest.lock().unwrap() = Some((inputs.clone(), state.clone()));
            self.draft.ready.notify_all();
        }
    }

    fn prediction(&self, file: &Path, old: &Auxiliary) -> Option<Auxiliary> {
        let latest = self.draft.latest.lock().unwrap();
        let (inputs, state) = latest.as_ref()?;
        (state != old
            && self
                .inputs
                .matches_edit(inputs, file, inputs.texts.get(file)?))
        .then(|| state.clone())
    }

    fn confirmed(
        &self,
        file: &Path,
        text: &str,
        budget: Duration,
        stop: &AtomicBool,
    ) -> Result<Auxiliary> {
        let started = Instant::now();
        let mut latest = self.draft.latest.lock().unwrap();
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "superseded");
            if let Some((inputs, state)) = &*latest
                && inputs.texts.get(file).is_some_and(|s| s == text)
                && self.inputs.matches_edit(inputs, file, text)
            {
                return Ok(state.clone());
            }
            let left = budget
                .checked_sub(started.elapsed())
                .context("unconfirmed labels")?;
            (latest, _) = self
                .draft
                .ready
                .wait_timeout(latest, left.min(Duration::from_millis(30)))
                .unwrap();
        }
    }
}

// Restrict geometry-only processing to inputs from a successful native run.
pub(super) fn recorded_png(data: &str, driver: &str, inputs: &Inputs) -> Recorded {
    let png = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if driver != "-pdf" || !inputs.paths().any(|p| png(p)) {
        return Recorded::new();
    }
    let mut result = Recorded::new();
    for name in data.lines().filter_map(|s| s.strip_prefix("INPUT ")) {
        let p = Path::new(name.strip_prefix("./").unwrap_or(name));
        if png(p) && inputs.has_asset(p) {
            result.insert(p.to_owned(), None);
        }
    }
    result
}

// Only complete runs supply a new comparison trace. A candidate can
// forecast different labels, which still need a confirming pass.
struct TrialRun {
    source: String,
    flow: Flow,
    output: Auxiliary,
}

struct Ready {
    session: Option<session::Session>,
    reads: bool,
    run: Option<Arc<TrialRun>>,
    proof: Option<Arc<TempDir>>,
    folder: Arc<Workspace>,
    root: PathBuf,
    prefix: usize,
    checkpoint_line: Option<usize>,
    advances: usize,
    figures: Vec<offpage::Omitted>,
    resume: PipeWriter,
    cached: Option<Arc<Vec<offpage::Omitted>>>,
    done: mpsc::Receiver<Result<()>>,
}

// TeX reads the entire current line before executing the pause. Keep
// the line number, and leave any initial UTF-8 signature at byte zero.
fn pause(f: &mut fs::File, header: &str) -> Result<()> {
    let start = header[..header.len() - 1].rfind('\n').map_or_else(
        || usize::from(header.starts_with('\u{feff}')) * 3,
        |i| i + 1,
    );
    f.write_all(&header.as_bytes()[..start])?;
    // Terminate the control word even when the original line starts with a letter.
    write!(
        f,
        r"\begingroup\csname @@input\endcsname ./{MARK} \read-1 to\LLWaitInput\endgroup "
    )?;
    f.write_all(&header.as_bytes()[start..])?;
    Ok(())
}

const PAUSE_POLL: Duration = Duration::from_millis(25);

// Reopening a PDF may leave no shipout trace. The line reader can
// still wait for edits even if this preview must run to the end.
fn line_pause(doc: &Edition) -> bool {
    #[cfg(windows)]
    if doc.driver == "-pdf" {
        return crate::typeset::texlive::pdftex().is_some();
    }
    doc.driver == "-lualatex" || chapter_pause(doc)
}

// A file another TeX stream may read must stay intact until a reader
// that understands both kinds of input can wait for its new contents.
fn chapter_pause(doc: &Edition) -> bool {
    #[cfg(windows)]
    {
        crate::typeset::texlive::can_pause_chapter(doc.driver)
    }
    #[cfg(not(windows))]
    {
        let _ = doc;
        false
    }
}

#[cfg(windows)]
fn location(path: &Path, line: usize) -> Result<String> {
    let [volume, high, low] =
        crate::platform::windows::file_identity(path).context("input file")?;
    Ok(format!("{line} {volume} {high} {low}"))
}

impl Ready {
    // A ready directory need not mean TeX has reached the pause. Keep
    // the tail unwritten until the recorder sees this particular input.
    fn reached(&mut self, main: &Path, unread: Option<&Path>, stop: &AtomicBool) -> bool {
        if self.cached.is_some() {
            // A cancelled revision may still be finishing or may have hit
            // a TeX error. Only take its workspace if the engine survived.
            return self.finished(stop).is_ok();
        }
        if let Some(s) = self.session.as_mut() {
            if s.wait(session::Pause::Source, stop).is_err() {
                return false;
            }
            // The native pause acknowledges the source. Only a first read
            // of a chapter or staged artwork still needs the early log.
            if unread.is_none() && (self.advances > 0 || self.figures.is_empty()) {
                return !stop.load(Ordering::Relaxed);
            }
        }
        let log = self
            .folder
            .path()
            .join(".lowerleaf")
            .join(main)
            .with_extension("fls");
        let mut size = 0;
        while !stop.load(Ordering::Relaxed)
            && matches!(self.done.try_recv(), Err(mpsc::TryRecvError::Empty))
        {
            if let Ok(meta) = log.metadata()
                && meta.len() != size
                && let Ok(data) = fs::read_to_string(&log)
            {
                size = data.len() as u64;
                if recorded_inputs(&data)
                    .filter(|p| p.file_name().is_some_and(|name| name == MARK))
                    .nth(self.advances)
                    .is_some()
                {
                    // A preamble that actually reads a staged image must
                    // restart with the page's original artwork in place.
                    if self.advances == 0
                        && !self.figures.is_empty()
                        && recorded_inputs(&data)
                            .any(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")))
                    {
                        return false;
                    }
                    // A child can also supply definitions in the preamble.
                    // Do not shorten or replace it after that earlier read.
                    return unread
                        .is_none_or(|file| !recorded_inputs(&data).any(|p| p.ends_with(file)));
                }
            }
            thread::sleep(PAUSE_POLL);
        }
        false
    }

    fn append(&self, file: &Path, text: &str) -> Result<()> {
        fs::OpenOptions::new()
            .append(true)
            .open(self.folder.path().join(file))?
            .write_all(&text.as_bytes()[self.prefix..])?;
        Ok(())
    }

    fn through(
        &mut self,
        doc: &Edition,
        main: &Path,
        file: &Path,
        end: usize,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<()> {
        let work = self.folder.path();
        if self.cached.is_some() {
            return Ok(());
        }
        // After TeX might have opened an image, keep its recorded replacement.
        if self.advances == 0 {
            offpage::restore(
                &mut self.figures,
                &doc.inputs,
                &self.root,
                work,
                Some(doc.page_pictures(page)),
                stop,
            )?;
        }
        let path = work.join(file);
        let source = &doc.inputs.texts[file];
        let child = file != main && self.advances == 0;
        if child {
            ensure!(fs::read(&path)? == source.as_bytes(), "early chapter write");
        }
        let mut name = String::new();
        if line_pause(doc) {
            if child {
                fs::write(&path, &source.as_bytes()[..end])?;
            } else {
                self.append(file, &source[..end])?;
            }
            let line = source[..end].lines().count();
            if doc.driver == "-lualatex" && !chapter_pause(doc) {
                let target = file.to_str().context("source")?.replace('\\', "/");
                ensure!(!target.contains(['\n', '\r']));
                name = format!("{line} {target}");
            } else if doc.driver == "-pdf" && file == main {
                name = line.to_string();
            } else {
                // pdfTeX waits before fetching the next chapter line.
                // XeTeX and LuaTeX wait just after reading this one.
                #[cfg(windows)]
                {
                    name = location(&path, line + usize::from(doc.driver == "-pdf"))?;
                }
            }
            if doc.driver == "-pdf" && self.session.is_some() {
                // Allow an edit in the preceding paragraph without
                // replaying an entire page of earlier figures.
                let prior = page
                    .checked_sub(1)
                    .and_then(|p| doc.page_start(p, file))
                    .filter(|&n| n < end)
                    .map(|n| {
                        let at = doc.page_start(page, file).unwrap_or(end).min(end);
                        let start = paragraph(&source[..at], n).unwrap_or(n);
                        source[..start].lines().count().max(1)
                    })
                    .unwrap_or_else(|| {
                        if file == main {
                            doc.flow.prior(page, line)
                        } else {
                            1
                        }
                    });
                self.checkpoint_line = Some(prior);
                name.push_str(&format!("~{prior}"));
            }
        } else {
            let mut f = fs::OpenOptions::new().append(true).open(path)?;
            pause(&mut f, &source[self.prefix..end])?;
        }
        if child {
            self.append(main, &doc.inputs.texts[main])?;
        }
        self.prefix = end;
        self.advances += 1;
        self.wake();
        writeln!(self.resume, "{name}")?;
        Ok(())
    }
}

pub(crate) struct Warm {
    writing: Mutex<()>,
    scaled: offpage::reduced::Cache,
    moved: Mutex<Option<Forecast>>,
    doc: Weak<Edition>,
    root: PathBuf,
    main: PathBuf,
    first: Mutex<Option<Pass>>,
}

struct Forecast {
    file: PathBuf,
    state: Arc<Auxiliary>,
    pass: Pass,
}

enum Stage<'a> {
    First(Option<(Arc<Auxiliary>, mpsc::Receiver<Result<Proof<'a>>>)>),
    Confirm(Arc<Auxiliary>),
    Predicted(Arc<Auxiliary>, Pass),
}

#[derive(Default)]
struct Progress {
    sent: usize,
    target: Option<(usize, usize)>,
}

struct Pass {
    resumed: bool,
    detached: bool,
    armed: Arc<AtomicBool>,
    ready: mpsc::Receiver<Ready>,
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<Progress>>,
    advanced: Option<(PathBuf, usize)>,
    page: usize,
}

impl Pass {
    fn cache(mut self, mut ready: Ready, figures: &Arc<Vec<offpage::Omitted>>) -> Self {
        // A cancelled proof may report completion after we return it.
        // Ready::reached still waits for the engine before reusing it.
        self.resumed = true;
        // Return to the actual input position, even if TeX paused
        // before the last line staged for this page.
        if let Some(prefix) = ready.session.as_ref().and_then(session::Session::prefix) {
            ready.prefix = prefix;
            self.progress.lock().unwrap().sent = prefix;
            if let Some((_, end)) = &mut self.advanced {
                *end = prefix;
            }
        }
        ready.cached = Some(figures.clone());
        self.put_back(ready);
        self
    }

    fn put_back(&mut self, ready: Ready) {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(ready);
        self.ready = rx;
    }

    // Keep pauses and their filesystem work off the UI thread.
    fn read_to(
        &mut self,
        doc: Arc<Edition>,
        main: PathBuf,
        file: PathBuf,
        end: usize,
        page: usize,
    ) -> bool {
        let mut progress = self.progress.lock().unwrap();
        if end < progress.sent {
            return false;
        }
        if self.resumed {
            // A pinned checkpoint cannot slide to a different reading position.
            return end == progress.sent;
        }
        self.advanced = Some((file.clone(), end));
        self.page = page;
        if progress.target.is_none() && end == progress.sent {
            return true;
        }
        // Replace the destination while TeX is still approaching its
        // previous pause. A fast scroll should not queue every page.
        if progress.target.replace((end, page)).is_some() {
            return true;
        }
        drop(progress);
        let pending = self.progress.clone();
        let (tx, rx) = mpsc::channel();
        let old = std::mem::replace(&mut self.ready, rx);
        let stop = self.cancel.clone();
        thread::spawn(move || {
            let Some(name) = main.file_name() else { return };
            let Ok(mut ready) = receive(&old, &stop) else {
                return;
            };
            let unread = (file != main && ready.advances == 0).then_some(file.as_path());
            if !ready.reached(Path::new(name), unread, &stop) {
                return;
            }
            let mut progress = pending.lock().unwrap();
            let (end, page) = progress.target.take().unwrap();
            let advance = end > progress.sent;
            progress.sent = end;
            drop(progress);
            if !advance || ready.through(&doc, &main, &file, end, page, &stop).is_ok() {
                let _ = tx.send(ready);
            }
        });
        true
    }
}

// Keep only the disposable PDF while the formal job is still running.
// Turning a page must check that page's own image references and paper.
pub(crate) struct Proof<'a> {
    scaled: &'a offpage::reduced::Cache,
    through: Option<usize>,
    dir: Arc<TempDir>,
    figures: Arc<Vec<offpage::Omitted>>,
}

// Keep the finished PDF apart from the disposable project. A Windows
// reader can allow copying while still preventing a rename.
fn keep_pdf(pdf: &Path) -> Result<TempDir> {
    let dir = tempdir()?;
    let target = dir.path().join("draft.pdf");
    if fs::rename(pdf, &target).is_err() {
        fs::copy(pdf, target).context("retain preview PDF")?;
    }
    Ok(dir)
}

#[cfg(windows)]
#[test]
fn a_reader_can_keep_the_original_pdf_open() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let work = tempdir()?;
    let pdf = work.path().join("paper.pdf");
    fs::write(&pdf, b"finished")?;
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&pdf)?;
    let dir = keep_pdf(&pdf)?;
    ensure!(pdf.exists());
    drop(reader);
    fs::write(&pdf, b"changed")?;
    ensure!(fs::read(dir.path().join("draft.pdf"))? == b"finished");
    Ok(())
}

impl Proof<'_> {
    pub(crate) fn draw(&self, doc: &Edition, page: usize, stop: &AtomicBool) -> Result<ColorImage> {
        ensure!(self.through.is_none_or(|last| page <= last), "past preview");
        let pdf = self.dir.path().join("draft.pdf");
        let (pdf, renderer) = offpage::resolve(
            &pdf,
            Some((&doc.pdf, self.scaled)),
            page,
            &self.figures,
            stop,
        )?;
        let (image, sizes) = Edition::draw_span(&pdf, page, page, stop, renderer)?;
        ensure!(
            doc.pages.get(page).is_some_and(|p| p.size == sizes[0]),
            "page size changed"
        );
        Ok(image)
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn receive<T>(rx: &mpsc::Receiver<T>, stop: &AtomicBool) -> Result<T> {
    loop {
        ensure!(!stop.load(Ordering::Relaxed), "superseded");
        match rx.recv_timeout(Duration::from_millis(30)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            result => return Ok(result?),
        }
    }
}

pub(in crate::typeset) fn prefix(text: &str) -> Option<usize> {
    let mut size = 0;
    for line in text.split_inclusive('\n') {
        size += line.len();
        let code = line.split_once('%').map_or(line, |(s, _)| s);
        if code.trim() == r"\begin{document}" && line.ends_with('\n') {
            return Some(size);
        }
    }
    None
}

// Keep one paragraph in reserve for a nearby edit in the other direction.
// TeX reads a whole line before pausing. Keep the blank line intact and
// include the following line in the prefix we must match byte for byte.
fn paragraph(common: &str, body: usize) -> Option<usize> {
    let mut previous = None;
    let mut last = None;
    let mut blank = false;
    let mut depth = 0usize;
    let mut end = body;
    for line in common.get(body..)?.split_inclusive('\n') {
        end += line.len();
        let empty = line.trim().is_empty();
        if depth == 0 && blank && !empty && line.ends_with('\n') {
            previous = last;
            last = Some(end);
        }
        // A macro can store an entire argument until much later. A pause
        // inside it might never execute before we need the rest of the file.
        // This predicts a position only. The recorder still has to see it.
        let mut bytes = line.bytes();
        while let Some(c) = bytes.next() {
            match c {
                b'%' => break,
                b'\\' => {
                    bytes.next();
                }
                b'{' => depth += 1,
                b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        blank = empty;
    }
    previous
}

#[test]
fn a_stored_argument_is_not_a_pause_point() {
    let before = "Title. \\{ \\} \\% % {\n\n\\store{\n";
    let text = format!("{before}One.\n\nTwo.\n\n}}\n\n\\useit\n");
    assert_eq!(paragraph(&text, 0), Some(before.len()));
    let continued = format!("{text}\nNext paragraph.\n");
    assert_eq!(paragraph(&continued, 0), Some(text.len()));
}

impl Warm {
    pub(crate) fn start(
        doc: &Arc<Edition>,
        root: &Path,
        main: &Path,
        idle: bool,
    ) -> Option<Arc<Self>> {
        if doc.xdv_preview {
            // The previous build could draw the page from the final XDV.
            // An unused graphic or unsupported special is insufficient.
            return None;
        }
        let text = doc.inputs.texts.get(main)?;
        if doc.reads_file_details || doc.auxiliary.is_none() {
            return None;
        }
        let mut warm = Self {
            writing: Mutex::new(()),
            scaled: Default::default(),
            moved: Mutex::new(None),
            doc: Arc::downgrade(doc),
            root: root.to_owned(),
            main: main.to_owned(),
            first: Mutex::new(None),
        };
        if idle && let Some(prefix) = prefix(text) {
            warm.first = Mutex::new(Some(warm.launch(doc.clone(), prefix, None)));
        }
        Some(Arc::new(warm))
    }

    // A paused reader can still be at the exact prefix of the new
    // edition. A pdfTeX checkpoint must also own its output stream.
    pub(crate) fn follow(&self, doc: &Arc<Edition>, file: &Path) -> Option<Arc<Self>> {
        let old = self.doc.upgrade()?;
        let text = doc.inputs.texts.get(file)?;
        if !old.same_environment(doc) || !old.inputs.matches_edit(&doc.inputs, file, text) {
            return None;
        }
        let accepts = |pass: &Pass| {
            (doc.driver != "-pdf" || pass.detached)
                && pass.advanced.as_ref().is_some_and(|(chapter, end)| {
                    chapter == file && text.starts_with(&old.inputs.texts[file][..*end])
                })
                && pass.progress.try_lock().is_ok_and(|p| p.target.is_none())
        };
        let next = Self::start(doc, &self.root, &self.main, false)?;
        let pass = if old.auxiliary == doc.auxiliary {
            self.first.try_lock().ok()?.take_if(|p| accepts(p))?
        } else {
            // A page break can move labels. Only the pass that already
            // read the new edition's exact auxiliary files can follow it.
            let labels = doc.auxiliary.as_ref()?;
            self.moved
                .try_lock()
                .ok()?
                .take_if(|p| p.state.as_ref() == labels && accepts(&p.pass))?
                .pass
        };
        *next.first.lock().unwrap() = Some(pass);
        Some(next)
    }

    fn launch(&self, doc: Arc<Edition>, prefix: usize, labels: Option<Arc<Auxiliary>>) -> Pass {
        let (tx, ready) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (root, main) = (self.root.clone(), self.main.clone());
        let stop = cancel.clone();
        let armed = Arc::new(AtomicBool::new(false));
        let notice = armed.clone();
        thread::spawn(move || {
            let result = prepare(
                &doc,
                &root,
                &main,
                prefix,
                labels.as_deref(),
                &stop,
                tx,
                notice,
            );
            #[cfg(test)]
            if let Err(ref e) = result {
                eprintln!("standby: {e:#}");
            }
            drop(result);
        });
        Pass {
            resumed: false,
            detached: false,
            armed,
            ready,
            cancel,
            progress: Default::default(),
            advanced: None,
            page: 0,
        }
    }

    // After a save, predict the next edit at the current one. While
    // reading, use the earliest source position on the displayed page.
    fn checkpoint(
        &self,
        doc: &Edition,
        file: &Path,
        page: usize,
        edit: Option<&str>,
    ) -> Option<usize> {
        if file != self.main && !chapter_pause(doc) {
            return None;
        }
        let before = doc.inputs.texts.get(file)?;
        let offset = match edit {
            Some(text) => Some(mapping::changed_bytes(before, text).0.start),
            None if page > 0 && (doc.driver == "-pdf" || line_pause(doc)) => {
                doc.page_start(page, file)
            }
            None => None,
        };
        // Pause in the native line reader without inserting a token, even
        // inside a macro argument. Keep the preceding complete line intact.
        if line_pause(doc)
            && let Some(at) = offset
            && let Some(end) = before[..at].rfind('\n').map(|i| i + 1)
            && (file != self.main || end > prefix(before)?)
        {
            return Some(end);
        }
        if file != self.main {
            let first = before.find('\n')? + 1;
            return edit
                .is_none_or(|s| s.starts_with(&before[..first]))
                .then_some(first);
        }
        paragraph(&before[..offset?], prefix(before)?)
    }

    fn refill(&self, doc: &Arc<Edition>, file: &Path, text: &str, page: usize, advance: bool) {
        let before = &doc.inputs.texts[&self.main];
        let Some(start) = prefix(before) else { return };
        if file == self.main && !text.starts_with(&before[..start]) {
            return;
        }
        let mut first = self.first.lock().unwrap();
        let pass = first.get_or_insert_with(|| self.launch(doc.clone(), start, None));
        if advance {
            self.advance(pass, doc, file, text, page);
        }
    }

    fn advance(&self, pass: &mut Pass, doc: &Arc<Edition>, file: &Path, text: &str, page: usize) {
        if pass.advanced.is_none()
            && let Some(end) = self.checkpoint(doc, file, page, Some(text))
        {
            pass.read_to(doc.clone(), self.main.clone(), file.to_owned(), end, page);
        }
    }

    pub(crate) fn focus(&self, file: &Path, page: usize) {
        let Some(doc) = self.doc.upgrade() else {
            return;
        };
        if !crate::project::is_tex(file) {
            return;
        }
        let mut first = self.first.lock().unwrap();
        let Some(pass) = first.as_mut() else { return };
        let target = self.checkpoint(&doc, file, page, None);
        if let Some((chapter, _)) = &pass.advanced {
            if chapter == file {
                // Keep the paragraph when the new edition lands on
                // this page. The reader may have moved during the build.
                if pass.page == page || !line_pause(&doc) {
                    return;
                }
                if let Some(end) = target {
                    if pass.read_to(doc.clone(), self.main.clone(), file.to_owned(), end, page) {
                        return;
                    }
                } else if page != 0 {
                    return;
                }
            }
            // Only restart after TeX has passed a new target, or when
            // switching away from a chapter already selected for reading.
            let Some(start) = prefix(&doc.inputs.texts[&self.main]) else {
                return;
            };
            *pass = self.launch(doc.clone(), start, None);
        }
        if let Some(end) = target {
            pass.read_to(doc, self.main.clone(), file.to_owned(), end, page);
        }
    }
    pub(crate) fn accepts(&self, doc: &Arc<Edition>) -> bool {
        self.doc.ptr_eq(&Arc::downgrade(doc))
    }

    // A checkpoint can be ready before the first edit. Let it start
    // during autosave as soon as TeX and the output files are in sync.
    pub(crate) fn can_resume(&self) -> bool {
        let Ok(_guard) = self.writing.try_lock() else {
            return false;
        };
        self.first.try_lock().is_ok_and(|slot| {
            slot.as_ref()
                .is_some_and(|p| p.armed.load(Ordering::Acquire))
        }) && self.moved.try_lock().is_ok_and(|slot| {
            slot.as_ref()
                .is_none_or(|p| p.pass.armed.load(Ordering::Acquire))
        })
    }

    pub(crate) fn typeset(
        &self,
        doc: &Arc<Edition>,
        file: &Path,
        text: &str,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<Proof<'_>> {
        let _guard = self.writing.lock().unwrap();
        ensure!(!stop.load(Ordering::Relaxed), "superseded");
        let prior = self.moved.lock().unwrap().take();
        let Some(Forecast { state, pass, .. }) = prior.filter(|p| p.file == file) else {
            return self.prove(doc, file, text, page, stop, Stage::First(None));
        };
        // The next sentence often moves the same labels. Start a possible
        // confirmation, but let the new first pass decide what it must read.
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let (tx, rx) = mpsc::channel();
            let guess = state.clone();
            let worker_stop = &cancel;
            scope.spawn(move || {
                let _ = tx.send(self.prove(
                    doc,
                    file,
                    text,
                    page,
                    worker_stop,
                    Stage::Predicted(guess, pass),
                ));
            });
            let result = self.prove(doc, file, text, page, stop, Stage::First(Some((state, rx))));
            cancel.store(true, Ordering::Relaxed);
            result
        })
    }
    fn prove<'a>(
        &'a self,
        doc: &Arc<Edition>,
        file: &Path,
        text: &str,
        page: usize,
        stop: &AtomicBool,
        stage: Stage<'a>,
    ) -> Result<Proof<'a>> {
        ensure!(!stop.load(Ordering::Relaxed));
        ensure!(!Inputs::text_reads_file_details(text), "source metadata");
        ensure!(self.accepts(doc));
        let main = Path::new(self.main.file_name().context("main")?);
        let before = &doc.inputs.texts[file];
        let body = if file == self.main {
            text
        } else {
            &doc.inputs.texts[&self.main]
        };
        let name = main.with_extension("aux");
        let auxiliary = doc.auxiliary.as_ref().context("state")?;
        let caption = auxiliary
            .get(&name)
            .and_then(|bytes| caption_aux(before, text, bytes));
        let editing_caption = caption.is_some();
        let speculative = matches!(stage, Stage::Predicted(..));
        let (replay, guess, spare) = match stage {
            Stage::First(guess) => (None, guess, None),
            Stage::Predicted(state, spare) => (Some(state), None, Some(spare)),
            Stage::Confirm(state) => (Some(state), None, None),
        };
        let predicted_state = speculative.then(|| replay.as_ref().unwrap().clone());
        let keep = |pass: Pass| {
            if let Some(state) = &predicted_state {
                let mut slot = self.moved.lock().unwrap();
                if slot.as_ref().is_none_or(|p| p.state == *state) {
                    *slot = Some(Forecast {
                        state: state.clone(),
                        pass,
                        file: file.to_owned(),
                    });
                }
            } else {
                *self.first.lock().unwrap() = Some(pass);
            }
        };
        let needs_header = editing_caption || (replay.is_some() && !speculative);
        // Only the idle engine needs a split source. If the edit moved
        // backwards past the pause, run the complete new source directly.
        let idle = spare.or_else(|| {
            let mut slot = self.first.lock().unwrap();
            if needs_header && slot.as_ref().is_some_and(|p| p.advanced.is_some()) {
                None
            } else {
                slot.take()
            }
        });
        let mut paused = idle.and_then(|mut pass| {
            if !needs_header {
                // A previous edit may have been cancelled before we knew if
                // its spare preamble would need a different label table.
                self.advance(&mut pass, doc, file, text, page);
            }
            if let Some((path, end)) = &pass.advanced
                && (needs_header || path != file || !text.starts_with(&before[..*end]))
            {
                let mut progress = pass.progress.lock().unwrap();
                if progress.target.is_some() {
                    // The reader is still on its way. Move the requested
                    // pause to the edit without retracting any sent bytes.
                    let end = if !needs_header && path == file {
                        self.checkpoint(doc, file, page, Some(text))
                    } else {
                        None
                    };
                    progress.target = Some((end.unwrap_or(0).max(progress.sent), page));
                }
            }
            if let Ok(mut ready) = receive(&pass.ready, stop) {
                // Direct PDF operations only conflict with omitted images.
                // A workspace containing all originals can resume normally.
                if ready.advances > 0
                    && !ready.cached.as_deref().unwrap_or(&ready.figures).is_empty()
                    && !offpage::suitable(text)
                {
                    return None;
                }
                if ready.advances == 0 {
                    pass.advanced = None;
                } else if let Some((_, end)) = &mut pass.advanced {
                    *end = ready.prefix;
                    pass.page = page;
                }
                let earlier = match &pass.advanced {
                    Some((path, _)) if path == file => !text.starts_with(&before[..ready.prefix]),
                    None if body.starts_with(&doc.inputs.texts[&self.main][..ready.prefix]) => {
                        false
                    }
                    _ => return None,
                };
                // The checkpoint may be on its way. Wait only if even
                // the earliest possible pause precedes this edit. The
                // actual byte position still decides in shorten().
                if earlier && !pass.armed.load(Ordering::Acquire) {
                    let line = ready.checkpoint_line?;
                    let (i, _) = before.match_indices('\n').nth(line.checked_sub(1)?)?;
                    if !text.starts_with(&before[..=i]) {
                        return None;
                    }
                }
                let unread = (file != self.main && pass.advanced.is_none()).then_some(file);
                let reached = ready.reached(main, unread, stop);
                // A keystroke can arrive during the last recorder read.
                // Commit to resuming only after checking for it.
                if !stop.load(Ordering::Relaxed) {
                    if !reached {
                        return None;
                    }
                    if earlier {
                        ready.shorten(file, before, text)?;
                    }
                    return Some((pass, ready));
                }
                // No bytes of this revision have been supplied to TeX.
                pass.put_back(ready);
            }
            if stop.load(Ordering::Relaxed) {
                if speculative {
                    keep(pass);
                } else {
                    self.first.lock().unwrap().get_or_insert(pass);
                }
            }
            None
        });
        let (folder, mut figures) = match &mut paused {
            Some((_, ready)) => (ready.folder.clone(), std::mem::take(&mut ready.figures)),
            None if stop.load(Ordering::Relaxed) => anyhow::bail!("superseded"),
            None if speculative => anyhow::bail!("prediction superseded"),
            None => workspace(doc, &self.root, &self.main, None, stop)?,
        };
        let work = folder.path();
        let source = work.join(&self.main);
        let pdf = work.join(".lowerleaf").join(main).with_extension("pdf");
        let advanced = paused
            .as_ref()
            .is_some_and(|(pass, _)| pass.advanced.is_some());
        if file != self.main && !advanced {
            let target = work.join(file);
            ensure!(
                fs::read(&target)? == before.as_bytes(),
                "early source write"
            );
            fs::write(target, text)?;
        }
        if !advanced {
            offpage::restore(
                &mut figures,
                &doc.inputs,
                &self.root,
                work,
                offpage::suitable(text).then(|| doc.page_pictures(page)),
                stop,
            )?;
        }
        let confirming = replay.is_some();
        let mut changed_labels = confirming;
        let mut expected = if let Some(next) = replay {
            // The speculative engine had these inputs from launch. A
            // sequential confirmation inherits the original preamble.
            if !speculative {
                ensure!(!advanced, "auxiliary replay after first read");
                install_labels(work, auxiliary, &next)?;
            }
            Arc::unwrap_or_clone(next)
        } else {
            auxiliary.clone()
        };
        if !confirming
            && !advanced
            && let Some(bytes) = expected.get_mut(&name)
            && let Some(next) = caption
        {
            let target = work.join(".lowerleaf").join(name);
            ensure!(fs::read(&target)? == *bytes, "early auxiliary write");
            fs::write(target, &next)?;
            *bytes = next;
            changed_labels = true;
        }
        // A long edit can move labels. Avoid encoding the pictures we
        // kept for this page twice while its references are settling.
        let reflow = paused.is_none()
            && !changed_labels
            && !text.contains("draftmode")
            && spans_line(doc, before.chars().count().abs_diff(text.chars().count()));
        let predicted = if reflow && let Some(next) = doc.prediction(file, &expected) {
            for (path, data) in &next {
                if expected[path] != *data {
                    fs::write(work.join(".lowerleaf").join(path), data)?;
                }
            }
            expected = next;
            true
        } else {
            false
        };
        let figures = paused
            .as_ref()
            .and_then(|(_, r)| r.cached.clone())
            .unwrap_or_else(|| Arc::new(figures));
        let draft = reflow && !predicted && figures.len() < doc.recorded_png.len();
        let started = Instant::now();
        let run = |draft| -> Result<()> {
            let cmd = engine(
                &doc.inputs,
                work,
                &self.main,
                if draft { Mode::Draft } else { Mode::Full },
                Some(doc),
            )?;
            drain(cmd, std::process::Stdio::null(), stop, 90)
        };
        let split = paused.is_some();
        let mut requested = None;
        let mut recycle = None;
        let mut measured = None;
        if let Some((pass, mut ready)) = paused {
            #[cfg(test)]
            let resumed = ready.prefix;
            let advances = ready.advances;
            let again = ready.cached.is_some();
            if again {
                // A retained proof already passed this check. Superseded
                // runs and a new label replay still need the recorder.
                if ready.proof.is_none() || changed_labels {
                    check_split(
                        &pdf,
                        &self.main,
                        file,
                        !figures.is_empty(),
                        changed_labels,
                        advances,
                    )?;
                }
                let old = auxiliary_state(&pdf).context("prior run")?;
                ensure!(old.keys().eq(expected.keys()), "output set");
                let completed = if file != self.main || preview_ended(&pdf)? {
                    None
                } else {
                    Some((fs::read_to_string(&source)?, Flow::read(&work.join(MARK))))
                };
                // Until reset the entire old workspace can be handed back.
                // Once it starts, finish the hand-off to TeX before cancelling.
                if stop.load(Ordering::Relaxed) {
                    keep(pass.cache(ready, &figures));
                    anyhow::bail!("superseded");
                }
                ready.reset(doc, &pdf, &work.join(file), &old)?;
                if let Some((source, flow)) = completed {
                    ready.run = Some(Arc::new(TrialRun {
                        source,
                        flow,
                        output: old,
                    }));
                }
            }
            if advanced {
                ready.append(file, text)?;
            } else {
                ready.append(&self.main, body)?;
            }
            ready.wake();
            if again {
                ready.resume.write_all(b"r\n")?;
            }
            let prior = ready
                .run
                .as_ref()
                .and_then(|r| r.flow.point(page, &r.source, text));
            if prior.is_some() {
                measured = ready.run.clone();
            }
            let point = prior.or_else(|| {
                if changed_labels {
                    None
                } else {
                    doc.flow.point(page, before, text)
                }
            });
            if file == self.main
                && let Some((last, state, reads)) = point
                && last + 1 < doc.pages.len()
                && fs::File::create_new(work.join(READS))
                    .and_then(|mut f| f.write_all(reads.as_bytes()))
                    .is_ok()
            {
                ready.reads = true;
                writeln!(ready.resume, "@{state}")?;
                requested = Some(last);
            } else {
                ready.resume.write_all(b"\n")?;
            }
            if (!changed_labels || speculative)
                && advanced
                && ready
                    .session
                    .as_ref()
                    .and_then(session::Session::prefix)
                    .is_some_and(|n| n <= ready.prefix && before.is_char_boundary(n))
            {
                if let Err(e) = ready.finished(stop) {
                    if stop.load(Ordering::Relaxed) {
                        keep(pass.cache(ready, &figures));
                    } else if !speculative {
                        self.refill(doc, file, text, page, !editing_caption);
                    }
                    return Err(e);
                }
                recycle = Some((pass, ready));
            } else {
                drop(ready.resume);
                // The next edit can arrive before this pass finishes. Prepare
                // the unchanged prefix of the displayed edition in parallel.
                if !speculative && (!confirming || doc.driver == "-pdf") {
                    // A confirmation has already consumed its own header.
                    // The next first pass may read through the current paragraph
                    // even if this save is superseded before confirmation ends.
                    self.refill(doc, file, text, page, confirming && !editing_caption);
                }
                // After an actual TeX error the old references still apply.
                // A superseded edit leaves the header for its successor.
                receive(&ready.done, stop)?.inspect_err(|_| {
                    if !speculative {
                        self.refill(doc, file, text, page, !editing_caption);
                    }
                })?;
            }
            let read_pdf = check_split(
                &pdf,
                &self.main,
                file,
                !figures.is_empty(),
                changed_labels,
                advances,
            )?;
            if let Some((pass, ready)) = &mut recycle {
                // Before first shipout the scratch name still points at
                // the preceding edition. Never carry that link forward.
                pass.detached =
                    !read_pdf && ready.session.as_ref().is_some_and(|s| s.writing(&pdf));
            }
            #[cfg(test)]
            if advanced {
                eprintln!("standby: resumed at byte {resumed}");
            }
        } else {
            fs::write(&source, body)?;
            run(draft)?;
        }
        let mut first = auxiliary_state(&pdf).context("unavailable state")?;
        let partial = requested.is_some() && preview_ended(&pdf)?;
        let mut changed_after_cut = false;
        if partial {
            let (trace, previous, output) = measured
                .as_deref()
                .map_or((doc.flow.as_ref(), before.as_str(), &expected), |run| {
                    (&run.flow, run.source.as_str(), &run.output)
                });
            ensure!(
                trace.same_program(previous, text, &Flow::read(&work.join(MARK))),
                "edited tokens not direct text"
            );
            ensure!(
                first.keys().eq(output.keys())
                    && first.iter().all(|(k, v)| output[k].starts_with(v)),
                "changed prefix"
            );
            if *output != expected {
                changed_after_cut = true;
                first = output.clone();
            }
            #[cfg(test)]
            eprintln!("standby: finished prefix at {}", requested.unwrap() + 1);
        }
        let mut repeat = draft;
        if predicted {
            let actual = doc.confirmed(file, text, started.elapsed(), stop)?;
            #[cfg(test)]
            eprintln!(
                "standby: predicted references matched {}",
                actual == expected
            );
            if actual != expected {
                // The speculation may have been stable but on the wrong
                // page. Restart from the real inputs to the full pass.
                ensure!(layout_change(&expected, &first), "needs external tools");
                for (path, data) in &actual {
                    fs::write(work.join(".lowerleaf").join(path), data)?;
                }
                fs::copy(&doc.pdf, &pdf)?;
                first = actual;
                repeat = true;
            }
        }
        if (!partial || changed_after_cut) && (repeat || first != expected) {
            ensure!(layout_change(&expected, &first), "needs external tools");
            ensure!(!confirming, "still changing");
            if split {
                let reusable = recycle.is_some();
                if let Some((pass, ready)) = recycle.take() {
                    keep(pass.cache(ready, &figures));
                }
                let first = Arc::new(first);
                if doc.driver == "-pdf" && !editing_caption {
                    let matched = match guess {
                        Some((prior, rx)) if prior == first => receive(&rx, stop)?.ok(),
                        _ => None,
                    };
                    if let Some(start) = prefix(&doc.inputs.texts[&self.main])
                        && self
                            .moved
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_none_or(|p| p.state != first)
                    {
                        let mut pass = self.launch(doc.clone(), start, Some(first.clone()));
                        self.advance(&mut pass, doc, file, text, page);
                        if reusable && matched.is_none() && !stop.load(Ordering::Relaxed) {
                            return self.prove(
                                doc,
                                file,
                                text,
                                page,
                                stop,
                                Stage::Predicted(first, pass),
                            );
                        }
                        let mut slot = self.moved.lock().unwrap();
                        if slot.as_ref().is_none_or(|p| p.state != first) {
                            *slot = Some(Forecast {
                                file: file.to_owned(),
                                state: first.clone(),
                                pass,
                            });
                        }
                    }
                    if let Some(proof) = matched {
                        #[cfg(test)]
                        eprintln!("standby: matched concurrent replay");
                        self.refill(doc, file, text, page, true);
                        return Ok(proof);
                    }
                }
                ensure!(!stop.load(Ordering::Relaxed), "superseded");
                #[cfg(test)]
                eprintln!("standby: reusing preamble with updated labels");
                return self.prove(doc, file, text, page, stop, Stage::Confirm(first));
            }
            ensure!(!stop.load(Ordering::Relaxed), "superseded");
            // Consume the new references in their actual order. The first pass
            // can have the right labels but still show their previous values.
            fs::write(&source, body)?;
            if !draft && doc.driver != "-pdf" {
                let ext = if cfg!(windows) && doc.driver == "-xelatex" {
                    "xdv"
                } else {
                    "pdf"
                };
                fs::remove_file(pdf.with_extension(ext))?;
            }
            #[cfg(test)]
            eprintln!("standby: confirming references");
            run(false)?;
            ensure!(
                auxiliary_state(&pdf).as_ref() == Some(&first),
                "still changing"
            );
        }
        if doc.driver == "-pdf" {
            crate::typeset::compiler::require_pdf_output(&pdf)?;
        }
        if !partial {
            settled(&pdf, false)?;
        }
        // The first XeTeX pass can move labels or be overtaken by the
        // next edit. Only convert the XDV this proof will actually show.
        #[cfg(windows)]
        if doc.driver == "-xelatex" {
            ensure!(!stop.load(Ordering::Relaxed), "superseded");
            let mut cmd = crate::typeset::texlive::xdv_preview();
            crate::typeset::texlive::rungs(&mut cmd, &doc.inputs);
            let output = pdf.strip_prefix(work)?;
            cmd.current_dir(work)
                .args(["-E", "-q", "-o"])
                .arg(output)
                .arg(output.with_extension("xdv"));
            drain(cmd, std::process::Stdio::null(), stop, 90)?;
        }
        let dir = Arc::new(keep_pdf(&pdf)?);
        if let Some((pass, mut ready)) = recycle {
            ready.proof = Some(dir.clone());
            keep(pass.cache(ready, &figures));
        }
        if !speculative && !stop.load(Ordering::Relaxed) {
            // Another keystroke in this caption needs its own list entry
            // before TeX reads the auxiliary file at begin-document.
            self.refill(doc, file, text, page, !editing_caption);
        }
        Ok(Proof {
            dir,
            through: requested.filter(|_| partial),
            figures,
            scaled: &self.scaled,
        })
    }
}

fn recorded_inputs(recorder: &str) -> impl Iterator<Item = &Path> {
    recorder
        .lines()
        .filter_map(|s| s.strip_prefix("INPUT ").map(Path::new))
}

fn check_split(
    pdf: &Path,
    main: &Path,
    file: &Path,
    figures: bool,
    changed_labels: bool,
    advances: usize,
) -> Result<bool> {
    // The main file is temporarily split. A second open could expose
    // our marker or a truncated body to a macro that inspects the source.
    let recorder = fs::read_to_string(pdf.with_extension("fls"))?;
    let mut resumed = false;
    let mut opened = false;
    let mut read = file == main;
    let mut count = 0;
    let output = pdf.file_name().context("PDF")?;
    let mut read_pdf = false;
    for p in recorded_inputs(&recorder) {
        let Some(name) = p.file_name() else { continue };
        if name.eq_ignore_ascii_case(output) {
            read_pdf = true;
        } else if name == MARK {
            if resumed {
                ensure!(read && count < advances, "marker read");
                count += 1;
            }
            resumed = true;
        } else if figures && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
            ensure!(resumed, "early image read");
        } else if name.eq_ignore_ascii_case(main.file_name().context("main")?) {
            ensure!(!opened && !resumed, "main source reread");
            opened = true;
        } else if file != main && name.eq_ignore_ascii_case(file.file_name().unwrap()) {
            // A package can load a chapter before the body via a macro.
            ensure!(resumed, "early source read");
            read |= p.ends_with(file);
        } else if changed_labels
            && p.extension().is_some_and(|ext| {
                ["aux", "toc", "lof", "lot", "out"]
                    .iter()
                    .any(|s| ext.eq_ignore_ascii_case(s))
            })
        {
            ensure!(resumed, "early auxiliary read");
        }
    }
    ensure!(
        opened && resumed && read && count == advances,
        "missing source read"
    );
    #[cfg(test)]
    if advances > 0 && file != main {
        eprintln!("standby: chapter resumed");
    }
    Ok(read_pdf)
}

#[cfg(windows)]
#[test]
fn a_resumed_opening_must_match_the_current_labels_and_artwork() -> Result<()> {
    let scratch = tempdir()?;
    let work = scratch.path().join("source");
    let out = work.join(".lowerleaf");
    fs::create_dir_all(out.join("chapter"))?;
    let main = Path::new("main.tex");
    fs::write(work.join(main), "Text")?;
    for name in ["first.png", "later.png"] {
        fs::write(work.join(name), [])?;
    }
    let inputs = Inputs::read(&work, main)?;
    fs::write(
        out.join("main.fls"),
        "INPUT ./first.png\nINPUT ./later.png\n",
    )?;
    fs::write(out.join("main.aux"), r"\@input{chapter/a.aux}")?;
    let labels = out.join("chapter/a.aux");
    fs::write(&labels, r"\newlabel{a}{{1}{2}}")?;
    let read =
        || Opening::read(&inputs, &PassFiles::read(&out.join("main.pdf"))).context("opening");
    let saved = read()?;
    ensure!(saved.images.len() == 2);
    ensure!(saved == read()?);
    fs::write(&labels, r"\newlabel{a}{{1}{3}}")?;
    ensure!(saved != read()?);
    fs::write(&labels, r"\newlabel{a}{{1}{2}}")?;
    ensure!(saved == read()?);
    fs::write(out.join("main.fls"), "INPUT ./first.png\n")?;
    ensure!(saved != read()?);
    Ok(())
}

// A new revision may start from a previous draft during the final pass.
// Only the current driver's snapshot can authorize showing that result.
#[cfg(windows)]
#[derive(PartialEq)]
pub(in crate::typeset) struct Opening {
    state: Auxiliary,
    images: Recorded,
}

#[cfg(windows)]
impl Opening {
    pub(in crate::typeset) fn read(inputs: &Inputs, pass: &PassFiles) -> Option<Self> {
        let state = pass.auxiliary.clone()?;
        let images = recorded_png(&pass.recorder, "-pdf", inputs);
        (!images.is_empty()).then_some(Self { state, images })
    }

    pub(in crate::typeset) fn cover(
        &self,
        inputs: &Inputs,
        root: &Path,
        main: &Path,
        stop: &AtomicBool,
    ) -> Result<crate::typeset::compiler::Cover> {
        let scratch = tempdir()?;
        let work = scratch.path();
        let out = work.join(".lowerleaf");
        let pdf = out
            .join(main.file_name().context("main")?)
            .with_extension("pdf");
        write_auxiliary(&out, &self.state, stop)?;
        let figures = offpage::mirror(inputs, &self.images, root, work, true, stop)?;
        ensure!(!figures.is_empty());
        let log = tempfile::NamedTempFile::new()?;
        let cmd = engine(inputs, work, main, Mode::Checked, None)?;
        crate::typeset::process::check_progress(cmd, stop, 90, Some(log.as_file()), || true)?;
        ensure!(crate::typeset::compiler::unobserved(&log, main));
        ensure!(
            auxiliary_state(&pdf).as_ref() == Some(&self.state),
            "still changing"
        );
        settled(&pdf, true)?;
        let check = offpage::checker(&pdf)?;
        // Use the actual page resources for the cover and all later pages.
        // A filename early in the log need not mean it appears on page one.
        let path = move |pdf: &Path, page, stop: &AtomicBool| {
            if check(page, &figures).is_ok() {
                return Ok(pdf.to_owned());
            }
            offpage::resolve(pdf, None, page, &figures, stop).map(|(path, _)| path)
        };
        let mut cover = Edition::cover(&path(&pdf, 0, stop)?, stop)?;
        // The proof and the original PNGs outlive the mirrored project.
        if let Ok(dir) = keep_pdf(&pdf) {
            cover.read = Some(Box::new(move |first, page, stop| {
                let pdf = dir.path().join("draft.pdf");
                Edition::preview_span(&path(&pdf, page, stop)?, first, page, stop)
            }));
        }
        Ok(cover)
    }
}

fn preview_ended(pdf: &Path) -> Result<bool> {
    let bytes = fs::read(pdf.with_extension("log"))?;
    let log = String::from_utf8_lossy(&bytes);
    let Some((before, _)) = log.split_once("Lowerleaf: matched preview boundary") else {
        return Ok(false);
    };
    check_log(before, false)?;
    Ok(true)
}

fn settled(pdf: &Path, opening: bool) -> Result<()> {
    // A legacy TeX font can put non-UTF-8 bytes in the warning text.
    // The diagnostics checked below are all ASCII.
    let bytes = fs::read(pdf.with_extension("log"))?;
    let log = String::from_utf8_lossy(&bytes);
    check_log(&log, opening)
}

fn check_log(log: &str, opening: bool) -> Result<()> {
    // A warm proof has consumed the labels it reproduced. A reference
    // can remain undefined in the finished manuscript. On a cold open
    // external tools may still supply it.
    let rerun = [
        "Rerun to get",
        "Please (re)run",
        "Label(s) may have changed",
        "undefined citations",
    ]
    .iter()
    .any(|s| log.contains(s))
        || (opening && log.contains("undefined references"));
    ensure!(!rerun, "unsettled");
    Ok(())
}

#[test]
fn missing_glyph_does_not_request_a_rerun() -> Result<()> {
    let dir = tempdir()?;
    let pdf = dir.path().join("sample.pdf");
    let log = pdf.with_extension("log");
    let missing = b"Missing character: There is no \xff in font cmr10!\n";
    fs::write(&log, missing)?;
    settled(&pdf, true)?;
    fs::write(&log, b"LaTeX Warning: There were undefined references.\n")?;
    settled(&pdf, false)?;
    assert!(settled(&pdf, true).is_err());
    fs::OpenOptions::new()
        .append(true)
        .open(log)?
        .write_all(b"Label(s) may have changed. Rerun to get cross-references right.\n")?;
    assert!(settled(&pdf, false).is_err());
    Ok(())
}

// A new pass can resolve numbering or a list, but not rebuild an index
// or bibliography. Keep citation and inclusion records in order.
fn layout_change(previous: &Auxiliary, next: &Auxiliary) -> bool {
    // BibTeX reads four commands at the start of a line. Preserve their
    // order and any ^^ escapes in the control data. TeX itself
    // must still consume and reproduce the entire new auxiliary state.
    fn external(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
        bytes.split(|&c| matches!(c, b'\r' | b'\n')).filter(|line| {
            line.starts_with(br"\citation{")
                || line.starts_with(br"\bibdata{")
                || line.starts_with(br"\bibstyle{")
                || line.starts_with(br"\@input{")
                || line.windows(2).any(|s| s == b"^^")
        })
    }
    previous.keys().eq(next.keys())
        && previous.iter().all(|(name, before)| {
            let after = &next[name];
            before == after
                || match name.extension().and_then(|s| s.to_str()) {
                    Some("aux") => external(before).eq(external(after)),
                    Some("lof" | "lot" | "toc" | "out") => true,
                    _ => false,
                }
        })
}

#[test]
fn a_private_pass_can_replay_tex_records_but_not_bibliography_changes() {
    let state = |s: &str| Auxiliary::from([(PathBuf::from("chapter.aux"), s.as_bytes().to_vec())]);
    let one = state("\\citation{a}\n\\customlabel{1}\n\\citation{b}\n");
    let two = state("\\customlabel{2}\n\\citation{a}\n\\citation{b}\n");
    assert!(layout_change(&one, &two));
    assert!(!layout_change(
        &one,
        &state("\\citation{b}\n\\citation{a}\n")
    ));
    for line in [
        r"\@input{chapter.aux}",
        r"\bibdata{books}",
        r"\bibstyle{plain}",
        r"\citation{c}",
        r"^^5cbibdata{alt}",
    ] {
        assert!(!layout_change(&state(""), &state(line)), "{line}");
    }
    // BibTeX accepts a lone carriage return as a line break too.
    for newline in ["\r", "\r\n", "\n"] {
        let records = |key: &str| state(&format!("\\relax{newline}\\citation{{{key}}}\n"));
        assert!(!layout_change(&records("a"), &records("b")));
    }
    let mut index = one.clone();
    index.insert("main.idx".into(), b"term".to_vec());
    assert!(!layout_change(&one, &index));
    let mut modified = index.clone();
    modified.get_mut(Path::new("main.idx")).unwrap().push(b'2');
    assert!(!layout_change(&index, &modified));
}

// Use one printed line from this manuscript as a rough unit of reflow.
// A misprediction costs a draft pass. Only the full compiler decides convergence.
#[cfg(windows)]
pub(in crate::typeset) fn draft_edit(doc: &Edition, inputs: &Inputs, main: &Path) -> bool {
    if doc.recorded_png.is_empty() || doc.reads_file_details {
        return false;
    }
    if caption_pass(doc, inputs, main) {
        return true;
    }
    let delta = doc
        .inputs
        .texts
        .iter()
        .filter(|(p, _)| crate::project::is_tex(p))
        .filter_map(|(p, before)| {
            let after = inputs.texts.get(p)?;
            (before != after).then(|| before.chars().count().abs_diff(after.chars().count()))
        })
        .max()
        .unwrap_or(0);
    spans_line(doc, delta)
}

fn spans_line(doc: &Edition, delta: usize) -> bool {
    if delta == 0 {
        return false;
    }
    let (mut chars, mut rows) = (0usize, 0usize);
    for page in &doc.pages {
        for line in page
            .words
            .chunk_by(|a, b| (a.block, a.row) == (b.block, b.row))
        {
            chars += line.iter().map(|w| w.text.chars().count()).sum::<usize>() + line.len() - 1;
            rows += 1;
        }
    }
    rows > 0 && delta >= chars.div_ceil(rows)
}

// A changed caption that actually occurs in the auxiliary records normally
// needs another pass, even for a single word.
#[cfg(windows)]
pub(in crate::typeset) fn caption_pass(doc: &Edition, inputs: &Inputs, main: &Path) -> bool {
    if main.components().count() != 1
        || doc
            .inputs
            .texts
            .iter()
            .any(|(p, t)| p != main && inputs.texts.get(p) != Some(t))
    {
        return false;
    }
    let key = main.with_extension("aux");
    doc.auxiliary
        .as_ref()
        .and_then(|files| files.get(&key))
        .is_some_and(|aux| caption_aux(&doc.inputs.texts[main], &inputs.texts[main], aux).is_some())
}

// A caption can be repeated in the list-of-figures entry and in the title
// field of a label. Predict only the literal text. Page numbers, links and
// every other byte must still be reproduced by the real engine.
fn caption_aux(before: &str, after: &str, previous: &[u8]) -> Option<Vec<u8>> {
    let (change, _) = mapping::changed_bytes(before, after);
    let command = r"\caption{";
    let start = before[..change.start].rfind(command)? + command.len();
    let (old_body, end) = before[start..].split_once('}')?;
    let (new_body, rest) = after.get(start..)?.split_once('}')?;
    if end != rest || old_body == new_body {
        return None;
    }
    // The mouth folds source line endings and indentation into a single
    // space. The next native pass must reproduce the entire record.
    let join = |s: &str| s.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
    let (a, b) = (join(old_body), join(new_body));
    let (a, b) = (a.as_str(), b.as_str());
    if a == b
        || a.contains(['\\', '{', '%', '#', '&', '$', '^', '_', '~'])
        || b.contains(['\\', '{', '%', '#', '&', '$', '^', '_', '~'])
        || a.ends_with('.') != b.ends_with('.')
    {
        return None;
    }
    let (old, new) = (
        a.strip_suffix('.').unwrap_or(a),
        b.strip_suffix('.').unwrap_or(b),
    );
    if old.trim().is_empty() || new.trim().is_empty() {
        return None;
    }
    let title = format!("}}{{{old}}}{{");
    let mut updated = String::new();
    let mut count = 0;
    // Several subfigures may have the same title. Only an adjacent
    // source label distinguishes which pair of entries to change.
    let label = end
        .trim_start()
        .strip_prefix(r"\label{")
        .and_then(|s| s.split_once('}'))
        .map(|(key, _)| key)
        .filter(|key| !key.is_empty() && !key.contains(['\\', '{']));
    let mut pair = (0, 0);
    for line in std::str::from_utf8(previous).ok()?.split_inclusive('\n') {
        if line.starts_with(r"\@writefile{lof}{\contentsline {figure}")
            || line.starts_with(r"\@writefile{lot}{\contentsline {table}")
        {
            count += line.matches(a).count();
            updated.push_str(&line.replace(a, b));
        } else if let Some(rest) = line.strip_prefix(r"\newlabel{")
            && line.contains(&title)
            && let Some((key, _)) = rest.split_once('}')
            && label.is_none_or(|name| name == key || key.strip_prefix("sub@") == Some(name))
        {
            if label == Some(key) {
                pair.0 += 1;
            } else if label.is_some() {
                pair.1 += 1;
            }
            updated.push_str(&line.replace(&title, &format!("}}{{{new}}}{{")));
        } else {
            updated.push_str(line);
        }
    }
    // A subcaption may be omitted from the list but still have a label
    // and a companion sub@ label. Require the matching pair.
    (count == 1 || (count == 0 && pair == (1, 1))).then(|| updated.into_bytes())
}

#[test]
fn long_and_short_caption_records_require_a_unique_entry() {
    for text in ["Hi".to_owned(), "Caption text ".repeat(500)] {
        let old = format!(r"\caption{{{text}.}}");
        let new = r"\caption{Change.}";
        let aux = format!(r"\@writefile{{lof}}{{\contentsline {{figure}}{{{text}.}}}}");
        let next = caption_aux(&old, new, aux.as_bytes()).unwrap();
        assert_eq!(next, aux.replace(&text, "Change").as_bytes());
        assert!(caption_aux(&old, new, format!("{aux}\n{aux}").as_bytes()).is_none());
    }
}

#[test]
fn wrapped_caption_uses_the_text_written_by_tex() {
    let old = "\\caption{实验结果 A\n  before.}";
    let new = "\\caption{实验结果 B\n  after.}";
    let aux = r"\@writefile{lof}{\contentsline {figure}{实验结果 A before.}}";
    assert_eq!(
        caption_aux(old, new, aux.as_bytes()).unwrap(),
        aux.replace("A before", "B after").as_bytes()
    );
    assert!(caption_aux(old, &new.replace("after", "\\myvalue"), aux.as_bytes()).is_none());
}

const MARK: &str = "lowerleaf-body.tmp";
const READS: &str = "lowerleaf-reads.tmp";

fn install_labels(work: &Path, expected: &Auxiliary, next: &Auxiliary) -> Result<()> {
    for (file, data) in next {
        if expected[file] != *data {
            let target = work.join(".lowerleaf").join(file);
            ensure!(
                fs::read(&target)? == expected[file],
                "early auxiliary write"
            );
            fs::write(target, data)?;
        }
    }
    Ok(())
}

fn write_auxiliary(out: &Path, files: &Auxiliary, stop: &AtomicBool) -> Result<()> {
    for (file, data) in files {
        ensure!(!stop.load(Ordering::Relaxed));
        let path = out.join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
    }
    Ok(())
}

// The private pdfTeX detaches the scratch name just before opening its
// output. Deny writes to the shared proof even on cancellation or error.
struct Workspace {
    directory: TempDir,
    _previous: Option<fs::File>,
}

impl Workspace {
    fn path(&self) -> &Path {
        self.directory.path()
    }
}

pub(in crate::typeset) fn previous_pdf(from: &Path, to: &Path) -> Result<Option<fs::File>> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        if crate::typeset::texlive::pdftex().is_some()
            && let Ok(reader) = fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
                .open(from)
            && fs::hard_link(from, to).is_ok()
        {
            return Ok(Some(reader));
        }
    }
    fs::copy(from, to)?;
    Ok(None)
}

fn workspace(
    doc: &Edition,
    root: &Path,
    main: &Path,
    labels: Option<&Auxiliary>,
    stop: &AtomicBool,
) -> Result<(Arc<Workspace>, Vec<offpage::Omitted>)> {
    let directory = tempdir()?;
    let work = directory.path();
    #[cfg(windows)]
    {
        use crate::platform::windows::{available_memory, free_space};
        // A speculative TeX process and the next full build can overlap.
        // Reserve both using the last measured job, not the archive size.
        if let Some(free) = available_memory() {
            ensure!(
                doc.tex_peak <= free / 2,
                "memory needed for full compilation"
            );
        }
        if let Some(free) = free_space(work) {
            let inputs = doc
                .inputs
                .paths()
                .filter(|path| !doc.recorded_png.contains_key(path.as_path()))
                .map(|path| {
                    doc.inputs
                        .asset_size(path)
                        .unwrap_or_else(|| doc.inputs.texts[path].len() as u64)
                })
                .sum::<u64>();
            ensure!(
                free.saturating_sub(inputs) / 2 >= doc.pdf.metadata()?.len(),
                "space needed for full compilation"
            );
        }
    }
    let out = work.join(".lowerleaf");
    fs::create_dir(&out)?;
    let previous = if doc.driver == "-pdf" {
        previous_pdf(
            &doc.pdf,
            &out.join(main.file_name().context("main")?)
                .with_extension("pdf"),
        )?
    } else {
        None
    };
    write_auxiliary(
        &out,
        labels.or(doc.auxiliary.as_ref()).context("auxiliary")?,
        stop,
    )?;
    ensure!(!stop.load(Ordering::Relaxed));
    let figures = offpage::mirror(&doc.inputs, &doc.recorded_png, root, work, false, stop)?;
    for (name, cache) in &doc.converted {
        let file = cache.path().join("figure.pdf");
        ensure!(!stop.load(Ordering::Relaxed));
        fs::copy(file, work.join(name))?;
    }
    let folder = Workspace {
        directory,
        _previous: previous,
    };
    Ok((Arc::new(folder), figures))
}

fn prepare(
    doc: &Edition,
    root: &Path,
    main: &Path,
    prefix: usize,
    labels: Option<&Auxiliary>,
    stop: &AtomicBool,
    tx: mpsc::Sender<Ready>,
    armed: Arc<AtomicBool>,
) -> Result<()> {
    let (folder, figures) = workspace(doc, root, main, labels, stop)?;
    let work = folder.path();
    let source = work.join(main);
    let before = &doc.inputs.texts[main];
    let header = &before[..prefix];
    // Pause before LaTeX reads the label table, on the original source line.
    let mut marker = fs::File::create_new(work.join(MARK))?;
    let mode = if doc.driver == "-lualatex" && !chapter_pause(doc) {
        marker.write_all(include_bytes!("standby/read.lua"))?;
        fs::write(&source, header)?;
        Mode::Lua(header.lines().count())
    } else {
        marker.write_all(b"\\endinput\n")?;
        if line_pause(doc) {
            fs::write(&source, header)?;
        } else {
            pause(&mut fs::File::create(&source)?, header)?;
        }
        if chapter_pause(doc) {
            Mode::Session
        } else {
            Mode::Full
        }
    };
    drop(marker);
    ensure!(!stop.load(Ordering::Relaxed));
    let (input, resume) = std::io::pipe()?;
    let (done, rx) = mpsc::channel();
    let (session, monitor) = if matches!(mode, Mode::Session) {
        let file = work
            .join(".lowerleaf")
            .join(main.file_name().context("main")?)
            .with_extension("pdf");
        let (session, monitor) = session::pair(file, armed);
        (Some(session), Some(monitor))
    } else {
        (None, None)
    };
    tx.send(Ready {
        session,
        reads: false,
        run: None,
        proof: None,
        folder: folder.clone(),
        root: root.to_owned(),
        prefix,
        checkpoint_line: None,
        advances: 0,
        figures,
        resume,
        done: rx,
        cached: None,
    })
    .map_err(|_| anyhow::anyhow!("released"))?;
    let mut cmd = engine(&doc.inputs, work, main, mode, Some(doc))?;
    #[cfg(windows)]
    if doc.driver != "-pdf" && chapter_pause(doc) {
        cmd.env(
            "LOWERLEAF_INPUT",
            location(&source, header.lines().count())?,
        );
    }
    if doc.driver == "-pdf" && line_pause(doc) {
        cmd.env("LOWERLEAF_STANDBY", READS)
            .env("LOWERLEAF_LINE", header.lines().count().to_string());
    }
    let proof = if let Some(monitor) = monitor {
        monitor.run(cmd, input.into(), stop)
    } else {
        drain(cmd, input.into(), stop, 90)
    };
    let _ = done.send(proof);
    Ok(())
}

enum Mode {
    Full,
    Session,
    Checked,
    Draft,
    Lua(usize),
}

fn engine(
    inputs: &Inputs,
    work: &Path,
    main: &Path,
    mode: Mode,
    _edition: Option<&Edition>,
) -> Result<std::process::Command> {
    let program = match inputs.driver(main) {
        "-pdf" => "pdflatex",
        "-xelatex" => "xelatex",
        _ => "lualatex",
    };
    let mut cmd = crate::typeset::preview_command(program);
    #[cfg(windows)]
    if program == "pdflatex"
        && let Some(writer) = crate::typeset::texlive::pdftex()
    {
        cmd = writer.preview(matches!(mode, Mode::Session));
        if let Some(doc) = _edition {
            let file = work
                .join(".lowerleaf")
                .join(main.file_name().context("main")?);
            cmd.env("LOWERLEAF_PREVIOUS_PDF", &doc.pdf)
                .env("LOWERLEAF_PREVIEW_PDF", file.with_extension("pdf"));
        }
        if let Some(groups) = _edition.and_then(|doc| doc.groups.as_ref()) {
            groups.attach(&mut cmd);
        }
    } else if program == "xelatex" {
        if _edition.is_some() {
            cmd.arg("-no-pdf");
        } else {
            crate::typeset::texlive::rungs(&mut cmd, inputs);
        }
    }
    let name = main.to_str().context("file name")?.replace('\\', "/");
    match mode {
        Mode::Draft => {
            ensure!(program == "pdflatex");
            cmd.arg("-draftmode");
        }
        Mode::Lua(line) => {
            cmd.arg(format!("--lua=./{MARK}"))
                .env("LOWERLEAF_MAIN", &name)
                .env("LOWERLEAF_LINE", line.to_string());
        }
        Mode::Full | Mode::Session => {}
        Mode::Checked => {
            cmd.arg(crate::typeset::compiler::SEARCH_FILES);
        }
    }
    cmd.current_dir(work)
        .args([
            "-no-shell-escape",
            "-interaction=scrollmode",
            "-halt-on-error",
            "-file-line-error",
            "-synctex=-1",
            "-recorder",
            "-output-directory=.lowerleaf",
        ])
        // TeX treats the backslash in a Windows .\name as a control sequence.
        .arg(format!("./{name}"));
    Ok(cmd)
}

#[test]
fn an_input_before_the_body_needs_the_new_preamble() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let file = Path::new("defs.tex");
    fs::write(
        root.join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\input{defs}
\pagestyle{empty}
\begin{document}
\term\newpage New
\end{document}",
    )?;
    let data = "% shared\n\\def\\term{Old}\n";
    fs::write(root.join(file), data)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let expected = doc.raster(1, &stop)?;
    for focus in [true, false] {
        let warm = Warm::start(&doc, root, main, true).context("standby")?;
        if focus {
            warm.focus(file, 0);
        }
        let proof = warm.typeset(&doc, file, &data.replace("Old", "New"), 0, &stop)?;
        ensure!(proof.draw(&doc, 0, &stop)? == expected);
    }
    Ok(())
}

#[test]
fn lua_can_pause_before_a_line_inside_an_argument() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let before = r"% !TeX program = lualatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
Intro.\newpage
\newcommand{\place}[1]{#1}
\place{%
Old} line \the\inputlineno.
\newpage
New line 8.
\end{document}
";
    let text = before.replace("Old", "New");
    fs::write(root.join(main), before)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    ensure!(doc.driver == "-lualatex");
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let end = warm
        .checkpoint(&doc, main, 1, Some(&text))
        .context("no input line")?;
    assert_eq!(end, before.find("Old").unwrap());
    {
        let mut first = warm.first.lock().unwrap();
        let pass = first.as_mut().unwrap();
        pass.read_to(doc.clone(), main.to_owned(), main.to_owned(), end, 1);
        let mut ready = receive(&pass.ready, &stop)?;
        ensure!(ready.advances == 1 && ready.reached(main, None, &stop));
        assert_eq!(
            fs::read(ready.folder.path().join(main))?,
            &before.as_bytes()[..end]
        );
        let (send, rx) = mpsc::channel();
        send.send(ready).unwrap();
        pass.ready = rx;
    }
    let proof = warm.typeset(&doc, main, &text, 1, &stop)?;
    ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(2, &stop)?);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled pdfTeX and TeX Live"]
fn a_scrolling_pause_follows_the_open_chapter() -> Result<()> {
    use crate::typeset::Compiler;
    for program in ["pdflatex", "xelatex", "lualatex"] {
        let dir = tempdir()?;
        let root = dir.path();
        let main = Path::new("main.tex");
        let file = Path::new("second/chapter.tex");
        fs::create_dir(root.join("first"))?;
        fs::create_dir(root.join("second"))?;
        let source = r"% !TeX program = ENGINE
\documentclass{article}
\pagestyle{empty}
\begin{document}
\input{first/chapter}
\newpage
\input{second/chapter}
\newpage
\textbf{Opening middle New} line 4.
\end{document}
";
        fs::write(root.join(main), source.replace("ENGINE", program))?;
        fs::write(root.join("first/chapter.tex"), "One\ntwo\nthree\nfour\n")?;
        let before = "\\relax\r\n\\textbf{Opening\r\nmiddle\r\nOld} line \\the\\inputlineno.\r\n";
        fs::write(root.join(file), before)?;
        let stop = AtomicBool::new(false);
        let inputs = Arc::new(Inputs::read(root, main)?);
        let mut doc = Compiler::new()?.compile(root, main, inputs, &stop)?;
        // A reopened edition may have no recorded page boundaries.
        doc.flow = Default::default();
        let doc = Arc::new(doc);
        let warm = Warm::start(&doc, root, main, true).context("standby")?;
        let text = before.replace("Old", "New");
        let end = warm
            .checkpoint(&doc, file, 1, Some(&text))
            .context("checkpoint")?;
        ensure!(end == before.find("Old").unwrap(), "{program} chose {end}");
        for (n, end) in [before.find("\\textbf").unwrap(), end]
            .into_iter()
            .enumerate()
        {
            let mut first = warm.first.lock().unwrap();
            let pass = first.as_mut().unwrap();
            pass.read_to(doc.clone(), main.to_owned(), file.to_owned(), end, 1);
            let mut ready = receive(&pass.ready, &stop)?;
            ensure!(
                ready.advances == n + 1 && ready.reached(main, None, &stop),
                "{program} pause {n}"
            );
            ensure!(fs::read(ready.folder.path().join(file))? == &before.as_bytes()[..end]);
            let (send, rx) = mpsc::channel();
            send.send(ready).unwrap();
            pass.ready = rx;
        }
        let proof = warm.typeset(&doc, file, &text, 1, &stop)?;
        ensure!(
            proof.draw(&doc, 1, &stop)? == doc.raster(2, &stop)?,
            "{program} pixels"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires TeX Live"]
fn a_chapter_read_before_its_inclusion_sees_the_same_revision() -> Result<()> {
    for engine in ["pdflatex", "xelatex", "lualatex"] {
        let dir = tempdir()?;
        let root = dir.path();
        let main = Path::new("main.tex");
        let file = Path::new("part.tex");
        let source = r"% !TeX program = ENGINE
\documentclass{article}
\pagestyle{empty}
\newread\stream
\begin{document}
\openin\stream=part.tex
\read\stream to\first
\read\stream to\second
\closein\stream
\second\par
\input{part}
\newpage New.\par New.
\newpage Next.\par Next.
\end{document}
";
        fs::write(root.join(main), source.replace("ENGINE", engine))?;
        let old = "\\relax\nOld.\n";
        fs::write(root.join(file), old)?;
        let stop = AtomicBool::new(false);
        let inputs = Arc::new(Inputs::read(root, main)?);
        let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
        let warm = Warm::start(&doc, root, main, true).context("standby")?;
        for (word, page) in [("New", 1), ("Next", 2), ("Old", 0)] {
            warm.focus(file, 0);
            let proof = warm.typeset(&doc, file, &old.replace("Old", word), 0, &stop)?;
            ensure!(
                proof.draw(&doc, 0, &stop)? == doc.raster(page, &stop)?,
                "{engine}: {word}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires private XeTeX"]
fn a_chapter_pause_only_follows_compatible_editions() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let file = Path::new("part.tex");
    let stop = AtomicBool::new(false);
    fs::write(
        root.join(main),
        r"% !TeX program = xelatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
\input{part}
\newpage Last.
\end{document}
",
    )?;
    let compile = |source| -> Result<Edition> {
        fs::write(root.join(file), source)?;
        let inputs = Arc::new(Inputs::read(root, main)?);
        Compiler::new()?.compile(root, main, inputs, &stop)
    };
    let doc = Arc::new(compile("% header\nFirst.\n")?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    warm.focus(file, 0);
    {
        let mut first = warm.first.lock().unwrap();
        let pass = first.as_mut().unwrap();
        let mut ready = receive(&pass.ready, &stop)?;
        ensure!(ready.advances == 1 && ready.reached(main, None, &stop));
        pass.put_back(ready);
    }
    let mut next = Arc::new(compile("% header\nSecond.\n")?);
    let state = Arc::get_mut(&mut next)
        .unwrap()
        .auxiliary
        .replace(Auxiliary::new());
    ensure!(warm.follow(&next, file).is_none());
    Arc::get_mut(&mut next).unwrap().auxiliary = state;
    let changed = Arc::new(compile("% changed\nSecond.\n")?);
    ensure!(warm.follow(&changed, file).is_none());
    fs::write(root.join(file), "% header\nSecond.\n")?;
    let kept = warm.follow(&next, file).context("lost compatible pause")?;
    ensure!(warm.first.lock().unwrap().is_none());
    let proof = kept.typeset(&next, file, "% header\nLast.\n", 0, &stop)?;
    ensure!(proof.draw(&next, 0, &stop)? == next.raster(1, &stop)?);
    Ok(())
}

#[test]
fn chapter_pause_preserves_lines_and_discards_a_changed_prefix() -> Result<()> {
    chapter("xelatex", "-xelatex", "% title")?;
    chapter("pdflatex", "-pdf", r"\relax")?;
    chapter("lualatex", "-lualatex", "% title")
}

#[cfg(test)]
fn chapter(program: &str, driver: &str, first: &str) -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let file = Path::new("part/child.tex");
    fs::create_dir(root.join("part"))?;
    fs::write(
        root.join(main),
        r"% !TeX program = ENGINE
\documentclass{article}
\pagestyle{empty}
\begin{document}
\input{part/child}
\newpage New line 2.\label{last}
\newpage Page 3.
\end{document}
"
        .replace("ENGINE", program),
    )?;
    fs::write(root.join(file), format!("{first}\nOld line 2.\n"))?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    ensure!(doc.driver == driver);
    let expected = doc.raster(1, &stop)?;
    let in_chapter = |w: &Warm| {
        w.first
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|p| p.advanced.as_ref().map(|(path, _)| path.as_path()))
            == Some(file)
    };
    for title in [first, "% changed"] {
        let warm = Warm::start(&doc, root, main, true).context("standby")?;
        warm.focus(file, 0);
        let staged = chapter_pause(&doc);
        ensure!(in_chapter(&warm) == staged, "chapter pause for {program}");
        let next = format!("{title}\nNew line \\the\\inputlineno.\n");
        if title == first {
            // Hold the real preparation result until the first edit has
            // been cancelled. The next edit should still use that engine.
            let (send, held) = mpsc::channel();
            let pending = std::mem::replace(
                &mut warm.first.lock().unwrap().as_mut().unwrap().ready,
                held,
            );
            let ready = receive(&pending, &stop)?;
            ensure!(
                ready.advances == usize::from(staged),
                "unexpected chapter advance for {program}"
            );
            let cancelled = AtomicBool::new(false);
            thread::scope(|scope| {
                let job = scope.spawn(|| warm.typeset(&doc, file, &next, 0, &cancelled));
                while warm.first.lock().unwrap().is_some() && !job.is_finished() {
                    thread::yield_now();
                }
                cancelled.store(true, Ordering::Relaxed);
                assert!(job.join().unwrap().is_err());
            });
            ensure!(
                in_chapter(&warm) == staged,
                "abandoned preparation for {program}"
            );
            ensure!(send.send(ready).is_ok());
        }
        let proof = warm.typeset(&doc, file, &next, 0, &stop)?;
        ensure!(proof.draw(&doc, 0, &stop)? == expected);
        if title == first {
            ensure!(
                in_chapter(&warm) == staged,
                "chapter consumed for {program}"
            );
            let next = next.replace("New", "Old");
            let proof = warm.typeset(&doc, file, &next, 0, &stop)?;
            ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(0, &stop)?);
            // A page break moves the label. The second run must read
            // the new chapter verbatim, with no leftover pause.
            ensure!(in_chapter(&warm) == staged);
            let next = format!("{first}\nPage \\pageref{{last}}.\\newpage Again.\n");
            let proof = warm.typeset(&doc, file, &next, 0, &stop)?;
            ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(2, &stop)?);
        }
    }
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    warm.focus(file, 0);
    warm.focus(main, 0);
    ensure!(
        warm.first
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|p| p.advanced.is_none())
    );
    Ok(())
}

#[test]
fn a_saved_edit_does_not_require_an_injectable_begin_document_line() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("paper/main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}Old.\newpage
New.\end{document}
";
    fs::create_dir(root.join("paper"))?;
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let next = source.replace("Old", "New");
    let preview = warm
        .typeset(&doc, main, &next, 0, &stop)?
        .draw(&doc, 0, &stop)?;
    ensure!(preview == doc.raster(1, &stop)?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn mixed_images_keep_new_placement_and_decode_settings() -> Result<()> {
    use crate::typeset::{Compiler, texlive};
    use png::ColorType::{Grayscale, Rgb, Rgba};
    let dir = tempdir()?;
    let root = dir.path();
    for (name, color) in [
        ("gray.png", Grayscale),
        ("plot.png", Rgb),
        ("alpha.png", Rgba),
    ] {
        let mut enc = png::Encoder::new(fs::File::create(root.join(name))?, 193, 117);
        enc.set_color(color);
        let pixels: Vec<_> = (0..193 * 117 * color.samples())
            .map(|i| (i * 47) as u8)
            .collect();
        enc.write_header()?.write_image_data(&pixels)?;
    }
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\begin{document}
Intro.\newpage
\includegraphics[width=21mm,interpolate]{gray.png}
\includegraphics[width=24mm]{plot.png}
\includegraphics[width=26mm]{alpha.png}
\end{document}
";
    let stop = AtomicBool::new(false);
    let compile = |text: &str| -> Result<_> {
        fs::write(root.join(main), text)?;
        Compiler::new()?.compile(root, main, Arc::new(Inputs::read(root, main)?), &stop)
    };
    let doc = Arc::new(compile(source)?);
    let next = source
        .replace("21mm,interpolate", "19mm,angle=90")
        .replace("24mm", "24mm,interpolate,decodearray={1 0 0 1 1 0}");
    let reference = compile(&next)?.raster(1, &stop)?;
    ensure!(doc.raster(1, &stop)? != reference);
    fs::write(root.join(main), source)?;
    let warm = Warm::start(&doc, root, main, false).context("standby")?;
    let proof = warm.typeset(&doc, main, &next, 1, &stop)?;
    if texlive::rasterizer().is_some() {
        ensure!(proof.figures.len() == 3, "unused image binding");
    }
    ensure!(proof.draw(&doc, 1, &stop)? == reference);
    Ok(())
}

#[test]
fn a_turn_can_recover_two_same_size_transparent_figures_by_identity() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    for (name, rgb) in [("red", [240, 0, 16]), ("blue", [12, 48, 216])] {
        let mut data = Vec::new();
        for y in 0..1024 {
            for x in 0..1024 {
                data.extend_from_slice(&rgb);
                data.push((x ^ y) as u8);
            }
        }
        let mut png = png::Encoder::new(
            fs::File::create(root.join(format!("{name}.png")))?,
            1024,
            1024,
        );
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(&data)?;
    }
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\pagestyle{empty}
\begin{document}
Old.\newpage
\includegraphics[width=25mm]{red.png}
\includegraphics[width=25mm]{blue.png}\newpage
\includegraphics[width=25mm]{blue.png}
\includegraphics[width=25mm]{red.png}\newpage
\includegraphics[trim=20 10 0 0,clip,width=25mm]{red.png}
\includegraphics[angle=90,trim=10 0 0 0,clip,width=25mm]{red.png}\newpage
\includegraphics[trim=20 10 0 0,clip,width=25mm]{blue.png}
\includegraphics[angle=90,trim=10 0 0 0,clip,width=25mm]{blue.png}
\newpage
\includegraphics[width=38mm]{red.png}
\includegraphics[width=38mm]{blue.png}
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let old = doc.raster(1, &stop)?;
    let expected = doc.raster(2, &stop)?;
    ensure!(old != expected);
    let after = source
        .replace("Old", "New")
        .replace("red.png", "other.png")
        .replace("blue.png", "red.png")
        .replace("other.png", "blue.png");
    let warm = Warm::start(&doc, root, main, false).context("standby")?;
    warm.prepare_image(1, &Arc::new(old.clone()));
    #[cfg(windows)]
    let native = crate::typeset::texlive::rasterizer().is_some();
    #[cfg(not(windows))]
    let native = false;
    if !native {
        warm.wait_for_image();
    }
    let reduced = |proof: &Proof| -> Result<bool> {
        let page = lopdf::Document::load(proof.dir.path().join("page.pdf"))?;
        Ok(page.objects.values().any(|obj| {
            obj.as_stream().is_ok_and(|s| {
                s.dict.has(b"SMask")
                    && s.dict
                        .get(b"Width")
                        .and_then(|v| v.as_i64())
                        .is_ok_and(|w| w < 1024)
            })
        }))
    };
    let proof = warm.typeset(&doc, main, &source.replace("Old", "New"), 1, &stop)?;
    ensure!(proof.draw(&doc, 1, &stop)? == old);
    if native {
        ensure!(doc.pdf.with_extension("pdf.samples").metadata()?.len() > 0);
    } else {
        ensure!(reduced(&proof)?, "redrew the full image");
    }
    {
        let changed = source.replacen("width=25mm", "width=25mm,decodearray={1 0 0 1 1 0}", 1);
        fs::write(root.join(main), &changed)?;
        let reference =
            Compiler::new()?.compile(root, main, Arc::new(Inputs::read(root, main)?), &stop)?;
        fs::write(root.join(main), source)?;
        let expected = reference.raster(1, &stop)?;
        ensure!(old != expected, "decode array has no effect");
        let proof = warm.typeset(&doc, main, &changed, 1, &stop)?;
        let result = proof.draw(&doc, 1, &stop)?;
        ensure!(
            result == expected,
            "stale PNG attributes, equal to old {}",
            result == old
        );
    }
    let wider = source.replacen("25mm", "38mm", 2);
    let proof = warm.typeset(&doc, main, &wider, 1, &stop)?;
    ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(5, &stop)?);
    ensure!(!reduced(&proof)?, "reused at a different scale");
    let proof = warm.typeset(&doc, main, &after, 0, &stop)?;
    ensure!(proof.figures.len() == 2);
    ensure!(proof.draw(&doc, 1, &stop)? == expected);
    ensure!(!reduced(&proof)?, "reused at a different position");
    ensure!(proof.draw(&doc, 2, &stop)? == old);
    // Clipped graphics live in form XObjects. The two placements still
    // share the same underlying image and transparency mask.
    ensure!(doc.raster(3, &stop)? != doc.raster(4, &stop)?);
    ensure!(proof.draw(&doc, 3, &stop)? == doc.raster(4, &stop)?);
    ensure!(proof.draw(&doc, 4, &stop)? == doc.raster(3, &stop)?);
    ensure!(doc.raster(1, &stop)? == old);
    Ok(())
}

#[test]
fn a_png_loaded_in_the_preamble_keeps_its_pixels() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let mut png = png::Encoder::new(fs::File::create(root.join("plot.png"))?, 8, 8);
    png.set_color(png::ColorType::Rgb);
    png.write_header()?
        .write_image_data(&[255, 40, 0].repeat(64))?;
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\newsavebox{\plot}
\sbox{\plot}{\includegraphics[width=2cm]{plot.png}}
\pagestyle{empty}
\begin{document}
Old. \usebox{\plot}\newpage
New. \usebox{\plot}
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    ensure!(doc.recorded_png.len() == 1);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let proof = warm.typeset(&doc, main, &source.replace("Old.", "New."), 0, &stop)?;
    ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(1, &stop)?);
    Ok(())
}

#[test]
fn turning_to_an_omitted_image_keeps_the_original_page() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let mut png = png::Encoder::new(fs::File::create(root.join("plot.png"))?, 1024, 1024);
    png.set_color(png::ColorType::GrayscaleAlpha);
    png.write_header()?
        .write_image_data(&vec![255; 2 * 1024 * 1024])?;
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\pagestyle{empty}
\begin{document}
Old.\newpage
\includegraphics[width=30mm]{plot.png}\newpage
New.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, false).context("standby")?;
    let proof = warm.typeset(&doc, main, &source.replace("Old", "New"), 0, &stop)?;
    let expected = doc.raster(2, &stop)?;
    assert_eq!(proof.figures[0].size, (1024, 1024));
    ensure!(proof.draw(&doc, 0, &stop)? == expected);
    let failure = proof
        .draw(&doc, 1, &stop)
        .err()
        .context("showed surrogate")?;
    ensure!(failure.to_string().contains("image entered page"));
    ensure!(proof.draw(&doc, 0, &stop)? == expected);

    // A longer edit on the first page does not move this picture. Even
    // with unchanged auxiliary files we still need the full visible PNG.
    let longer = source.replace(
        "Old",
        "A sentence that is several words longer than the first",
    );
    let proof = warm.typeset(&doc, main, &longer, 1, &stop)?;
    ensure!(proof.figures.is_empty());
    ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(1, &stop)?);
    ensure!(proof.draw(&doc, 0, &stop)? != doc.raster(0, &stop)?);
    Ok(())
}

#[test]
fn a_missing_reference_does_not_hide_a_resolved_page_change() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
See \pageref{result} and \ref{missing}.\newpage
Setup.
Results.\label{result}\newpage
See 3 and \ref{missing}.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let expected = doc.raster(2, &stop)?;
    ensure!(doc.raster(0, &stop)? != expected);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let moved = source.replace("Setup.", r"Setup.\newpage");
    let proof = warm.typeset(&doc, main, &moved, 0, &stop)?;
    ensure!(proof.draw(&doc, 0, &stop)? == expected);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled pdfTeX with paragraph tracing"]
fn a_later_break_can_depend_on_one_punctuation_mark() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    // Keep the bulk of the work after the first boundary. The last two
    // pages are the expected pixels with and without the extra break.
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\newbox\held\newcount\pick\newcount\work
\begin{document}
\setbox\held=\hbox{i}Old word,\pick=\spacefactor\relax page \pageref{future}.
\par
\newpage
Second.
\par

\loop\advance\work by 1\ifnum\work<4000000\repeat
\ifnum\pick>2000\newpage\fi
Details.\label{future}\newpage
New word,\pick=\spacefactor\relax page 2.\newpage
New word.\pick=\spacefactor\relax page 3.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let boxed = source.replace("hbox{i}", "hbox{MMM}");
    ensure!(doc.flow.point(0, source, &boxed).is_none());
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let edit = source.replace("Old", "New");
    let proof = warm.typeset(&doc, main, &edit, 0, &stop)?;
    ensure!(proof.through == Some(0));
    ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(2, &stop)?);
    ensure!(proof.draw(&doc, 1, &stop).is_err());
    let edit = edit.replacen("word,", "word.", 1);
    let proof = warm.typeset(&doc, main, &edit, 0, &stop)?;
    ensure!(proof.through.is_none());
    ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(3, &stop)?);
    Ok(())
}

#[test]
fn repeated_saves_can_draw_the_same_page_before_another_edition() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    // Unnumbered reference pages allow a pixel comparison without timing
    // a race against a second compiler.
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
Title.

\begingroup\obeylines
Line \the\inputlineno.

Line \the\inputlineno.

Earlier paragraph.
\endgroup

Cover.\newpage
Old.\newpage
First.\newpage
Second.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    warm.focus(main, 1);
    // A transient error consumes its own body, not the next pause.
    let broken = source.replace("Old.", r"\fi.");
    ensure!(warm.typeset(&doc, main, &broken, 1, &stop).is_err());
    for (page, change) in [(2, "First"), (3, "Second")] {
        ensure!(
            warm.first
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|p| p.advanced.as_ref().map(|(path, _)| path.as_path()))
                == Some(main),
            "not reading the target page"
        );
        let next = source.replace("Old", change);
        ensure!(warm.accepts(&doc));
        let proof = warm.typeset(&doc, main, &next, 1, &stop)?;
        for test in [0, 1, 2, 1] {
            let expected = if test == 1 { page } else { test };
            ensure!(
                proof.draw(&doc, test, &stop)? == doc.raster(expected, &stop)?,
                "wrong revision"
            );
        }
    }
    let next = source.replace("Title", "Another title");
    let proof = warm.typeset(&doc, main, &next, 0, &stop)?;
    ensure!(proof.draw(&doc, 0, &stop)? != doc.raster(0, &stop)?);
    ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(1, &stop)?);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn a_later_pause_does_not_freeze_intervening_paragraphs() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
First line.\par
An introduction.\par
Prefix.\newpage
Earlier paragraph.\par
Current paragraph.\par
End.\newpage
Earlier paragraph.\par
Revised.\par
End.\newpage
Shorter.\par
End.
\end{document}
"
    .replace('\n', "\r\n");
    fs::write(root.join(main), &source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let worker = || warm.first.lock().unwrap().as_ref().unwrap().cancel.clone();
    let first = worker();
    let armed = {
        let mut slot = warm.first.lock().unwrap();
        let pass = slot.as_mut().unwrap();
        let end = source.find("End.").unwrap();
        ensure!(pass.read_to(doc.clone(), main.into(), main.into(), end, 1));
        let ready = receive(&pass.ready, &stop)?;
        pass.put_back(ready);
        // The page was sent, but the first key arrived before the
        // monitor published its scheduling hint. Keep the real pipe.
        std::mem::take(&mut pass.armed)
    };
    let revised = source.replace("Current paragraph.", "Revised.");
    let proof = warm.typeset(&doc, main, &revised, 1, &stop)?;
    ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(2, &stop)?);
    ensure!(
        Arc::ptr_eq(&worker(), &first),
        "lost approaching checkpoint"
    );
    warm.first.lock().unwrap().as_mut().unwrap().armed = armed;
    let shorter = source.replacen(
        "Earlier paragraph.\\par\r\nCurrent paragraph.",
        "Shorter.",
        1,
    );
    for (text, page) in [(&shorter, 3), (&source, 1)] {
        let proof = warm.typeset(&doc, main, text, 1, &stop)?;
        ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(page, &stop)?);
        ensure!(warm.can_resume() && Arc::ptr_eq(&worker(), &first));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn a_confirmed_label_change_can_continue_from_its_own_pass() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
See page \pageref{end}.\newpage
Two.\newpage
Three.\newpage
First line.\par
Old paragraph.\newpage
Last page.\label{end}
\end{document}
";
    let stop = AtomicBool::new(false);
    let compile = |text: &str| -> Result<Arc<Edition>> {
        fs::write(root.join(main), text)?;
        let inputs = Arc::new(Inputs::read(root, main)?);
        Ok(Arc::new(
            crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?,
        ))
    };
    let doc = compile(source)?;
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    warm.focus(main, 3);
    let text = source.replace("Old paragraph.", r"New paragraph.\newpage Extra.");
    let proof = warm.typeset(&doc, main, &text, 3, &stop)?;
    let mut current = compile(&text)?;
    ensure!(current.auxiliary != doc.auxiliary);
    let labels = Arc::get_mut(&mut current)
        .unwrap()
        .auxiliary
        .replace(Auxiliary::new());
    ensure!(warm.follow(&current, main).is_none());
    Arc::get_mut(&mut current).unwrap().auxiliary = labels;
    ensure!(proof.draw(&doc, 0, &stop)? == current.raster(0, &stop)?);
    let next = warm
        .follow(&current, main)
        .context("lost confirmed labels")?;
    let reader = || next.first.lock().unwrap().as_ref().unwrap().cancel.clone();
    let kept = reader();
    next.focus(main, 3);
    ensure!(
        Arc::ptr_eq(&kept, &reader()),
        "recentered the current paragraph"
    );
    let revised = text.replace("New paragraph.", "Another sentence.");
    let proof = next.typeset(&current, main, &revised, 3, &stop)?;
    let last = compile(&revised)?;
    for page in [0, 3] {
        ensure!(proof.draw(&current, page, &stop)? == last.raster(page, &stop)?);
    }
    next.focus(main, 0);
    ensure!(
        !Arc::ptr_eq(&kept, &reader()),
        "ignored a move to the first page"
    );
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn a_checkpoint_never_carries_an_old_shared_preamble() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("paper");
    fs::create_dir(&root)?;
    let shared = dir.path().join("shared.tex");
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\input{SHARED}
\pagestyle{empty}
\begin{document}
Cover.\newpage
Two.\newpage
Three.\newpage
First line.\par
\sharedtext. Old paragraph.\newpage
Last page.
\end{document}
"
    .replace(
        "SHARED",
        &crate::project::display_path(&shared).replace('\\', "/"),
    );
    let stop = AtomicBool::new(false);
    let mut compiler = crate::typeset::Compiler::new()?;
    let mut compile = |text: &str| -> Result<Arc<Edition>> {
        fs::write(root.join(main), text)?;
        let inputs = Arc::new(Inputs::read(&root, main)?);
        Ok(Arc::new(compiler.compile(&root, main, inputs, &stop)?))
    };
    fs::write(&shared, r"\def\sharedtext{Before}")?;
    let doc = compile(&source)?;
    let warm = Warm::start(&doc, &root, main, true).context("standby")?;
    warm.focus(main, 3);
    let text = source.replace("Old paragraph.", "New paragraph.");
    let proof = warm.typeset(&doc, main, &text, 3, &stop)?;
    let current = compile(&text)?;
    ensure!(proof.draw(&doc, 3, &stop)? == current.raster(3, &stop)?);
    let next = warm
        .follow(&current, main)
        .context("lost unchanged preamble")?;
    let text = source.replace("Old paragraph.", "Another sentence.");
    let proof = next.typeset(&current, main, &text, 3, &stop)?;
    fs::write(&shared, r"\def\sharedtext{After}")?;
    let changed = compile(&text)?;
    ensure!(proof.draw(&current, 3, &stop)? != changed.raster(3, &stop)?);
    if let Some(stale) = next.follow(&changed, main) {
        let proof = stale.typeset(&changed, main, &source, 3, &stop)?;
        let last = compile(&source)?;
        ensure!(
            proof.draw(&changed, 3, &stop)? == last.raster(3, &stop)?,
            "retained stale preamble"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn a_checkpoint_can_follow_only_an_independent_pdf() -> Result<()> {
    let main = Path::new("main.tex");
    let stop = AtomicBool::new(false);
    for read in [false, true] {
        let dir = tempdir()?;
        let root = dir.path();
        let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
CHECK
Cover.\newpage
Second.\par
Another paragraph.\newpage
Third.\par
Again.\newpage
Old.\newpage
Last.
\end{document}
"
        .replace(
            "CHECK",
            if read {
                // The full compiler already detects ordinary self-reads.
                // Exercise an input seen only by the private scrollmode run.
                r"\ifnum\interactionmode=2 \IfFileExists{\jobname.pdf}{}{}\fi"
            } else {
                ""
            },
        );
        let compile = |text: &str| -> Result<Arc<Edition>> {
            fs::write(root.join(main), text)?;
            let inputs = Arc::new(Inputs::read(root, main)?);
            Ok(Arc::new(
                crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?,
            ))
        };
        let doc = compile(&source)?;
        let warm = Warm::start(&doc, root, main, true).context("standby")?;
        warm.focus(main, 3);
        let text = source.replace("Old.", "New.");
        let proof = warm.typeset(&doc, main, &text, 3, &stop)?;
        ensure!(warm.can_resume());
        let current = compile(&text)?;
        let old = fs::read(&current.pdf)?;
        ensure!(proof.draw(&doc, 3, &stop)? == current.raster(3, &stop)?);
        let next = warm.follow(&current, main);
        if read {
            ensure!(next.is_none(), "observed the previous PDF");
        } else {
            let next = next.context("lost independent output")?;
            let now = next.typeset(&current, main, &source.replace("Old.", "Last."), 3, &stop)?;
            ensure!(now.draw(&current, 3, &stop)? == current.raster(4, &stop)?);
            ensure!(fs::read(&current.pdf)? == old);
        }
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn a_chapter_replays_with_the_original_source_and_its_own_line_numbers() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let file = Path::new("second/chapter.tex");
    fs::create_dir(root.join("first"))?;
    fs::create_dir(root.join("second"))?;
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
\input{first/chapter}
\newpage
\input{second/chapter}
\newpage
Text.\par New 4.\newpage
Text.\par Final 3.
\end{document}
";
    fs::write(root.join(main), source)?;
    fs::write(root.join("first/chapter.tex"), "First.\nA\nB\nC\n")?;
    let old = "\\pdfobj{test}\r\nText.\\par\r\n% comment\r\nOld \\the\\inputlineno.\r\n";
    fs::write(root.join(file), old)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let worker = || warm.first.lock().unwrap().as_ref().unwrap().cancel.clone();
    let first = worker();
    for (word, page) in [
        ("% comment\r\nNew", 2),
        ("Final", 3),
        ("% comment\r\nOld", 1),
    ] {
        let text = old.replace("% comment\r\nOld", word);
        let proof = warm.typeset(&doc, file, &text, 1, &stop)?;
        ensure!(proof.draw(&doc, 1, &stop)? == doc.raster(page, &stop)?);
        ensure!(warm.can_resume() && Arc::ptr_eq(&worker(), &first));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled checkpoint engine"]
fn replay_restores_closed_and_reopened_outputs() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\newwrite\closed
\newwrite\held
\begin{document}
\immediate\openout\closed=main.left
\immediate\write\closed{One.}
\immediate\closeout\closed
\immediate\openout\held=main.right
\immediate\write\held{Two.}
Setup.\newpage
First results.\newpage
Observations.\par
Original.\par
\immediate\closeout\held
\input{main.left}\par
\input{main.right}\par
\immediate\openout\closed=main.left
\immediate\write\closed{Later.}
\immediate\closeout\closed
\immediate\openout\held=main.right
\immediate\write\held{Replaced.}
\immediate\closeout\held
\newpage
Observations.\par First.\par One.\par Two.\par
\newpage
Observations.\par Second.\par One.\par Two.\par
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let edit = |word| warm.typeset(&doc, main, &source.replace("Original.", word), 2, &stop);
    let first = edit("First.")?;
    ensure!(warm.can_resume());
    let second = edit("Second.")?;
    ensure!(warm.can_resume());
    ensure!(second.draw(&doc, 2, &stop)? == doc.raster(4, &stop)?);
    // A page reader of the earlier proof can outlive the next edit.
    ensure!(first.draw(&doc, 2, &stop)? == doc.raster(3, &stop)?);
    Ok(())
}

#[test]
fn concurrent_confirmation_must_not_choose_another_stable_page() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{refcount}
\pagestyle{empty}
\begin{document}
Page \pageref{target}.\newpage
Setup.

Observations.
Result.\label{target}\newpage
Page 2.\newpage
Page 3.\newpage
Page 4.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let check = |insert: &str, expected| -> Result<()> {
        let text = source.replace("Observations.", insert);
        let proof = warm.typeset(&doc, main, &text, 0, &stop)?;
        ensure!(proof.draw(&doc, 0, &stop)? == doc.raster(expected, &stop)?);
        Ok(())
    };
    check(r"One.\newpage", 3)?;
    ensure!(warm.moved.lock().unwrap().is_some());
    check(r"Two.\newpage", 3)?;
    // An already superseded request must leave the two passes intact.
    stop.store(true, Ordering::Relaxed);
    ensure!(warm.typeset(&doc, main, source, 0, &stop).is_err());
    ensure!(warm.moved.lock().unwrap().is_some());
    stop.store(false, Ordering::Relaxed);
    check(r"Two more.\newpage", 3)?;
    // Starting with page 3 would also be stable, but the actual prior
    // edition places the target on page 2. Only that path reaches 4.
    check(
        r"Three.\newpage More.\ifnum\getpagerefnumber{target}=3\relax\else\newpage\fi",
        4,
    )?;
    check(
        r"Four.\ifnum\getpagerefnumber{target}=4\relax\newpage More.\newpage\fi",
        2,
    )?;
    Ok(())
}

#[test]
fn stable_labels_from_another_save_cannot_confirm_a_preview() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{refcount}
\begin{document}
Page \pageref{target}. Old
\section{Result}\label{target}
\end{document}
";
    fs::write(root.path().join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root.path(), main)?);
    let doc = crate::typeset::Compiler::new()?.compile(root.path(), main, inputs.clone(), &stop)?;
    let old = doc.auxiliary.as_ref().context("state")?;
    let mut moved = old.clone();
    let aux = moved.get_mut(Path::new("main.aux")).context("labels")?;
    *aux = std::str::from_utf8(aux)?
        .replace(r"\newlabel{target}{{1}{1}", r"\newlabel{target}{{1}{2}")
        .into_bytes();
    ensure!(old != &moved && layout_change(old, &moved));
    let mut other = (*inputs).clone();
    other
        .texts
        .insert(main.into(), source.replace("Old", r"\newpage"));
    *doc.draft.latest.lock().unwrap() = Some((Arc::new(other), moved.clone()));
    let current = source.replace("Old", r"\ifnum\getpagerefnumber{target}=2\relax\newpage\fi");
    assert_eq!(doc.prediction(main, old), Some(moved));
    ensure!(
        doc.confirmed(main, &current, Duration::ZERO, &stop)
            .is_err()
    );
    let mut saved = (*inputs).clone();
    saved.texts.insert(main.into(), current.clone());
    *doc.draft.latest.lock().unwrap() = Some((Arc::new(saved), old.clone()));
    assert_eq!(&doc.confirmed(main, &current, Duration::ZERO, &stop)?, old);
    Ok(())
}

#[test]
fn private_pdf_sees_the_previous_output_but_cannot_return_it() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\pagestyle{empty}
\begin{document}
Old.\newpage
Present.
\end{document}
";
    fs::write(root.join(main), source)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let old = fs::read(&doc.pdf)?;
    let warm = Warm::start(&doc, root, main, false).context("standby")?;
    let next = source.replace("Old.", r"\IfFileExists{\jobname.pdf}{Present.}{Absent.}");
    let proof = warm.typeset(&doc, main, &next, 0, &stop)?;
    ensure!(
        proof.draw(&doc, 0, &stop)? == doc.raster(1, &stop)?,
        "missing previous proof"
    );
    let draft = source.replace(r"\documentclass", r"\pdfdraftmode=1\documentclass");
    ensure!(
        warm.typeset(&doc, main, &draft, 0, &stop).is_err(),
        "reused stale output"
    );
    ensure!(fs::read(&doc.pdf)? == old, "original proof was modified");
    Ok(())
}

#[test]
fn a_large_attachment_can_still_warm_the_preamble() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    fs::write(
        root.join(main),
        "% !TeX program = pdflatex\n\\documentclass{article}\n\\begin{document}\nText.\n\\end{document}\n",
    )?;
    fs::File::create(root.join("unused.png"))?.set_len(25 * 1024 * 1024)?;
    let stop = AtomicBool::new(false);
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Arc::new(crate::typeset::Compiler::new()?.compile(root, main, inputs, &stop)?);
    let warm = Warm::start(&doc, root, main, true).context("standby")?;
    let pass = warm
        .first
        .lock()
        .unwrap()
        .take()
        .context("skipped preamble")?;
    let ready = receive(&pass.ready, &stop)?;
    ensure!(matches!(
        ready.done.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    Ok(())
}

#[cfg(windows)]
#[test]
fn cold_png_pages_preserve_sample_depth_and_palette() -> Result<()> {
    use crate::typeset::Compiler;
    use png::{BitDepth::*, ColorType::*};
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let stop = AtomicBool::new(false);
    let mut source = String::from(
        r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx,color}
\pagestyle{empty}
\begin{document}
Cover.",
    );
    for (index, (color, depth, transparency)) in [
        (Indexed, Eight, false),
        (Indexed, One, false),
        (Grayscale, Eight, false),
        (Grayscale, Four, false),
        (GrayscaleAlpha, Eight, false),
        (Indexed, Eight, true),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("plot{index}.png");
        let mut enc = png::Encoder::new(fs::File::create(root.join(&name))?, 256, 144);
        enc.set_color(color);
        enc.set_depth(depth);
        if color == Indexed {
            enc.set_palette(vec![40, 7, 240, 243, 201, 12]);
        }
        if transparency {
            enc.set_trns(vec![24, 169]);
        }
        let bytes = 256 * 144 * color.samples() * depth as usize / 8;
        let pixels = (0..bytes)
            .map(|n| {
                if color == Indexed && depth == Eight {
                    (n % 2) as u8
                } else {
                    (n * 37) as u8
                }
            })
            .collect::<Vec<_>>();
        enc.write_header()?.write_image_data(&pixels)?;
        source.push_str(&format!(
            r"\newpage\pagecolor[gray]{{.7}}\noindent
\includegraphics[width=6cm,interpolate]{{{name}}}"
        ));
    }
    source.push_str(r"\end{document}");
    fs::write(root.join(main), source)?;
    let inputs = Arc::new(Inputs::read(root, main)?);
    let doc = Compiler::new()?.compile(root, main, inputs.clone(), &stop)?;
    ensure!(doc.pages.len() == 7 && doc.recorded_png.len() == 6);
    let draft = Opening {
        state: doc.auxiliary.clone().context("state")?,
        images: doc
            .recorded_png
            .keys()
            .cloned()
            .map(|name| (name, None))
            .collect(),
    };
    let read = draft
        .cover(&inputs, root, main, &stop)?
        .read
        .context("no pages")?;
    for page in 1..=6 {
        ensure!(
            read(page, page, &stop)?.0 == doc.raster(page, &stop)?,
            "wrong PNG {page}"
        );
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn cold_png_pages_follow_the_proven_input() -> Result<()> {
    use crate::typeset::Compiler;
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    let stop = AtomicBool::new(false);
    for (options, expected) in [
        ("", true),
        // The setting can be selected indirectly, without a literal in the source.
        (
            r"\csname pdfimageapplygamma\endcsname=1\pdfgamma=3000",
            false,
        ),
        (
            r"\pdfminorversion=3\csname pdfobjcompresslevel\endcsname=0",
            false,
        ),
    ] {
        for (name, rgb) in [("red", [240, 0, 16]), ("blue", [12, 48, 216])] {
            let mut samples = Vec::new();
            for y in 0..432 {
                for x in 0..768 {
                    samples.extend_from_slice(&rgb);
                    samples.push((x ^ y) as u8);
                }
            }
            let mut png = png::Encoder::new(
                fs::File::create(root.join(format!("{name}.png")))?,
                768,
                432,
            );
            png.set_color(png::ColorType::Rgba);
            png.write_header()?.write_image_data(&samples)?;
        }
        let mut png = png::Encoder::new(fs::File::create(root.join("opaque.png"))?, 768, 432);
        png.set_color(png::ColorType::Rgb);
        png.write_header()?
            .write_image_data(&[11, 146, 207].repeat(768 * 432))?;
        let source = r"% !TeX program = pdflatex
\documentclass{article}
@options@
\usepackage{graphicx}
\pagestyle{empty}
\begin{document}
Cover.@first@\newpage
\noindent A.\includegraphics[width=25mm,decodearray={1 0 1 0 1 0}]{red.png}
\includegraphics[width=25mm]{blue.png}\newpage
\noindent B.\includegraphics[angle=90,trim=20 10 0 0,clip,width=30mm]{blue.png}
\includegraphics[trim=20 10 0 0,clip,width=25mm]{red.png}\newpage
\noindent C.\includegraphics[width=30mm,interpolate,decodearray={1 0 0 1 0 1}]{opaque.png}
\end{document}
"
        .replace("@options@", options)
        .replace(
            "@first@",
            if expected {
                r"\includegraphics[width=15mm]{blue.png}"
            } else {
                ""
            },
        );
        fs::write(root.join(main), source)?;
        let inputs = Arc::new(Inputs::read(root, main)?);
        let doc = Compiler::new()?.compile(root, main, inputs.clone(), &stop)?;
        ensure!(doc.pages.len() == 4 && doc.recorded_png.len() == 3);
        let draft = Opening {
            state: doc.auxiliary.clone().context("state")?,
            images: doc
                .recorded_png
                .keys()
                .cloned()
                .map(|n| (n, None))
                .collect(),
        };
        let cover = draft.cover(&inputs, root, main, &stop)?;
        ensure!(cover.page.0 == doc.raster(0, &stop)?);
        let read = cover.read.context("no pages")?;
        fs::copy(root.join("red.png"), root.join("blue.png"))?;
        fs::remove_file(root.join("red.png"))?;
        fs::remove_file(root.join("opaque.png"))?;
        for page in [1, 2, 3, 1] {
            let result = read(1, page, &stop);
            if expected {
                ensure!(result?.0 == doc.raster(page, &stop)?, "wrong figure {page}");
            } else {
                let error = result.err().context("unsupported image was shown")?;
                eprintln!("declined {options} on {page}: {error}");
            }
        }
    }
    Ok(())
}
