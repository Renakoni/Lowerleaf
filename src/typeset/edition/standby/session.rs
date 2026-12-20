//! Private engines pause on source lines. pdfTeX can also wait after a proof.
//! The final compiler never participates in this conversation.
use super::*;
use std::io::{BufRead, BufReader};
use std::process::{ChildStdout, Command, Stdio};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pause {
    Source,
    Finished,
}

struct Snapshot {
    prefix: usize,
    writers: Vec<PathBuf>,
    auxiliary: Auxiliary,
}

type Event = (Pause, Option<Snapshot>);

pub(super) struct Session {
    idle: Arc<AtomicBool>,
    notices: mpsc::Receiver<Event>,
    waiting: Option<Pause>,
    saved: Option<Snapshot>,
}

pub(super) struct Monitor {
    idle: Arc<AtomicBool>,
    armed: Arc<AtomicBool>,
    notices: mpsc::Sender<Event>,
    pdf: PathBuf,
}

pub(super) fn pair(pdf: PathBuf, armed: Arc<AtomicBool>) -> (Session, Monitor) {
    let (tx, rx) = mpsc::channel();
    let idle = Arc::new(AtomicBool::new(false));
    (
        Session {
            idle: idle.clone(),
            notices: rx,
            waiting: None,
            saved: None,
        },
        Monitor {
            idle,
            armed,
            notices: tx,
            pdf,
        },
    )
}

impl Monitor {
    pub(super) fn run(self, cmd: Command, input: Stdio, stop: &AtomicBool) -> Result<()> {
        let flag = self.idle.clone();
        crate::typeset::process::dialogue(cmd, input, stop, &flag, move |pipe| self.read(pipe))
    }

    fn read(self, output: ChildStdout) -> Result<()> {
        let mut writers = Vec::new();
        for row in BufReader::new(output).lines() {
            let row = row?;
            let (pause, saved) = match row.as_str() {
                "P" => (Pause::Source, None),
                "D" => (Pause::Finished, None),
                s if s.starts_with("S ") => {
                    // All writers were flushed. TeX waits here until either
                    // a later scroll target or the first actual edit arrives.
                    let saved = Snapshot {
                        prefix: s[2..].parse()?,
                        writers: std::mem::take(&mut writers),
                        auxiliary: auxiliary_state(&self.pdf).context("auxiliary checkpoint")?,
                    };
                    (Pause::Source, Some(saved))
                }
                _ => {
                    writers.push(PathBuf::from(
                        row.strip_prefix('+').context("preview protocol")?,
                    ));
                    continue;
                }
            };
            if pause == Pause::Source {
                self.armed.store(saved.is_some(), Ordering::Release);
            }
            self.idle.store(true, Ordering::Release);
            if self.notices.send((pause, saved)).is_err() {
                break;
            }
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn writing(&self, path: &Path) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|s| s.writers.iter().any(|name| path.ends_with(name)))
    }

    pub(super) fn prefix(&self) -> Option<usize> {
        self.saved.as_ref().map(|s| s.prefix)
    }

    pub(super) fn wait(&mut self, at: Pause, stop: &AtomicBool) -> Result<()> {
        if self.waiting.is_none() {
            let (pause, snapshot) = receive(&self.notices, stop)?;
            if pause == Pause::Source {
                self.saved = snapshot;
            }
            self.waiting = Some(pause);
        }
        ensure!(self.waiting == Some(at), "unexpected TeX progress");
        Ok(())
    }

    pub(super) fn wake(&mut self) {
        self.waiting = None;
        self.idle.store(false, Ordering::Release);
    }
}

impl Ready {
    pub(super) fn wake(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.wake();
        }
    }

    pub(super) fn finished(&mut self, stop: &AtomicBool) -> Result<()> {
        self.session
            .as_mut()
            .context("preview session")?
            .wait(Pause::Finished, stop)
    }

    // A pause in the token loop can precede the requested source line.
    pub(super) fn shorten(&mut self, file: &Path, before: &str, text: &str) -> Option<()> {
        let saved = self.session.as_ref()?.saved.as_ref()?;
        if !text.starts_with(before.get(..saved.prefix)?) {
            return None;
        }
        fs::OpenOptions::new()
            .write(true)
            .open(self.folder.path().join(file))
            .ok()?
            .set_len(saved.prefix as u64)
            .ok()?;
        self.prefix = saved.prefix;
        Some(())
    }

    // The output directory stays private. A preview still on screen owns
    // its PDF until the last page reader drops it. Usually the old proof
    // has already been released, so both transfers are simple renames.
    pub(super) fn reset(
        &mut self,
        doc: &Edition,
        pdf: &Path,
        source: &Path,
        last: &Auxiliary,
    ) -> Result<()> {
        let session = self.session.as_ref().context("preview session")?;
        let saved = session.saved.as_ref().context("saved files")?;
        let work = self.folder.path();
        fs::OpenOptions::new()
            .write(true)
            .open(source)?
            .set_len(self.prefix as u64)?;
        if session.writing(pdf) {
            if let Some(mut dir) = self.proof.take()
                && !pdf.exists()
            {
                let file = dir.path().join("draft.pdf");
                if Arc::get_mut(&mut dir).is_none() || fs::rename(&file, pdf).is_err() {
                    fs::copy(file, pdf)?;
                }
            }
        } else {
            // Before first shipout the preview name still referred to the
            // protected previous edition. Restore that binding too.
            self.proof = None;
            if pdf.exists() {
                fs::remove_file(pdf)?;
            }
            if self.folder._previous.is_some() {
                fs::hard_link(&doc.pdf, pdf)?;
            } else {
                fs::copy(&doc.pdf, pdf)?;
            }
        }
        let sync = pdf.with_extension("synctex");
        let busy = pdf.with_extension("synctex(busy)");
        if session.writing(&busy) {
            fs::rename(sync, busy)?;
        } else if sync.is_file() {
            fs::remove_file(sync)?;
        }
        ensure!(last.keys().eq(saved.auxiliary.keys()), "output set changed");
        for (file, bytes) in &saved.auxiliary {
            let target = work.join(".lowerleaf").join(file);
            // The engine truncates open output streams when it resumes.
            // A file closed and rewritten by the tail needs its actual bytes.
            if last[file] != *bytes && !(session.writing(&target) && last[file].starts_with(bytes))
            {
                fs::write(target, bytes)?;
            }
        }
        fs::write(work.join(MARK), b"\\endinput\n")?;
        if self.reads {
            fs::remove_file(work.join(READS))?;
            self.reads = false;
        }
        Ok(())
    }
}
