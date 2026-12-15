use super::{Compiler, Edition, compiler::Preview, log::CompileLog};
use crate::project::Inputs;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const QUIET: Duration = Duration::from_millis(360);

pub enum Event {
    Changed(Arc<Inputs>, Option<super::picture::Replacement>),
    FirstPage(super::compiler::Cover),
    Converting(Option<(usize, usize)>),
    Built(Arc<Edition>, CompileLog),
    Error(String, CompileLog),
}

pub struct Worker {
    pub events: mpsc::Receiver<(u64, Event)>,
    eps: mpsc::Sender<(Vec<PathBuf>, Arc<Inputs>)>,
    wake: mpsc::SyncSender<()>,
    revision: Arc<AtomicU64>,
    edited: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
    review: Arc<AtomicBool>,
}
impl Worker {
    pub fn start(root: PathBuf, main: PathBuf, ctx: eframe::egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        let (eps, requests) = mpsc::channel();
        let (wake, rx) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        crate::platform::windows::watch(&root, wake.clone(), stop.clone());
        let cancelled = stop.clone();
        let review = Arc::new(AtomicBool::new(false));
        let mode = review.clone();
        let revision = Arc::new(AtomicU64::new(0));
        let latest = revision.clone();
        let edited = Arc::new(Mutex::new(None::<Instant>));
        let activity = edited.clone();
        thread::spawn(move || {
            let publish = |rev, e| {
                let _ = tx.send((rev, e));
                ctx.request_repaint();
            };
            let mut compiler =
                match Compiler::last_project(&root, &main).or_else(|_| Compiler::new()) {
                    Ok(c) => c,
                    Err(e) => {
                        publish(
                            latest.load(Ordering::Acquire),
                            Event::Error(e.to_string(), CompileLog::default()),
                        );
                        return;
                    }
                };
            let mut accepted_edition: Option<Arc<Edition>> = None;
            let mut observed = None;
            let mut previous_revision = 0;
            let mut interrupted: Option<(Arc<Inputs>, super::picture::Replacement)> = None;
            let mut last_export = None;
            'work: while !cancelled.load(Ordering::Relaxed) {
                // A saved intermediate revision can arrive halfway through a typing burst.
                // Wait for quiet before handing TeX the mirror. Explicit refresh clears this delay.
                let quiet = activity
                    .lock()
                    .unwrap()
                    .map_or(Duration::ZERO, |t| QUIET.saturating_sub(t.elapsed()));
                if !quiet.is_zero() {
                    if rx.recv_timeout(quiet) == Err(mpsc::RecvTimeoutError::Disconnected) {
                        break;
                    }
                    continue;
                }
                let rev = latest.load(Ordering::Acquire);
                let reviewing = mode.load(Ordering::Acquire);
                let read = || crate::project::revisions::Revisions::inputs(&root, &main, reviewing);
                match read() {
                    Ok(input)
                        if previous_revision != rev || Some(&input) != observed.as_deref() =>
                    {
                        let input = Arc::new(input);
                        let first = observed.is_none();
                        observed = Some(input.clone());
                        previous_revision = rev;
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
                            if picture.is_some()
                                && !replaced.get()
                                && rx.try_recv().is_ok()
                                && read().is_ok_and(|now| now != *input)
                            {
                                replaced.set(true);
                            }
                            !replaced.get() && latest.load(Ordering::Acquire) == rev
                        };
                        let cover = |image| publish(rev, Event::FirstPage(image));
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
                                log = CompileLog::read(&log_path);
                                if log.missing_eps(&input).is_some() {
                                    log.entries.push(super::log::Entry {
                                        level: super::log::Level::Error,
                                        message: message.clone(),
                                    });
                                }
                            }
                            publish(rev, Event::Error(message, log));
                            continue;
                        }
                        let previous_log = modified();
                        let result = compiler
                            .compile_with_preview(
                                &root,
                                &main,
                                input.clone(),
                                &cancelled,
                                if first {
                                    Some(Preview::Cover(&cover))
                                } else if reviewing {
                                    None
                                } else {
                                    accepted_edition.as_deref().map(Preview::Previous)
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
                        if cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        // Never publish an interrupted pass or an error from an obsolete revision.
                        if latest.load(Ordering::Acquire) != rev
                            || replaced.get()
                            || !read().is_ok_and(|now| now == *input)
                        {
                            if latest.load(Ordering::Acquire) == rev {
                                interrupted = picture.map(|p| (input, p));
                            }
                            observed = None;
                            continue;
                        }
                        // latexmk may reuse a successful build. A failed launch must not
                        // attribute the previous build's diagnostics to this revision.
                        let log = if result.is_ok() || modified() != previous_log {
                            CompileLog::read(&log_path)
                        } else {
                            CompileLog::default()
                        };
                        match result {
                            Ok(edition) => {
                                let edition = Arc::new(edition);
                                if !reviewing {
                                    accepted_edition = Some(edition.clone());
                                }
                                publish(rev, Event::Built(edition, log));
                            }
                            Err(e) => publish(rev, Event::Error(format!("{e:#}"), log)),
                        }
                    }
                    Err(e) => {
                        interrupted = None;
                        observed = None;
                        publish(rev, Event::Error(format!("{e:#}"), CompileLog::default()));
                    }
                    _ => {}
                }
                match rx.recv_timeout(Duration::from_millis(550)) {
                    Ok(()) => while rx.try_recv().is_ok() {},
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            events,
            eps,
            wake,
            revision,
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
            self.refresh();
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub fn editing(&self) {
        *self.edited.lock().unwrap() = Some(Instant::now());
    }
    pub fn saved(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        let _ = self.wake.try_send(());
    }
    pub fn refresh(&self) {
        *self.edited.lock().unwrap() = None;
        self.saved();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.wake.try_send(());
    }
}
