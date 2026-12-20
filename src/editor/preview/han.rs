//! Background draft only. Dropping a job cancels it and disconnects its result.
use super::*;
use crate::typeset;
use std::sync::atomic::Ordering;

enum Change {
    Han(typeset::han::Change),
    Digits(typeset::digits::Change),
    Pass(Arc<typeset::standby::Warm>),
    Caption(typeset::caption::Change, typeset::caption::Warm),
}

pub(super) struct Pending {
    work: Option<Box<dyn FnOnce() + Send>>,
    saved: Option<mpsc::Sender<()>>,
    stop: Arc<AtomicBool>,
    frames: mpsc::Receiver<(usize, Option<Arc<live::Frame>>, bool)>,
    raster_gen: u64,
    turns: Option<mpsc::Sender<(usize, Weak<egui::ColorImage>)>>,
}
impl Pending {
    pub(super) fn deferred(&self) -> bool {
        self.work.is_some()
    }

    fn wait_for_save(&mut self) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        self.saved = Some(tx);
        rx
    }

    pub(super) fn follows_page(&self) -> bool {
        self.turns.is_some()
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Editor {
    pub(super) fn han_edit(&self, file: &Path, text: &str) -> Option<Pending> {
        if !self.pending || self.inline.is_some() || self.block.is_some() {
            return None;
        }
        let doc = self.edition.as_ref()?;
        let before = doc.inputs.texts.get(file)?;
        // Undo can return to the last save while its edition is still pending.
        if !self.dirty() && (self.changed.is_none() || before == text) {
            return None;
        }
        let reviewing = self.reviewing;
        let warm = self.renderer.standby.as_ref().filter(|w| {
            self.live.as_ref().is_none_or(|l| !l.has_page_worker())
                && project::is_tex(file)
                && w.accepts(doc)
        });
        // Match the entire change against the drawn edition. A previous
        // autosave can already be on disk while that edition is still shown.
        // After a failed save only the native pass rechecks the corrected
        // inputs on disk. Keep local substitutions disabled until then.
        // send_live checked that the displayed pixels still match the
        // source base. Only use native TeX while replacing that page.
        let change = if !self.raster_ready
            || reviewing
            || self.error.is_some()
            || !self.inputs.as_ref().is_some_and(|inputs| {
                Arc::ptr_eq(inputs, &doc.inputs)
                    || doc.inputs.matches_edit(inputs, file, &self.base)
            }) {
            None
        } else {
            typeset::han::change(before, text)
                .map(Change::Han)
                .or_else(|| {
                    if doc.driver != "-pdf" {
                        return None;
                    }
                    typeset::digits::change(before, text).map(Change::Digits)
                })
                .or_else(|| {
                    Some(Change::Caption(
                        typeset::caption::change(before, text, doc.driver)?,
                        self.renderer.caption.clone(),
                    ))
                })
        }
        .or_else(|| warm.cloned().map(Change::Pass))?;
        let (doc, page, proof) = (doc.clone(), self.page, self.proof.as_ref()?.clone());
        let (root, main, file) = (self.root.clone(), self.main.clone(), file.to_owned());
        let text = self.saved_newlines(text).unwrap_or_else(|| text.to_owned());
        let repaint = self.renderer.repaint.clone();
        let (tx, frames) = mpsc::channel();
        let (turn, requests) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let delayed = matches!(change, Change::Pass(_));
        let intermediate = (!delayed && self.base != *before).then(|| self.base.clone());
        if let Change::Pass(w) = &change {
            w.prepare_image(page, &proof);
        }
        let mut pending = Pending {
            work: None,
            saved: None,
            stop: stop.clone(),
            frames,
            raster_gen: self.raster_gen,
            // A failed local substitution can still deliver a native proof.
            turns: warm.is_some().then_some(turn),
        };
        // A local substitution may fail on ambiguous glyphs. Only consume
        // the native pass if this edit survives until the editor saves it.
        let fallback = warm
            .filter(|_| !delayed)
            .map(|w| (w.clone(), pending.wait_for_save()));
        // A parked pass can work on the editor buffer during autosave.
        // Keep its pixels private until the saved inputs match this edit.
        let signal = delayed.then(|| pending.wait_for_save());
        let submit = move || {
            let diff = |n: usize, base: &egui::ColorImage, result: Result<egui::ColorImage>| {
                let pixels = result?;
                anyhow::ensure!(pixels.size == base.size && !stop.load(Ordering::Relaxed));
                Ok(picture_patch(base, &pixels, doc.pages[n].size).map(Arc::new))
            };
            let emit = |n, result: Result<Option<Arc<live::Frame>>>, saved: bool| {
                let frame = match result {
                    Ok(frame) => frame,
                    Err(_e) => {
                        #[cfg(test)]
                        eprintln!("local preview skipped: {_e:#}");
                        return;
                    }
                };
                if !stop.load(Ordering::Relaxed)
                    && let Ok(now) = project::revisions::Revisions::inputs(&root, &main, reviewing)
                    && now.driver(&main) == doc.driver
                    && let Some(disk) = now.texts.get(&file)
                    && (disk == &text
                        || (!saved
                            && disk == intermediate.as_ref().unwrap_or(&doc.inputs.texts[&file])))
                    && doc.inputs.matches_edit(&now, &file, disk)
                    && tx.send((n, frame, saved)).is_ok()
                {
                    repaint.request_repaint();
                }
            };
            let native = |w: Arc<typeset::standby::Warm>| {
                let pages = match w.typeset(&doc, &file, &text, page, &stop) {
                    Ok(pages) => pages,
                    Err(e) => return emit(page, Err(e), true),
                };
                let mut signal = signal;
                let mut recent =
                    HashMap::<usize, (Weak<egui::ColorImage>, Option<Arc<live::Frame>>)>::new();
                let mut next = Some((page, Arc::downgrade(&proof)));
                while let Some(request) = next {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // A turn can arrive during TeX's first pass. Even
                    // the first raster should follow the latest page.
                    let (n, key) = requests.try_iter().last().unwrap_or(request);
                    if let Some(base) = key.upgrade() {
                        // Keep only the changed regions of resident pages. A
                        // new base needs its own comparison, even on a return.
                        let frame = match recent.get(&n) {
                            Some((old, frame)) if key.ptr_eq(old) => Ok(frame.clone()),
                            _ => {
                                let result = diff(n, &base, pages.draw(&doc, n, &stop));
                                if let Ok(frame) = &result {
                                    recent.retain(|_, (p, _)| p.strong_count() != 0);
                                    recent.insert(n, (key, frame.clone()));
                                }
                                result
                            }
                        };
                        if let Some(rx) = signal.take()
                            && rx.recv().is_err()
                        {
                            return;
                        }
                        emit(n, frame, true);
                    }
                    next = requests.recv().ok();
                }
            };
            let result = match change {
                Change::Han(c) => c.render(&doc, &proof, &file, page, &stop),
                Change::Digits(c) => c.render(&doc, &proof, &file, page, &stop),
                Change::Pass(w) => return native(w),
                Change::Caption(c, warm) => c.render(&doc, &proof, &file, page, &stop, warm),
            };
            if result.is_err()
                && let Some((w, gate)) = fallback
                && gate.recv().is_ok()
            {
                return native(w);
            }
            emit(page, diff(page, &proof, result), false);
        };
        // The next keystroke can replace the request before autosave.
        if delayed {
            pending.work = Some(Box::new(submit));
        } else {
            thread::spawn(submit);
        }
        Some(pending)
    }

    pub(in crate::editor) fn try_preview(&mut self) {
        if !self.external_pending()
            && let Some(pending) = self.session.renderer.han.as_mut()
            && pending.deferred()
            && self
                .session
                .renderer
                .standby
                .as_ref()
                .is_some_and(|w| w.can_resume())
            && let Some(job) = pending.work.take()
        {
            thread::spawn(job);
        }
    }

    pub(in crate::editor) fn submit_saved_preview(&mut self) {
        if self.external_pending() {
            self.renderer.han = None;
            return;
        }
        // After an autosave the next key can interrupt a claimed pass.
        // Let the next verified paragraph request its prefix again.
        #[cfg(windows)]
        if self.live.is_some()
            && !self.reviewing
            && self.renderer.standby.is_none()
            && self
                .edition
                .as_ref()
                .is_some_and(|doc| self.worker.can_read(doc))
        {
            self.renderer.reading = true;
        }
        if let Some(pending) = self.renderer.han.as_mut() {
            if let Some(tx) = pending.saved.take() {
                let _ = tx.send(());
            }
            if let Some(job) = pending.work.take() {
                thread::spawn(job);
            }
        }
    }

    pub(super) fn poll_han(&mut self) {
        if self.pending
            && self.live_image.is_none()
            && self.texture.is_some()
            && let Some(pending) = self.session.renderer.han.as_mut()
        {
            // A quick turn away and back can clear the patch without
            // ever drawing the other page.
            if pending.raster_gen != self.session.raster_gen
                && let (Some(tx), Some(base)) = (&pending.turns, &self.session.proof)
            {
                pending.raster_gen = self.session.raster_gen;
                let _ = tx.send((self.session.page, Arc::downgrade(base)));
            }
            while let Ok((n, frame, native)) = pending.frames.try_recv() {
                if native && n != self.session.page {
                    continue;
                }
                if !native {
                    self.renderer.han = None;
                }
                if n == self.page {
                    if let Some(frame) = frame {
                        self.show_page_preview(&frame, native);
                    } else {
                        // This revision actually matches the underlying proof.
                        self.prior_image = None;
                    }
                }
                break;
            }
        }
    }
}
