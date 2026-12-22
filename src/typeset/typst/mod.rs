//! A single long-lived compiler per Typst project. Only the newest draft is kept.
mod pipe;
#[path = "../../../typst-engine/src/protocol.rs"]
mod protocol;

use super::{
    Event,
    log::{CompileLog, Entry, Level},
};
use crate::project::Inputs;
use anyhow::{Result, ensure};
use eframe::egui::ColorImage;
use pipe::{ChildSlot, Pipe};
pub(crate) use protocol::View;
use protocol::{Diagnostic, Reply, Request};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub(crate) fn package(
    spec: &typst_syntax::package::PackageSpec,
    stop: &AtomicBool,
) -> Result<PathBuf> {
    let mut cmd = crate::platform::command(pipe::executable()?);
    cmd.arg("--package").arg(spec.to_string());
    let data = super::process::capture(cmd, std::process::Stdio::null(), stop, 120)?;
    Ok(serde_json::from_slice(&data)?)
}

pub(crate) struct Proof {
    pub inputs: Arc<Inputs>,
    pub sizes: Vec<[f32; 2]>,
    pub words: Option<usize>,
    pub pdf: tempfile::NamedTempFile,
    pub serial: u64,
    pub frame: Option<u64>,
    pub sources: Vec<PathBuf>,
}

impl Proof {
    pub fn matches(&self, now: &Inputs) -> bool {
        self.inputs.matches_typst(now, &self.sources)
    }
}
pub(crate) enum Update {
    Inputs(Arc<Inputs>),
    Preview {
        inputs: Arc<Inputs>,
        page: usize,
        id: u64,
        pos: Option<[usize; 2]>,
        image: Option<ColorImage>,
    },
    Layout(Option<Proof>, CompileLog, bool),
    Image(u64, usize, Option<u64>, ColorImage),
    Source(PathBuf, usize),
    Position(usize, [f32; 2]),
    Note(String),
    PageError(u64, usize, String),
}

#[derive(Clone)]
struct Draft {
    file: PathBuf,
    text: String,
    page: Option<View>,
}

#[derive(Clone, Default)]
struct Submission {
    draft: Option<Draft>,
    finish_after: Option<Instant>,
}

