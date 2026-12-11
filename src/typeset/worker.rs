use super::{Compiler, Edition};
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

pub enum Event {
    Changed(Arc<Inputs>),
    FirstPage(eframe::egui::ColorImage),
    Built(Arc<Edition>),
    Error(String),
}

pub struct Worker {
    pub events: mpsc::Receiver<(u64, Event)>,
    wake: mpsc::Sender<()>,
    revision: Arc<AtomicU64>,
    edited: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
    review: Arc<AtomicBool>,
}
impl Worker {
    pub fn start(root: PathBuf, main: PathBuf, ctx: eframe::egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        let (wake, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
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
                        publish(latest.load(Ordering::Acquire), Event::Error(e.to_string()));
                        return;
                    }
                };
            let mut accepted_edition: Option<Arc<Edition>> = None;
            let mut observed = None;
            let mut previous_revision = 0;
            while !cancelled.load(Ordering::Relaxed) {
                // A saved intermediate revision can arrive halfway through a typing burst.
                // Wait for quiet before handing TeX the mirror. Explicit refresh clears this delay.
                let quiet = activity.lock().unwrap().map_or(Duration::ZERO, |t| {
                    Duration::from_millis(360).saturating_sub(t.elapsed())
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
                match read() {
                    Ok(input)
                        if previous_revision != rev || Some(&input) != observed.as_deref() =>
                    {
                        let input = Arc::new(input);
                        let first = observed.is_none();
                        observed = Some(input.clone());
                        previous_revision = rev;
                        publish(rev, Event::Changed(input.clone()));
                        let cover = |image| publish(rev, Event::FirstPage(image));
                        let result = compiler
                            .compile_with_preview(
                                &root,
                                &main,
                                input.clone(),
                                &cancelled,
                                first.then_some(&cover),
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
                        // Keep latexmk's completed auxiliary files for the next pass, but never
                        // publish a superseded PDF or an error from a superseded revision.
                        if latest.load(Ordering::Acquire) != rev
                            || !read().is_ok_and(|now| now == *input)
                        {
                            observed = None;
                            continue;
                        }
                        match result {
                            Ok(edition) => {
                                let edition = Arc::new(edition);
                                if !reviewing {
                                    accepted_edition = Some(edition.clone());
                                }
                                publish(rev, Event::Built(edition));
                            }
                            Err(e) => publish(rev, Event::Error(format!("{e:#}"))),
                        }
                    }
                    Err(e) => {
                        observed = None;
                        publish(rev, Event::Error(format!("{e:#}")));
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
            wake,
            revision,
            edited,
            stop,
            review,
        }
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
        let _ = self.wake.send(());
    }
    pub fn refresh(&self) {
        *self.edited.lock().unwrap() = None;
        self.saved();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.wake.send(());
    }
}
