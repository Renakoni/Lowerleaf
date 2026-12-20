use super::{Compiler, Edition, compiler::Preview, log::CompileLog};
use crate::project::Inputs;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_millis(360);

#[derive(Clone, Copy, Default)]
struct Typing {
    last: Option<Instant>,
    active: Duration,
    gap: Duration,
    pause: Duration,
    shown: bool,
}

impl Typing {
    fn key(&mut self, now: Instant) {
        self.shown = false;
        if let Some(at) = self.last.replace(now) {
            let dt = now.duration_since(at);
            if dt < QUIET {
                self.active += dt;
                self.gap = self.gap.max(dt);
            } else {
                self.pause = self.pause.max(dt);
            }
        }
    }

    // A saved revision can just be a pause between words. Only protect
    // an expensive prefix while the latest paragraph is already visible.
    fn delay(self, cost: Duration) -> Duration {
        if !self.shown {
            return QUIET;
        }
        // Until the first interval is known, a short reading pause can
        // consume an entire chapter's head start. Spend at most half a
        // quiet period protecting work that would cost more to repeat.
        if self.gap.is_zero() {
            return cost.clamp(QUIET, QUIET + QUIET / 2);
        }
        if self.active <= self.gap {
            return QUIET;
        }
        // Allow two more keystrokes at the observed pace, and another
        // such interval if the writer has paused between words. Never
        // stretch an ordinary pause for a cheap reader.
        let span = 2 * self.gap;
        let pause = self.pause.saturating_sub(QUIET).min(span);
        // If uninterrupted typing already outlasted a rebuild, another
        // similar burst would cover it too. Drop the extra reserve.
        let reserve = if self.pause.is_zero() && self.active >= cost {
            Duration::ZERO
        } else {
            QUIET / 2
        };
        (cost + reserve).clamp(QUIET, QUIET + span + pause)
    }
}

#[test]
fn a_visible_edit_can_hold_a_costly_prefix() {
    let start = Instant::now();
    let mut typing = Typing::default();
    let step = QUIET / 3;
    let heavy = Duration::from_secs(6);
    typing.key(start);
    assert_eq!(typing.delay(heavy), QUIET);
    typing.shown = true;
    assert_eq!(typing.delay(QUIET / 4), QUIET);
    assert_eq!(typing.delay(heavy), QUIET + QUIET / 2);
    typing.key(start + step);
    typing.shown = true;
    assert_eq!(typing.delay(heavy), QUIET);
    typing.key(start + 2 * step);
    assert_eq!(typing.delay(heavy), QUIET);
    typing.shown = true;
    assert_eq!(typing.delay(QUIET / 4), QUIET);
    let mut uninterrupted = typing;
    uninterrupted.key(start + 3 * step);
    uninterrupted.shown = true;
    assert_eq!(uninterrupted.delay(QUIET), QUIET);
    let typing_delay = typing.delay(heavy);
    assert!(typing_delay > QUIET);
    typing.key(start + 2 * step + heavy);
    assert_eq!(typing.delay(heavy), QUIET);
    typing.shown = true;
    assert!(typing.delay(heavy) > typing_delay && typing.delay(heavy) < heavy);
}

// A document opened from the shell can start before the window exists.
// Results queue normally. The first frame drains everything already sent.
#[derive(Clone, Default)]
pub(crate) struct Repaint(Arc<std::sync::OnceLock<eframe::egui::Context>>);

impl Repaint {
    pub fn attach(&self, ctx: eframe::egui::Context) {
        let _ = self.0.set(ctx);
    }

    pub(super) fn request_repaint(&self) {
        if let Some(ctx) = self.0.get() {
            ctx.request_repaint();
        }
    }
}

impl From<eframe::egui::Context> for Repaint {
    fn from(ctx: eframe::egui::Context) -> Self {
        Self(Arc::new(ctx.into()))
    }
}

pub enum Event {
    Typst(super::typst::Update),
    Observed(Arc<Inputs>),
    Changed(Arc<Inputs>, Option<super::picture::Replacement>),
    FirstPage(super::compiler::Cover),
    Provisional(Arc<Edition>),
    Page(usize, super::compiler::Cover),
    Converting(Option<(usize, usize)>),
    Built(Arc<Edition>, CompileLog),
    Error(String, CompileLog),
}

