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
    after_save: Option<Box<dyn FnOnce() + Send>>,
    stop: Arc<AtomicBool>,
    frames: mpsc::Receiver<live::Frame>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
impl Editor {
    pub(super) fn han_edit(&self, file: &Path, text: &str) -> Option<Pending> {
        if !self.pending
            || !self.raster_ready
            || self.reviewing
            || !self.dirty()
            || self.inline.is_some()
            || self.block.is_some()
            || self.error.is_some()
        {
            return None;
        }
        let doc = self.edition.as_ref()?;
        let before = doc.inputs.texts.get(file)?;
        if self.base != *before || !Arc::ptr_eq(self.inputs.as_ref()?, &doc.inputs) {
            return None;
        }
        let warm =
            self.renderer.standby.as_ref().filter(|w| {
                project::is_tex(file) && w.accepts(doc, before, text, file == self.main)
            });
        let change = typeset::han::change(before, text)
            .map(Change::Han)
            .or_else(|| {
                if doc.driver != "-pdf" {
                    return None;
                }
                typeset::digits::change(before, text).map(Change::Digits)
            })
            .or_else(|| {
                let warm = self.renderer.caption.as_ref()?;
                Some(Change::Caption(
                    typeset::caption::change(before, text, doc.driver)?,
                    warm.clone(),
                ))
            })
            .or_else(|| warm.cloned().map(Change::Pass))?;
        let (doc, page, proof) = (doc.clone(), self.page, self.proof.as_ref()?.clone());
        let (root, main, file) = (self.root.clone(), self.main.clone(), file.to_owned());
        let text = text.to_owned();
        let repaint = self.renderer.repaint.clone();
        let (tx, frames) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let delayed = matches!(change, Change::Pass(_));
        let mut pending = Pending {
            after_save: None,
            stop: stop.clone(),
            frames,
        };
        // A local substitution may fail on ambiguous glyphs. Only consume
        // the native pass if this edit survives until the editor saves it.
        let fallback = warm.filter(|_| !delayed).map(|w| {
            let (saved, gate) = mpsc::channel();
            pending.after_save = Some(Box::new(move || {
                let _ = saved.send(());
            }));
            (w.clone(), gate)
        });
        let submit = move || {
            let result = match change {
                Change::Han(c) => c.render(&doc, &proof, &file, page, &stop),
                Change::Digits(c) => c.render(&doc, &proof, &file, page, &stop),
                Change::Pass(w) => w.render(&doc, &file, &text, page, &stop),
                Change::Caption(c, warm) => c.render(&doc, &proof, &file, page, &stop, warm),
            };
            let result = result.or_else(|e| match fallback {
                Some((w, gate)) if gate.recv().is_ok() => w.render(&doc, &file, &text, page, &stop),
                _ => Err(e),
            });
            let pixels = match result {
                Ok(image) => image,
                Err(_e) => {
                    #[cfg(test)]
                    eprintln!("local preview skipped: {_e:#}");
                    return;
                }
            };
            let old = &doc.inputs;
            if !stop.load(Ordering::Relaxed)
                && pixels.size == proof.size
                && let Some(frame) = picture_patch(&proof, &pixels, doc.pages[page].size)
                && let Ok(now) = project::Inputs::read(&root, &main)
                && old.matches_edit(&now, &file, &text)
                && tx.send(frame).is_ok()
            {
                repaint.request_repaint();
            }
        };
        // A single native pass is consumable. Reuse the editor's existing
        // save boundary so another keystroke can replace this request.
        if delayed {
            pending.after_save = Some(Box::new(submit));
        } else {
            thread::spawn(submit);
        }
        Some(pending)
    }

    pub(in crate::editor) fn submit_saved_preview(&mut self) {
        if let Some(job) = self.renderer.han.as_mut().and_then(|p| p.after_save.take()) {
            thread::spawn(job);
        }
    }

    pub(super) fn poll_han(&mut self) {
        if self.pending
            && self.raster_ready
            && !self.reviewing
            && self.live_image.is_none()
            && let Some(pending) = self.renderer.han.as_ref()
            && let Ok(frame) = pending.frames.try_recv()
        {
            self.renderer.han = None;
            self.live_image = self.patch(frame);
            if self.live_image.is_some() {
                self.status = "已预览改字，正在更新全篇".into();
            }
        }
    }
}