#[derive(Clone)]
pub(crate) struct Client {
    submission: Arc<Mutex<Submission>>,
    requests: mpsc::Sender<(u64, Request)>,
    wake: mpsc::SyncSender<()>,
    download: Arc<AtomicBool>,
    initial_download: Arc<AtomicBool>,
    process: ChildSlot,
}
impl Client {
    pub fn draft(&self, file: &Path, text: String, page: Option<View>) {
        *self.submission.lock().unwrap() = Submission {
            draft: Some(Draft {
                file: file.into(),
                text,
                page,
            }),
            finish_after: None,
        };
    }
    pub fn committed(&self, file: &Path, text: &str, automatic: bool) -> bool {
        let mut submission = self.submission.lock().unwrap();
        if submission
            .draft
            .as_ref()
            .is_some_and(|d| d.file == file && d.text == text)
        {
            submission.draft = None;
            // Finish owns the same pipe as live edits. After autosave let
            // resumed typing supersede the PDF job without delaying the write.
            submission.finish_after = (cfg!(target_os = "linux") && automatic)
                .then(|| Instant::now() + Duration::from_millis(100));
            let _ = self.wake.try_send(());
            true
        } else {
            false
        }
    }
    pub fn clear(&self) {
        *self.submission.lock().unwrap() = Submission::default()
    }
    pub fn allow_downloads(&self) {
        self.download.store(true, Ordering::Release);
    }
    pub fn init_template(&self) {
        self.initial_download.store(true, Ordering::Release);
    }
    pub fn stop(&self) {
        if let Some(child) = self.process.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
    fn send(&self, serial: u64, request: Request) {
        let _ = self.requests.send((serial, request));
        let _ = self.wake.try_send(());
    }
    pub fn page(&self, proof: &Proof, index: usize, active: bool) {
        self.send(
            proof.serial,
            Request::Page {
                index,
                active,
                edge: super::Edition::RASTER_EDGE,
                cached_pdf: Some(proof.pdf.path().to_owned()),
            },
        )
    }
    pub fn locate(&self, serial: u64, file: PathBuf, byte: usize) {
        self.send(serial, Request::Locate { file, byte })
    }
    pub fn hit(&self, serial: u64, index: usize, point: [f32; 2]) {
        self.send(serial, Request::Hit { index, point })
    }
}

fn log(notes: Vec<Diagnostic>, inputs: &Inputs) -> CompileLog {
    let mut log = CompileLog::default();
    for d in notes {
        let location = d
            .location
            .filter(|(file, _)| inputs.texts.contains_key(file));
        let level = if d.error {
            Level::Error
        } else {
            Level::Warning
        };
        let prefix = location
            .as_ref()
            .map(|(file, n)| format!("{}:{n}: ", file.display()))
            .unwrap_or_default();
        log.raw.push_str(&format!(
            "{prefix}{}: {}\n",
            if d.error { "error" } else { "warning" },
            d.message
        ));
        if !log
            .entries
            .iter()
            .any(|e| e.message == d.message && e.location == location && e.level == level)
        {
            log.entries.push(Entry {
                message: d.message,
                location,
                level,
            });
        }
    }
    log
}

fn build(
    pipe: &mut Pipe,
    inputs: Arc<Inputs>,
    serial: u64,
    download: bool,
    page: Option<View>,
) -> Result<Update> {
    let reply = pipe.build(&inputs, download, page)?;
    if let (
        Some(view),
        Reply::Preview {
            id,
            pos,
            width,
            height,
        },
    ) = (page, &reply)
    {
        let image = (*width != 0)
            .then(|| pipe.image(*width, *height))
            .transpose()?;
        return Ok(Update::Preview {
            inputs,
            page: view.index,
            id: *id,
            pos: *pos,
            image,
        });
    }
    layout(pipe, inputs, serial, reply)
}

fn layout(pipe: &mut Pipe, inputs: Arc<Inputs>, serial: u64, reply: Reply) -> Result<Update> {
    match reply {
        Reply::Layout {
            frame,
            sizes,
            words,
            sources,
            diagnostics,
            missing_package,
            bytes,
        } => {
            let log = log(diagnostics, &inputs);
            let proof = if bytes == 0 {
                None
            } else {
                ensure!(!sizes.is_empty(), "Typst 没有输出页面");
                Some(Proof {
                    pdf: pipe.pdf(bytes)?,
                    sizes,
                    words,
                    sources,
                    inputs,
                    serial,
                    frame,
                })
            };
            Ok(Update::Layout(proof, log, missing_package))
        }
        Reply::Error(message) => anyhow::bail!(message),
        _ => anyhow::bail!("Typst 排版请求返回了意外结果"),
    }
}

fn query(pipe: &mut Pipe, serial: u64, request: Request) -> Result<Update> {
    Ok(match (pipe.request(&request)?, request) {
        (
            Reply::Pixels {
                width,
                height,
                frame,
            },
            Request::Page { index, .. },
        ) => Update::Image(serial, index, frame, pipe.image(width, height)?),
        (Reply::Source { file, byte }, _) => Update::Source(file, byte),
        (Reply::Position { index, point }, _) => Update::Position(index, point),
        (Reply::Error(message), Request::Page { index, .. }) => {
            Update::PageError(serial, index, message)
        }
        (Reply::Error(message), _) => Update::Note(message),
        _ => anyhow::bail!("Typst 定位请求返回了意外结果"),
    })
}

pub(super) struct Scheduler {
    pub schedule: super::worker::Schedule,
    pub external: crate::project::external::External,
    pub root: PathBuf,
    pub main: PathBuf,
    pub ctx: super::worker::Repaint,
    pub tx: mpsc::Sender<(u64, Event)>,
    pub rx: mpsc::Receiver<()>,
    pub revision: Arc<AtomicU64>,
    pub stop: Arc<AtomicBool>,
}

impl Scheduler {
    pub fn start(self, wake: mpsc::SyncSender<()>) -> Client {
        let (requests, commands) = mpsc::channel();
        let client = Client {
            submission: Default::default(),
            requests,
            wake,
            download: Default::default(),
            initial_download: Default::default(),
            process: Default::default(),
        };
        let channel = client.clone();
        std::thread::spawn(move || self.run(channel, commands));
        client
    }
    fn run(self, client: Client, commands: mpsc::Receiver<(u64, Request)>) {
        let mut pipe = None;
        let mut serial = 0;
        let mut last: Option<Arc<Inputs>> = None;
        let mut last_revision = None;
        let mut pending = false;
        let mut last_check = std::time::Instant::now();
        let publish = |rev, event| {
            let _ = self.tx.send((rev, event));
            self.ctx.request_repaint();
        };
        while !self.stop.load(Ordering::Acquire) {
            let rev = self.revision.load(Ordering::Acquire);
            let force = last_revision != Some(rev);
            let Submission {
                draft,
                finish_after,
            } = client.submission.lock().unwrap().clone();
            let finish = pending && draft.is_none() && !force;
            if finish
                && let Some(left) =
                    finish_after.and_then(|t| t.checked_duration_since(Instant::now()))
                && self.rx.recv_timeout(left).is_ok()
            {
                continue;
            }
            let result = (|| -> Result<()> {
                let scan = self.schedule.disk_changed.swap(false, Ordering::AcqRel)
                    || last_check.elapsed() >= Duration::from_millis(450);
                // Continue a burst from the last accepted snapshot. Disk
                // notifications, the periodic scan and saving all re-read it.
                let next =
                    if force && pending && draft.is_some() && !scan && !self.external.pending() {
                        last.as_deref().cloned()
                    } else if force || scan || finish {
                        last_check = std::time::Instant::now();
                        self.external
                            .read(&self.root, &self.main, || self.ctx.request_repaint())
                            .inspect_err(|_| {
                                last = None;
                                last_revision = Some(rev);
                            })?
                    } else {
                        None
                    };
                if let Some(mut inputs) = next {
                    last_revision = Some(rev);
                    let page = draft.and_then(|d| {
                        *inputs.texts.get_mut(&d.file)? = d.text;
                        d.page
                    });
                    if force || last.as_deref() != Some(&inputs) {
                        pending = false;
                        let inputs = Arc::new(inputs);
                        last = Some(inputs.clone());
                        if !self.schedule.allows(rev) {
                            publish(rev, Event::Observed(inputs));
                        } else {
                            publish(rev, Event::Typst(Update::Inputs(inputs.clone())));
                            if pipe.is_none() {
                                pipe = Some(Pipe::start(
                                    &self.root,
                                    &self.main,
                                    client.process.clone(),
                                )?);
                            }
                            if self.stop.load(Ordering::Acquire) {
                                return Ok(());
                            }
                            let update = build(
                                pipe.as_mut().unwrap(),
                                inputs,
                                serial + 1,
                                client.initial_download.swap(false, Ordering::AcqRel)
                                    || client.download.load(Ordering::Acquire),
                                page,
                            )?;
                            pending = matches!(update, Update::Preview { .. });
                            // The child replaces its paged document only on success.
                            if matches!(update, Update::Layout(Some(_), _, _)) {
                                serial += 1;
                            }
                            publish(rev, Event::Typst(update));
                        }
                    } else if finish && let (Some(snapshot), Some(pipe)) = (&last, &mut pipe) {
                        pending = false;
                        let reply = pipe.request(&Request::Finish)?;
                        let update = layout(pipe, snapshot.clone(), serial + 1, reply)?;
                        if matches!(update, Update::Layout(Some(_), _, _)) {
                            serial += 1;
                        }
                        publish(rev, Event::Typst(update));
                    }
                }
                while let Ok((version, mut request)) = commands.try_recv() {
                    // The UI can skip an intermediate successful build. If a
                    // later edit fails, the displayed PDF still owns its pages.
                    if let Request::Page { cached_pdf, .. } = &mut request {
                        if version == serial && version != 0 {
                            *cached_pdf = None;
                        } else if pipe.is_none() {
                            pipe =
                                Some(Pipe::start(&self.root, &self.main, client.process.clone())?);
                        }
                    } else if version != serial {
                        continue;
                    }
                    if let Some(pipe) = &mut pipe {
                        publish(rev, Event::Typst(query(pipe, version, request)?));
                    }
                    if self.revision.load(Ordering::Acquire) != rev {
                        break;
                    }
                }
                Ok(())
            })();
            if let Err(err) = result {
                pending = false;
                if pipe.take().is_some() {
                    // A replacement process has no layout for the previous serial.
                    serial += 1;
                }
                publish(rev, Event::Error(format!("{err:#}"), CompileLog::default()));
            }
            let _ = self.rx.recv_timeout(Duration::from_millis(240));
        }
    }
}

#[test]
#[ignore = "requires the packaged Typst engine"]
fn typst_build_reads_the_accepted_chapters() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = Path::new("main.typ");
    let chapter = Path::new("chapter.typ");
    std::fs::write(root.join(main), r#"#include "chapter.typ""#)?;
    std::fs::write(root.join(chapter), "Accepted")?;
    let mut inputs = Inputs::read(root, main)?;
    // An external save lands between scanning the project and Typst's first read.
    std::fs::write(root.join(chapter), "#unknown()")?;
    let mut pipe = Pipe::start(root, main, Default::default())?;
    let mut saved = Vec::new();
    for (n, pages) in [1, 1, 2, 0, 1].into_iter().enumerate() {
        match n {
            2 => {
                inputs
                    .texts
                    .insert(chapter.into(), "A #pagebreak() B".into());
            }
            3 => {
                inputs.texts.remove(chapter);
            }
            4 => {
                inputs.texts.insert(chapter.into(), "Back".into());
            }
            _ => {}
        }
        let Update::Layout(proof, log, _) = build(
            &mut pipe,
            Arc::new(inputs.clone()),
            n as u64 + 1,
            false,
            None,
        )?
        else {
            unreachable!()
        };
        assert_eq!(
            proof.as_ref().map_or(0, |p| p.sizes.len()),
            pages,
            "{}",
            log.raw
        );
        saved.extend(proof);
    }
    // Restoring two older snapshots must use the PDF owned by each proof.
    for proof in [&saved[0], &saved[2]] {
        let page = Request::Page {
            index: proof.sizes.len() - 1,
            edge: 128,
            active: true,
            cached_pdf: Some(proof.pdf.path().to_owned()),
        };
        assert!(matches!(
            query(&mut pipe, proof.serial, page)?,
            Update::Image(..)
        ));
    }
    Ok(())
}