// Filesystem wakes always refresh the project tree. In manual mode only a
// command for this exact revision is allowed to launch the compiler.
#[derive(Clone, Default)]
pub(super) struct Schedule {
    automatic: Arc<AtomicBool>,
    #[cfg(windows)]
    prefix: Arc<Mutex<Option<Prefix>>>,
    requested: Arc<AtomicU64>,
    pub(super) disk_changed: Arc<AtomicBool>,
}
#[cfg(windows)]
struct Prefix {
    inputs: std::sync::Weak<Inputs>,
    file: PathBuf,
    end: usize,
}

impl Schedule {
    pub(super) fn allows(&self, revision: u64) -> bool {
        self.automatic.load(Ordering::Acquire)
            || (revision != 0
                && self
                    .requested
                    .compare_exchange(revision, 0, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok())
    }
}

pub struct Worker {
    schedule: Schedule,
    pub(crate) typst: Option<super::typst::Client>,
    pub events: mpsc::Receiver<(u64, Event)>,
    eps: mpsc::Sender<(Vec<PathBuf>, Arc<Inputs>)>,
    wake: mpsc::SyncSender<()>,
    revision: Arc<AtomicU64>,
    page: Arc<AtomicUsize>,
    edited: Arc<Mutex<Typing>>,
    stop: Arc<AtomicBool>,
    review: Arc<AtomicBool>,
}
impl Worker {
    pub fn start(
        root: PathBuf,
        main: PathBuf,
        ctx: impl Into<Repaint>,
        automatic: bool,
        reviewing: bool,
        fresh: bool,
        external: crate::project::external::External,
    ) -> Self {
        let ctx = ctx.into();
        let schedule = Schedule::default();
        schedule.automatic.store(automatic, Ordering::Release);
        let gate = schedule.clone();
        let (tx, events) = mpsc::channel();
        let (eps, requests) = mpsc::channel();
        let (wake, rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        {
            let scan = schedule.disk_changed.clone();
            let signal = wake.clone();
            let repaint = ctx.clone();
            let monitor = external.clone();
            let (folder, entry) = (root.clone(), main.clone());
            crate::platform::windows::watch(&root, stop.clone(), move || {
                scan.store(true, Ordering::Release);
                let _ = signal.try_send(());
                // A busy compiler cannot service a directory event. Let
                // the watcher check the sources if the worker hasn't.
                thread::sleep(Duration::from_millis(75));
                if scan.swap(false, Ordering::AcqRel) {
                    let _ = monitor.read(&folder, &entry, || repaint.request_repaint());
                }
            });
        }
        let cancelled = stop.clone();
        let review = Arc::new(AtomicBool::new(reviewing));
        let mode = review.clone();
        let revision = Arc::new(AtomicU64::new(0));
        let page = Arc::new(AtomicUsize::new(0));
        let requested = page.clone();
        let latest = revision.clone();
        let edited = Arc::new(Mutex::new(Typing::default()));
        let activity = edited.clone();
        if crate::project::is_typst(&main) {
            let typst = super::typst::Scheduler {
                root,
                main,
                ctx,
                tx,
                rx,
                revision: latest,
                stop: cancelled,
                schedule: gate,
                external,
            }
            .start(wake.clone());
            return Self {
                typst: Some(typst),
                schedule,
                events,
                eps,
                wake,
                revision,
                page,
                edited,
                stop,
                review,
            };
        }
        thread::spawn(move || {
            let publish = |rev, e| {
                let _ = tx.send((rev, e));
                ctx.request_repaint();
            };
            let mut compiler: Option<Compiler> = None;
            let mut accepted_edition: Option<Arc<Edition>> = None;
            // Review compares against the accepted manuscript. Pass scheduling
            // and page reuse should follow the last typeset proposal instead.
            // A newer edit may supersede a proposal before the UI has
            // rasterized it. Keep the last successful build for the driver.
            let mut last_edition: Option<Arc<Edition>> = None;
            // Retrying an interrupted build clears observed, but the editor
            // still has its edition and needs the requested page, not a cover.
            let mut opening = true;
            let mut eps_log = CompileLog::default();
            let mut observed = None;
            let mut previous_revision = 0;
            let mut interrupted: Option<(Arc<Inputs>, super::picture::Replacement)> = None;
            let mut last_export = None;
            let wait = || {
                let _ = rx.recv_timeout(Duration::from_millis(550));
            };
            'work: while !cancelled.load(Ordering::Relaxed) {
                // A saved intermediate revision can arrive halfway through a typing burst.
                // Wait for quiet before handing TeX the mirror. Explicit refresh clears this delay.
                let typing = *activity.lock().unwrap();
                let last_edit = typing.last;
                #[cfg(windows)]
                if let Some(c) = compiler.as_mut() {
                    let hint = gate.prefix.lock().unwrap().take();
                    if mode.load(Ordering::Acquire)
                        || !gate.automatic.load(Ordering::Acquire)
                        || external.pending()
                    {
                        if c.cancel_prefix().is_err() {
                            compiler = None;
                        }
                    } else if let Some(hint) = hint
                        && let Some(doc) = last_edition.as_deref()
                        && hint.inputs.ptr_eq(&Arc::downgrade(&doc.inputs))
                    {
                        let _ = c.begin_prefix(doc, &main, hint.file, hint.end, &cancelled);
                    }
                }
                let quiet = last_edit.map_or(Duration::ZERO, |t| {
                    #[cfg(windows)]
                    let cost = if typing.shown && t.elapsed() >= QUIET {
                        compiler
                            .as_ref()
                            .map_or(Duration::ZERO, Compiler::prefix_cost)
                    } else {
                        Duration::ZERO
                    };
                    #[cfg(not(windows))]
                    let cost = Duration::ZERO;
                    typing.delay(cost).saturating_sub(t.elapsed())
                });
                if !quiet.is_zero() {
                    if rx.recv_timeout(quiet) == Err(mpsc::RecvTimeoutError::Disconnected) {
                        break;
                    }
                    continue;
                }
                let rev = latest.load(Ordering::Acquire);
                let reviewing = mode.load(Ordering::Acquire);
                let read = || crate::project::revisions::Revisions::inputs(&root, &main, reviewing);
                gate.disk_changed.store(false, Ordering::Release);
                let checked = match external.read(&root, &main, || ctx.request_repaint()) {
                    Ok(Some(inputs)) => crate::project::revisions::Revisions::project_inputs(
                        &root, inputs, reviewing,
                    ),
                    Ok(None) => {
                        wait();
                        continue;
                    }
                    Err(error) => Err(error),
                };
                match checked {
                    Ok(input)
                        if previous_revision != rev || Some(&input) != observed.as_deref() =>
                    {
                        let input = Arc::new(input);
                        observed = Some(input.clone());
                        previous_revision = rev;
                        if !gate.allows(rev) {
                            publish(rev, Event::Observed(input));
                            wait();
                            continue;
                        }
                        let compiler = match compiler.as_mut() {
                            Some(c) => c,
                            None => {
                                let result = if fresh {
                                    Compiler::new()
                                } else {
                                    Compiler::last_project(&root, &main)
                                        .or_else(|_| Compiler::new())
                                };
                                match result {
                                    Ok(c) => compiler.insert(c),
                                    Err(e) => {
                                        publish(
                                            rev,
                                            Event::Error(e.to_string(), CompileLog::default()),
                                        );
                                        continue;
                                    }
                                }
                            }
                        };
                        let prior = interrupted.take();
                        // Only throttle a sequence that already superseded two jobs.
                        let cadence = if prior.is_some() {
                            last_export.replace(Instant::now())
                        } else {
                            last_export = None;
                            None
                        };
                        let picture = if reviewing {
                            None
                        } else {
                            prior
                                .and_then(|(from, p)| p.update(&root, &from, &input))
                                .or_else(|| compiler.picture(&root, &main, &input))
                        };
                        publish(rev, Event::Changed(input.clone(), picture.clone()));
                        // A repeated export gets its preview immediately. Allow
                        // the burst to settle before launching another full pass.
                        if let (Some(previous), Some(change)) = (cadence, &picture) {
                            let start = Instant::now();
                            let quiet = QUIET.min(2 * start.duration_since(previous));
                            while let Some(wait) = quiet.checked_sub(start.elapsed())
                                && rx.recv_timeout(wait).is_ok()
                            {
                                if latest.load(Ordering::Acquire) != rev {
                                    observed = None;
                                    continue 'work;
                                }
                                if !matches!(read(), Ok(now) if now == *input) {
                                    interrupted = Some((input, change.clone()));
                                    observed = None;
                                    continue 'work;
                                }
                            }
                        }
                        // File system notifications don't advance the editor revision.
                        // Consult the project once per wake and latch any supersession
                        // through process exit and checkpoint restoration.
                        let replaced = std::cell::Cell::new(false);
                        let current = || {
                            // A new keystroke supersedes the in-flight save
                            // before the next disk revision arrives. Re-read
                            // after quiet even if the user undoes the edit.
                            if !opening && activity.lock().unwrap().last != last_edit {
                                replaced.set(true);
                            }
                            if picture.is_some()
                                && !replaced.get()
                                && rx.try_recv().is_ok()
                                && read().is_ok_and(|now| now != *input)
                            {
                                replaced.set(true);
                            }
                            !replaced.get() && latest.load(Ordering::Acquire) == rev
                        };
                        let cover = |mut image: super::compiler::Cover| {
                            if current() && read().is_ok_and(|now| now == *input) {
                                let index = image.index.take();
                                publish(rev, Event::FirstPage(image));
                                if !reviewing
                                    && gate.automatic.load(Ordering::Acquire)
                                    && let Some(index) = index
                                {
                                    let (tx, ctx) = (tx.clone(), ctx.clone());
                                    thread::spawn(move || {
                                        if let Ok(doc) = index() {
                                            let _ =
                                                tx.send((rev, Event::Provisional(Arc::new(doc))));
                                            ctx.request_repaint();
                                        }
                                    });
                                }
                            }
                        };
                        let page = requested.load(Ordering::Acquire);
                        let draw = |image| {
                            if current() && read().is_ok_and(|now| now == *input) {
                                publish(rev, Event::Page(page, image));
                            }
                        };
                        let previous = last_edition.as_deref();
                        let log_path = compiler.artifact(&main, "log");
                        let modified = || log_path.metadata().and_then(|m| m.modified()).ok();
                        let request = requests
                            .try_recv()
                            .ok()
                            .filter(|(_, approved)| approved == &input);
                        let converting = request.is_some();
                        if let Err(error) = compiler.prepare_eps(
                            &root,
                            &input,
                            request,
                            &cancelled,
                            &|| latest.load(Ordering::Acquire) == rev,
                            |progress| publish(rev, Event::Converting(progress)),
                        ) {
                            // A rejected batch may be retried with a narrower selection.
                            if !read().is_ok_and(|now| now == *input) {
                                observed = None;
                                continue;
                            }
                            let message = format!("{error:#}");
                            let mut log = CompileLog::default();
                            if converting {
                                log = eps_log.clone();
                                if log.missing_eps(&input).is_some() {
                                    log.entries.push(super::log::Entry {
                                        level: super::log::Level::Error,
                                        message: message.clone(),
                                        location: None,
                                    });
                                }
                            }
                            publish(rev, Event::Error(message, log));
                            continue;
                        }
                        eps_log = CompileLog::default();
                        let previous_log = modified();
                        let result = compiler
                            .compile_with_preview(
                                &root,
                                &main,
                                input.clone(),
                                &cancelled,
                                if opening {
                                    Some(Preview::Cover(&cover))
                                } else {
                                    Some(Preview::Page(page, previous, &draw))
                                },
                                current,
                            )
                            .and_then(|mut doc| {
                                if reviewing && latest.load(Ordering::Acquire) == rev {
                                    let disk = Arc::new(Inputs::read(&root, &main)?);
                                    if *disk != *input
                                        && !accepted_edition
                                            .as_ref()
                                            .is_some_and(|d| d.inputs == disk)
                                    {
                                        accepted_edition = Compiler::new()
                                            .and_then(|mut c| {
                                                c.compile(&root, &main, disk.clone(), &cancelled)
                                            })
                                            .ok()
                                            .map(Arc::new);
                                    }
                                    let original = accepted_edition
                                        .as_ref()
                                        .filter(|d| d.inputs == disk)
                                        .cloned();
                                    doc.mark_changes(&root, &disk, original, &cancelled)?;
                                }
                                Ok(doc)
                            });
                        // Never publish an interrupted pass or an error from an obsolete revision.
                        let stopping = cancelled.load(Ordering::Relaxed);
                        let obsolete =
                            stopping || !current() || !read().is_ok_and(|now| now == *input);
                        // Restoring the last complete output also restores its log.
                        // Keep the current diagnostics before discarding a failed pass.
                        let log = if !obsolete && (result.is_ok() || modified() != previous_log) {
                            let mut log = CompileLog::read(&log_path, &input);
                            // Keep the raw TeX transcript. A completed job already
                            // settled the kernel's request to recheck label values.
                            if result.is_ok() {
                                log.entries.retain(|e| e.message != super::log::LABEL_RERUN);
                            }
                            log
                        } else {
                            CompileLog::default()
                        };
                        if let Err(e) = compiler.finish(!obsolete && (opening || result.is_ok())) {
                            publish(rev, Event::Error(e.to_string(), CompileLog::default()));
                            break;
                        }
                        if stopping {
                            break;
                        }
                        if obsolete {
                            if latest.load(Ordering::Acquire) == rev {
                                interrupted = picture.map(|p| (input, p));
                            }
                            observed = None;
                            continue;
                        }
                        {
                            let mut typing = activity.lock().unwrap();
                            if typing.last == last_edit {
                                *typing = Typing::default();
                            }
                        }
                        match result {
                            Ok(edition) => {
                                opening = false;
                                let edition = Arc::new(edition);
                                last_edition = Some(edition.clone());
                                if !reviewing {
                                    accepted_edition = Some(edition.clone());
                                }
                                publish(rev, Event::Built(edition, log));
                            }
                            Err(e) => {
                                // A rejected batch needs this error even after output rollback.
                                if log.missing_eps(&input).is_some() {
                                    eps_log = log.clone();
                                }
                                publish(rev, Event::Error(format!("{e:#}"), log));
                            }
                        }
                    }
                    Err(e) => {
                        interrupted = None;
                        observed = None;
                        publish(rev, Event::Error(format!("{e:#}"), CompileLog::default()));
                    }
                    _ => {}
                }
                wait();
            }
            #[cfg(windows)]
            if let Some(mut compiler) = compiler {
                let _ = compiler.cancel_prefix();
            }
        });
        Self {
            typst: None,
            schedule,
            events,
            eps,
            wake,
            revision,
            page,
            edited,
            stop,
            review,
        }
    }
    pub fn prepare_eps(&self, sources: Vec<PathBuf>, inputs: Arc<Inputs>) {
        let _ = self.eps.send((sources, inputs));
        self.refresh();
    }
    pub fn set_review(&self, active: bool, rebuild: bool) {
        self.review.store(active, Ordering::Release);
        if rebuild {
            self.saved(0);
        }
    }
    pub fn automatic(&self) -> bool {
        self.schedule.automatic.load(Ordering::Acquire)
    }
    pub fn set_automatic(&self, automatic: bool) {
        self.schedule.automatic.store(automatic, Ordering::Release);
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub fn editing(&self) {
        self.edited.lock().unwrap().key(Instant::now());
    }
    #[cfg(windows)]
    pub fn shown(&self) {
        self.edited.lock().unwrap().shown = true;
    }
    #[cfg(windows)]
    pub fn can_read(&self, doc: &Edition) -> bool {
        self.automatic()
            && !doc.reads_file_details
            && doc.auxiliary.is_some()
            && !doc.xdv_preview
            && doc.shared.is_some()
            && (doc.driver != "-pdf" || doc.recorded_png.is_empty())
            && super::texlive::can_pause_chapter(doc.driver)
    }

    #[cfg(windows)]
    fn request_prefix(&self, doc: &Edition, file: &std::path::Path, end: usize) {
        *self.schedule.prefix.lock().unwrap() = Some(Prefix {
            inputs: Arc::downgrade(&doc.inputs),
            file: file.to_owned(),
            end,
        });
    }

    // Let the existing filesystem wake drain page turns. A verified
    // local edit below can bypass the wait and replace the reading hint.
    #[cfg(windows)]
    pub fn reading(
        &self,
        doc: &Edition,
        main: &std::path::Path,
        file: &std::path::Path,
        page: usize,
    ) {
        let Some(text) = doc.inputs.texts.get(file) else {
            return;
        };
        let start = if file == main {
            let Some(offset) = super::standby::prefix(text) else {
                return;
            };
            offset
        } else {
            0
        };
        let end = doc.page_source(page, file).map(|s| s.start).unwrap_or(0);
        if start > 0 || end > 0 {
            self.request_prefix(doc, file, end.max(start));
        }
    }

    #[cfg(windows)]
    pub fn prefix(&self, doc: &Edition, file: &std::path::Path, draft: &str) -> bool {
        if !self.can_read(doc) {
            return false;
        }
        let Some(old) = doc.inputs.texts.get(file) else {
            return false;
        };
        let bytes = old
            .bytes()
            .zip(draft.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let end = old.as_bytes()[..bytes]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        self.request_prefix(doc, file, end);
        let _ = self.wake.try_send(());
        true
    }
    pub fn draft(&self, file: &std::path::Path, text: String, page: Option<super::typst::View>) {
        if let Some(client) = &self.typst {
            client.draft(file, text, page);
            self.revision.fetch_add(1, Ordering::AcqRel);
            let _ = self.wake.try_send(());
        }
    }
    pub fn saved(&self, page: usize) {
        if let Some(client) = &self.typst {
            client.clear();
        }
        self.page.store(page, Ordering::Release);
        self.revision.fetch_add(1, Ordering::AcqRel);
        let _ = self.wake.try_send(());
    }
    pub fn refresh(&self) {
        *self.edited.lock().unwrap() = Typing::default();
        self.schedule
            .requested
            .store(self.revision() + 1, Ordering::Release);
        self.saved(0);
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(client) = &self.typst {
            client.stop();
        }
        let _ = self.wake.try_send(());
    }
}

#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(target_os = "linux", ignore = "requires pdfLaTeX and Poppler")]
#[test]
fn a_failed_save_keeps_its_diagnostics_but_not_its_auxiliary_files() -> anyhow::Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let path = root.join("main.tex");
    let document = |body: &str| {
        r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx,epstopdf}
\begin{document}
\InputIfFileExists{section.aux}{}{}
@body@
\end{document}"
            .replace("@body@", body)
    };
    fs::write(&path, document("First"))?;
    fs::write(
        root.join("figure.eps"),
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 20 20\n",
    )?;
    let external = crate::project::external::External::default();
    let worker = Worker::start(
        root.clone(),
        "main.tex".into(),
        Repaint::default(),
        true,
        false,
        false,
        external.clone(),
    );
    let wait = || -> anyhow::Result<Event> {
        let end = Instant::now() + Duration::from_secs(90);
        loop {
            let (revision, event) = worker
                .events
                .recv_timeout(end.saturating_duration_since(Instant::now()))?;
            if revision == worker.revision() && matches!(event, Event::Built(..) | Event::Error(..))
            {
                return Ok(event);
            }
        }
    };
    let save = |text| -> anyhow::Result<_> {
        worker.editing();
        external.save(
            &root,
            std::path::Path::new("main.tex"),
            &fs::read_to_string(&path)?,
            &document(text),
        )?;
        worker.saved(0);
        wait()
    };
    anyhow::ensure!(matches!(wait()?, Event::Built(..)));
    let broken = r"\newwrite\chapterfile
\immediate\openout\chapterfile=section.aux
\immediate\write\chapterfile{\string\errmessage{Poisoned chapter}}
\immediate\closeout\chapterfile
\errmessage{Incomplete sentence}";
    let Event::Error(_, log) = save(broken)? else {
        anyhow::bail!("unreported error")
    };
    anyhow::ensure!(log.raw.contains("Incomplete sentence"), "lost error log");
    match save("Corrected")? {
        Event::Built(doc, _) => {
            anyhow::ensure!(doc.pages[0].words.iter().any(|w| w.text == "Corrected"));
        }
        Event::Error(message, log) => anyhow::bail!(
            "{message}, stale chapter {}",
            log.raw.contains("Poisoned chapter")
        ),
        _ => unreachable!(),
    };
    let Event::Error(_, log) = save(r"\includegraphics{figure.eps}")? else {
        anyhow::bail!("missing conversion not reported")
    };
    let inputs = Arc::new(Inputs::read(&root, std::path::Path::new("main.tex"))?);
    let figure = log
        .missing_eps(&inputs)
        .ok_or_else(|| anyhow::anyhow!("missing EPS"))?;
    worker.prepare_eps(vec!["absent.eps".into()], inputs.clone());
    let Event::Error(_, retry) = wait()? else {
        anyhow::bail!("invalid batch accepted")
    };
    anyhow::ensure!(retry.missing_eps(&inputs) == Some(figure), "lost EPS retry");
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(target_os = "linux", ignore = "requires pdfLaTeX and Poppler")]
#[test]
fn typing_during_a_build_then_returning_to_the_saved_text() -> anyhow::Result<()> {
    use std::fs;
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let path = root.join("main.tex");
    let doc = |body: &str| {
        format!(
            "% !TeX program = pdflatex\n\\documentclass{{article}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"
        )
    };
    fs::write(&path, doc("First"))?;
    let external = crate::project::external::External::default();
    let worker = Worker::start(
        root.clone(),
        "main.tex".into(),
        Repaint::default(),
        true,
        false,
        false,
        external.clone(),
    );
    let expire = Instant::now() + Duration::from_secs(90);
    let next = || {
        worker
            .events
            .recv_timeout(expire.saturating_duration_since(Instant::now()))
    };
    loop {
        match next()?.1 {
            Event::Built(..) => break,
            Event::Error(msg, _) => anyhow::bail!("{msg}"),
            _ => (),
        }
    }
    let saved = doc("Saved.");
    external.save(
        &root,
        std::path::Path::new("main.tex"),
        &doc("First"),
        &saved,
    )?;
    worker.saved(0);
    let mut attempts = 0;
    loop {
        let (revision, event) = next()?;
        if revision != worker.revision() {
            continue;
        }
        match event {
            Event::Changed(..) => {
                attempts += 1;
                if attempts == 1 {
                    // A new keystroke then undo before autosave. Neither
                    // modifies the file, so no new disk revision will arrive.
                    worker.editing();
                }
            }
            Event::Built(edition, ..) => {
                assert_eq!(
                    edition.inputs.texts[std::path::Path::new("main.tex")],
                    saved
                );
                assert_eq!(attempts, 2);
                return Ok(());
            }
            Event::Error(msg, _) => anyhow::bail!("{msg}"),
            _ => (),
        }
    }
}

#[test]
fn manual_open_can_finish_before_the_window_and_wake_it_later() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    for name in ["paper.tex", "paper.typ"] {
        std::fs::write(root.join(name), "First")?;
        let repaint = Repaint::default();
        let worker = Worker::start(
            root.clone(),
            name.into(),
            repaint.clone(),
            false,
            false,
            false,
            Default::default(),
        );
        let next = || worker.events.recv_timeout(Duration::from_secs(3));
        assert!(matches!(next()?, (0, Event::Observed(_))));
        let ctx = eframe::egui::Context::default();
        let (tx, rx) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = tx.send(());
        });
        repaint.attach(ctx);
        worker.saved(0);
        assert!(matches!(next()?, (1, Event::Observed(_))));
        rx.recv_timeout(Duration::from_secs(3))?;
    }
    Ok(())
}

#[test]
fn an_external_change_discovered_by_a_scan_wakes_the_editor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    for name in ["paper.tex", "paper.typ"] {
        let file = std::path::Path::new(name);
        std::fs::write(root.join(file), "After")?;
        let external = crate::project::external::External::default();
        external.local(file, "Before");
        let ctx = eframe::egui::Context::default();
        let (tx, rx) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = tx.send(());
        });
        // Nothing is written after the directory watch starts.
        let _worker = Worker::start(
            root.clone(),
            file.to_owned(),
            ctx,
            false,
            false,
            false,
            external.clone(),
        );
        rx.recv_timeout(Duration::from_secs(3))?;
        assert_eq!(external.file().as_deref(), Some(file));
    }
    Ok(())
}
