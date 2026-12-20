use super::{
    Edition,
    edition::{PassFiles, Snapshot},
    process::check_progress,
};
use crate::{
    platform::command,
    project::{Inputs, tex_environment},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Weak, atomic::AtomicBool},
};
use tempfile::{TempDir, tempdir};

#[derive(Default, PartialEq)]
enum Output {
    #[default]
    Unchecked,
    Complete,
    Restored,
}

pub(crate) type PageRaster = (eframe::egui::ColorImage, [f32; 2]);
// Measure the requested range but only render its last page.
pub(crate) type PageSpan = (eframe::egui::ColorImage, Vec<[f32; 2]>);
pub(crate) type ReadPage = Box<dyn Fn(usize, usize, &AtomicBool) -> Result<PageSpan> + Send>;
type IndexPass = Box<dyn FnOnce() -> Result<Edition> + Send>;
pub(crate) struct Cover {
    pub page: PageRaster,
    pub read: Option<ReadPage>,
    pub proof_key: Option<[u8; 32]>,
    pub index: Option<IndexPass>,
}

pub(super) enum Preview<'a> {
    Cover(&'a dyn Fn(Cover)),
    #[cfg(test)]
    Previous(&'a Edition),
    Page(usize, Option<&'a Edition>, &'a dyn Fn(Cover)),
}

mod eps;
mod evidence;
mod jobs;
#[cfg(windows)]
mod lead;
mod passes;
#[cfg(windows)]
mod xdv;

// This private index is immediately read and rewritten with source aliases.
const TEX_FLAGS: [&str; 5] = [
    "-synctex=-1",
    "-file-line-error",
    "-interaction=nonstopmode",
    "-halt-on-error",
    "-no-shell-escape",
];

fn has_png(inputs: &Inputs) -> bool {
    inputs
        .paths()
        .any(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("png")))
}

pub(super) fn xdv_graphics(inputs: &Inputs) -> bool {
    cfg!(windows)
        && inputs.paths().any(|p| {
            p.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("eps") || ext.eq_ignore_ascii_case("png")
            })
        })
}

// A resumed pass and any later passes must share the same file-search
// trace, page boundaries and verified image ranges.
#[cfg(windows)]
struct PdfTrace {
    search: tempfile::NamedTempFile,
    points: Option<tempfile::NamedTempFile>,
    pieces: Option<TempDir>,
}

#[cfg(windows)]
impl PdfTrace {
    fn new(images: bool) -> Option<Self> {
        Some(Self {
            search: tempfile::NamedTempFile::new().ok()?,
            points: tempfile::NamedTempFile::new().ok(),
            pieces: images.then(tempdir).and_then(Result::ok),
        })
    }

    fn attach(
        &self,
        cmd: &mut std::process::Command,
        writer: &super::texlive::PdfTex,
        groups: &mut Option<Arc<super::texlive::GroupCache>>,
        previous: Option<&Edition>,
    ) {
        writer.configure(cmd);
        if let Some(file) = &self.points {
            cmd.env("LOWERLEAF_POINTS", file.path());
        }
        if groups.is_none() {
            *groups = super::texlive::GroupCache::new().map(Arc::new);
        }
        if let Some(cache) = groups {
            cache.attach(cmd);
        }
        // Only candidate offsets are saved. The encoder verifies the
        // actual samples against this pass's compression dictionary.
        if let Some(dir) = &self.pieces {
            cmd.env("LOWERLEAF_BLOCK_OUTPUT", dir.path().join("blocks"))
                .env_remove("LOWERLEAF_BLOCK_SOURCE")
                .env_remove("LOWERLEAF_BLOCK_PDF");
            if let Some(old) = previous {
                cmd.env("LOWERLEAF_BLOCK_PDF", &old.pdf)
                    .env("LOWERLEAF_BLOCK_SOURCE", old.pdf.with_extension("blocks"));
            }
        }
    }
}

pub struct Compiler {
    generated: Vec<(PathBuf, PathBuf, Arc<TempDir>)>,
    _scratch: Option<TempDir>,
    _lease: Option<fs::File>,
    mirror: PathBuf,
    output: PathBuf,
    previous: Option<Arc<Inputs>>,
    state: Output,
    checkpoint_inputs: Weak<Inputs>,
    pending: Option<Checkpoint>,
    #[cfg(windows)]
    lead: Option<lead::Lead>,
    #[cfg(windows)]
    staged: Option<lead::Staged>,
    #[cfg(windows)]
    native_pdf: bool,
    #[cfg(windows)]
    groups: Option<Arc<super::texlive::GroupCache>>,
    #[cfg(windows)]
    opening: Option<Arc<super::standby::Opening>>,
}

impl Compiler {
    pub fn new() -> Result<Self> {
        let scratch = tempdir()?;
        let mirror = scratch.path().join("source");
        let output = mirror.join(".lowerleaf");
        fs::create_dir(&mirror)?;
        fs::create_dir(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            generated: Vec::new(),
            previous: None,
            state: Output::Unchecked,
            checkpoint_inputs: Weak::new(),
            pending: None,
            #[cfg(windows)]
            lead: None,
            #[cfg(windows)]
            staged: None,
            #[cfg(windows)]
            native_pdf: false,
            #[cfg(windows)]
            groups: None,
            #[cfg(windows)]
            opening: None,
            _scratch: Some(scratch),
            _lease: None,
        })
    }
    fn work_dir() -> Result<PathBuf> {
        let local = crate::platform::cache_dir().context("找不到本地缓存目录")?;
        Ok(local.join("tex-work-v1"))
    }
    fn identity(root: &Path, main: &Path) -> Result<Vec<u8>> {
        Ok(serde_json::to_vec(&(root, main, "native-passes-v2"))?)
    }
    pub(super) fn sample_path(root: &Path, main: &Path) -> Option<PathBuf> {
        let cache = Self::work_dir().ok()?;
        (fs::read(cache.join("project.json")).ok()? == Self::identity(root, main).ok()?)
            .then(|| cache.join("paragraph.bin"))
    }
    // Reuse the last project across launches, including external tool inputs.
    // An overlapping window or temporary manuscript gets its own workspace.
    pub(super) fn last_project(root: &Path, main: &Path) -> Result<Self> {
        ensure!(
            !root.starts_with(std::env::temp_dir().canonicalize()?),
            "临时工程"
        );
        let cache = Self::work_dir()?;
        fs::create_dir_all(&cache)?;
        let cache = cache.canonicalize()?;
        ensure!(
            !cache.starts_with(root) && !root.starts_with(&cache),
            "工程与缓存目录重叠"
        );
        let lease = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(cache.join("lock"))?;
        lease.try_lock()?;
        // Keep a rollback to the system engine independent of the last
        // proof produced by the optional local pdfTeX build.
        let identity = Self::identity(root, main)?;
        let owner = cache.join("project.json");
        let mirror = cache.join("source");
        let output = mirror.join(".lowerleaf");
        let same = fs::read(&owner).ok().as_ref() == Some(&identity);
        #[cfg(windows)]
        lead::recover(&cache, &output)?;
        let mut previous = same.then(|| Inputs::read(&mirror, main).ok()).flatten();
        if previous.is_none() || cache.join("building").exists() {
            previous = None;
            if mirror.exists() {
                ensure!(
                    mirror.canonicalize()?.parent() == Some(cache.as_path()),
                    "缓存目录位置已改变"
                );
                fs::remove_dir_all(&mirror)?;
            }
            let _ = fs::remove_file(cache.join("paragraph.bin"));
            let _ = fs::remove_file(cache.join("words-v1"));
            fs::write(owner, identity)?;
        }
        fs::create_dir_all(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: previous.map(Arc::new),
            generated: Vec::new(),
            state: Output::Unchecked,
            checkpoint_inputs: Weak::new(),
            pending: None,
            #[cfg(windows)]
            lead: None,
            #[cfg(windows)]
            staged: None,
            #[cfg(windows)]
            native_pdf: false,
            #[cfg(windows)]
            groups: None,
            #[cfg(windows)]
            opening: None,
            _scratch: None,
            _lease: Some(lease),
        })
    }
    fn tex_command(&self, engine: &str, images: bool) -> std::process::Command {
        let program = match engine {
            "-lualatex" => "lualatex",
            "-xelatex" => "xelatex",
            _ => "pdflatex",
        };
        #[cfg(windows)]
        let mut cmd = if engine == "-pdf" && self.native_pdf {
            command("pdflatex")
        } else {
            super::preview_command(program)
        };
        #[cfg(not(windows))]
        let mut cmd = command(program);
        cmd.current_dir(&self.mirror);
        cmd.env("LOWERLEAF_BOXES", "1");
        if engine == "-lualatex" {
            cmd.env("LOWERLEAF_CONTEXT", "1");
        }
        if images {
            // Ask pdfTeX why it re-encoded each PNG, including gamma correction.
            cmd.env("TEXMF_DEBUG_PNG_COPY", "1");
        }
        cmd
    }

    pub(super) fn picture(
        &mut self,
        root: &Path,
        main: &Path,
        next: &Inputs,
    ) -> Option<super::picture::Replacement> {
        let old = self.previous.clone()?;
        let file = next.replaced_picture(&old)?;
        // The parked reader can already own the log and recorder. A
        // changed graphic needs the last complete placement information.
        #[cfg(windows)]
        self.cancel_prefix().ok()?;
        let recorder = fs::read_to_string(self.artifact(main, "fls")).ok()?;
        if !recorder
            .lines()
            .filter_map(|l| l.strip_prefix("INPUT "))
            .any(|name| Path::new(name.strip_prefix("./").unwrap_or(name)) == file)
        {
            return None;
        }
        if self.state != Output::Complete {
            return None;
        }
        let record = if old.driver(main) == "-xelatex" {
            "xdv"
        } else {
            "log"
        };
        super::picture::Replacement::read(
            old,
            &self.mirror.join(file),
            &root.join(file),
            file,
            &self.artifact(main, record),
        )
    }
    pub(super) fn artifact(&self, main: &Path, ext: &str) -> PathBuf {
        self.output
            .join(main.file_name().unwrap_or_default())
            .with_extension(ext)
    }
    pub fn compile(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
    ) -> Result<Edition> {
        let result = self.compile_with_preview(root, main, inputs, stop, None, || true);
        self.pending = None;
        result
    }

    // The engine can exit successfully just as the next save arrives.
    // Keep its rollback point through indexing and review, until the worker
    // has compared the finished edition with the actual project again.
    pub(super) fn finish(&mut self, current: bool) -> Result<()> {
        #[cfg(windows)]
        if current {
            self.opening = None;
        }
        if let Some(backup) = self.pending.take()
            && !current
        {
            // Directory renames require all shared handles to be closed.
            drop(backup.pdf);
            // On disk the source mirror still contains the superseded text.
            // A new session must not reopen it with the restored output.
            if (self._lease.is_none()
                || fs::write(self.mirror.with_file_name("building"), []).is_ok())
                && restore(&self.output, backup.dir).is_ok()
            {
                self.state = Output::Restored;
                #[cfg(test)]
                eprintln!("Lowerleaf superseded pass restored");
            } else {
                *self = Self::new()?;
            }
        }
        Ok(())
    }
    pub(super) fn compile_with_preview(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
        preview: Option<Preview<'_>>,
        current: impl Fn() -> bool,
    ) -> Result<Edition> {
        let (mut preview, previous, page) = match preview {
            Some(Preview::Cover(send)) => (Some(send), None, None),
            #[cfg(test)]
            Some(Preview::Previous(doc)) => (None, Some(doc), None),
            Some(Preview::Page(n, doc, send)) => (Some(send), doc, Some(n)),
            None => (None, None, None),
        };
        #[cfg(windows)]
        let mut head = self.claim(main, &inputs, previous, stop, &current)?;
        #[cfg(not(windows))]
        let head = None;
        let building = self
            ._lease
            .as_ref()
            .map(|_| self.mirror.with_file_name("building"));
        let proof_key = self.mirror.with_file_name("proof-v1");
        // Only the first build in a leased workspace can reopen an old proof.
        // Check the complete proof and its auxiliary state before reuse.
        let reopening = preview.is_some()
            && page.is_none()
            && self.previous.is_some()
            && building.as_ref().is_some_and(|p| !p.exists());
        if let Some(path) = &building {
            fs::write(path, [])?;
        }
        let replaced = inputs
            .mirror(root, &self.mirror, self.previous.as_deref())
            .context("无法准备排版工作目录")?;
        // Added files can shadow system packages or change \IfFileExists branches
        // that were absent from the previous recorder file.
        let engine = inputs.driver(main);
        let changed_paths = self.previous.as_ref().is_some_and(|old| {
            !old.paths().eq(inputs.paths())
                || old.manifest() != inputs.manifest()
                || old.driver(main) != engine
        });
        // \include opens the chapter's .aux under -outdir before reading
        // the source. TeX doesn't create the intermediate directories.
        if self.state == Output::Unchecked || changed_paths || reopening {
            for path in inputs.texts.keys() {
                if path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("tex"))
                    && let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty())
                {
                    fs::create_dir_all(self.output.join(dir))?;
                }
            }
        }
        let same_text = self
            .previous
            .as_ref()
            .is_some_and(|old| old.texts == inputs.texts);
        // A discarded build can leave a newer source in the mirror.
        // Remember which saved inputs the checkpoint actually belongs to.
        let mut prior_state = std::mem::take(&mut self.state);
        if prior_state == Output::Complete
            && let Some(old) = &self.previous
        {
            self.checkpoint_inputs = Arc::downgrade(old);
        }
        // A retry can already have the new text in the mirror even though
        // the restored output belongs to the preceding save.
        let text_edit = prior_state != Output::Unchecked
            && (!same_text || prior_state == Output::Restored)
            && self
                .previous
                .as_ref()
                .is_some_and(|old| inputs.same_dependencies(old));
        // Even two equal-length edits in one second can undo exactly.
        // Recheck external inputs against the restored recorder.
        let undo = previous.filter(|doc| {
            prior_state == Output::Restored
                && !changed_paths
                && !doc.reads_file_details
                && self.checkpoint_inputs.ptr_eq(&Arc::downgrade(&doc.inputs))
                && text_edit
                && doc.inputs == inputs
        });
        let replaced = replaced && undo.is_none();
        if undo.is_some() {
            prior_state = Output::Complete;
        }
        let interruptible = cfg!(any(windows, target_os = "linux"))
            && prior_state != Output::Unchecked
            && if text_edit {
                !same_text || prior_state == Output::Restored
            } else {
                same_text
                    && self
                        .previous
                        .as_ref()
                        .is_some_and(|old| inputs.replaced_picture(old).is_some())
            };
        #[cfg(windows)]
        let fresh = self.previous.is_none();
        #[cfg(windows)]
        // A cancelled pass leaves the newer source in the mirror but
        // restores the last complete output. Estimate cumulative reflow
        // against the displayed edition.
        let draft_edit = prior_state != Output::Unchecked
            && !replaced
            && !changed_paths
            && engine == "-pdf"
            && interruptible
            && previous.is_some_and(|doc| {
                doc.inputs.same_dependencies(&inputs)
                    && super::standby::draft_edit(doc, &inputs, main)
            });
        self.previous = Some(inputs.clone());
        let pdf = self.artifact(main, "pdf");
        let artifact = |ext: &str| pdf.with_extension(ext);
        #[cfg(windows)]
        let log_time = || artifact("log").metadata().and_then(|m| m.modified()).ok();
        #[cfg(windows)]
        let unchanged = undo.and_then(|doc| Some((doc, log_time()?)));
        let revisit = reopening && same_text && !replaced && !changed_paths;
        #[cfg(windows)]
        if previous.is_none() && preview.is_some() {
            // A restored word map skips extraction on open. Resolve both
            // commands now so the first edit doesn't wait for Poppler.
            std::thread::spawn(|| {
                let _ = super::texlive::rasterizer();
                let _ = super::texlive::text_extractor();
            });
        }
        #[cfg(any(windows, target_os = "linux"))]
        if revisit
            && !inputs.reads_file_details()
            && proof_key.is_file()
            && let Some((snapshot, pass)) = std::thread::scope(|scope| {
                let check = scope.spawn(|| cached_pass(&pdf, &inputs, engine, &proof_key));
                let snapshot = Snapshot::read(&pdf, &self.mirror, &inputs, Some(0));
                Some((snapshot.ok()?, check.join().ok()??))
            })
        {
            let edition = Edition::read(snapshot, pass, engine, inputs, stop, None)?;
            fs::remove_file(building.unwrap())?;
            self.state = Output::Complete;
            return Ok(edition);
        }
        let mut prior = if revisit && inputs.reads_file_details() {
            cached_cover(&pdf, &inputs, engine, &proof_key)
        } else {
            None
        };
        let verified = prior.is_some();
        let images = engine == "-pdf" && has_png(&inputs);
        let mut cmd = self.tex_command(engine, images);
        let graphics = engine == "-xelatex" && preview.is_some() && xdv_graphics(&inputs);
        // A native second pass can observe its own first PDF. A draft
        // pass on an empty output directory cannot provide that file.
        let observes_pdf = fresh_output_reference(&inputs, main);
        #[cfg(windows)]
        let opening = (fresh && !artifact("aux").exists())
            || (prior_state == Output::Restored && preview.is_some() && page.is_none());
        #[cfg(windows)]
        let fast = (engine == "-pdf" && !self.native_pdf)
            .then(super::texlive::pdftex)
            .flatten();
        #[cfg(windows)]
        let eligible = fast.is_some()
            && head.is_none()
            && !observes_pdf
            && ((opening && !artifact("pdf").exists()) || draft_edit)
            && super::standby::heavy_figures(&inputs, &self.mirror);
        #[cfg(windows)]
        let trace = head
            .as_mut()
            .and_then(|h| h.pdf.take())
            .or_else(|| fast.and_then(|_| PdfTrace::new(images)));
        #[cfg(windows)]
        let search = trace.as_ref().map(|t| &t.search);
        // The private writer detaches the shared PDF on its first write.
        // Keep the existing PDF readable and deny writes to the rollback copy.
        #[cfg(windows)]
        let share_pdf = search.map(|_| pdf.as_path());
        #[cfg(not(windows))]
        let share_pdf = None;
        if head.is_none() {
            self.pending = interruptible
                .then(|| checkpoint(&self.output, share_pdf).ok())
                .flatten();
        }
        #[cfg(windows)]
        if let Some(backup) = &self.pending {
            backup.attach(&mut cmd, &pdf, &self.output)?;
        }
        #[cfg(windows)]
        let defer_pdf = eligible
            && if draft_edit {
                self.pending.is_some()
            } else {
                search.is_some()
            };
        #[cfg(not(windows))]
        let search: Option<tempfile::NamedTempFile> = None;
        #[cfg(not(windows))]
        let defer_pdf = false;
        let first_pass = preview.filter(|_| {
            !defer_pdf
                && !observes_pdf
                && page.is_none()
                && (!graphics || inputs.graphic_names().next().is_none())
                && !artifact("pdf").exists()
                && (engine != "-pdf" || can_preview_first_pass(&inputs, false))
        });
        #[cfg(windows)]
        let converter_dir = (engine == "-xelatex" && has_png(&inputs))
            .then(tempdir)
            .and_then(Result::ok);
        let converter = (engine == "-xelatex").then(|| {
            #[cfg(windows)]
            let mut driver = super::texlive::xdv_preview();
            #[cfg(not(windows))]
            let mut driver = command("xdvipdfmx");
            driver.current_dir(&self.mirror);
            #[cfg(windows)]
            {
                super::texlive::rungs(&mut driver, &inputs);
                if let Some(dir) = &converter_dir
                    && let Some(search) = super::texlive::image_defaults(dir.path(), &self.mirror)
                {
                    driver.env("DVIPDFMXINPUTS", search);
                }
            }
            driver
        });
        #[cfg(windows)]
        let mut converting_page = false;
        #[cfg(windows)]
        if let (Some(trace), Some(writer)) = (&trace, fast) {
            trace.attach(&mut cmd, writer, &mut self.groups, previous);
        }
        let mut prefix_bytes = 0;
        let mut prefix = (engine == "-xelatex"
            && first_pass.is_some()
            && !artifact("xdv").exists()
            && can_preview_first_pass(&inputs, true))
        .then(|| artifact("xdv"));
        let end = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        let draw = |draft: Arc<super::standby::Opening>| {
            let source = self.mirror.clone();
            let main = main.to_owned();
            let inputs = inputs.clone();
            let stop = end.clone();
            render_async(move || draft.cover(&inputs, &source, &main, &stop))
        };
        #[cfg(windows)]
        let mut predicted =
            if opening && defer_pdf && self.pending.is_some() && !replaced && !changed_paths {
                self.opening.clone().map(draw)
            } else {
                None
            };
        #[cfg(windows)]
        let mut waiting = if graphics && previous.is_some_and(|doc| doc.xdv_preview) {
            xdv::Waiting::start(self.mirror.clone(), page.unwrap_or(0), end.clone())
        } else {
            None
        };
        let log = search.as_ref().map(|f| f.as_file());
        let mut progress = |event: passes::Event<'_>| {
            #[cfg(windows)]
            if let passes::Event::Draft(pass) = event {
                if search.as_ref().is_some_and(|f| !unobserved(f, main)) {
                    return false;
                }
                if let Some(doc) = previous {
                    doc.remember_draft(&inputs, pass);
                } else {
                    // A later edit can skip the obsolete PDF by resuming
                    // at this boundary between completed TeX passes.
                    if fresh {
                        self.pending = checkpoint(&self.output, None).ok();
                    }
                    if let Some(actual) = super::standby::Opening::read(&inputs, pass) {
                        // The old result stays private until we have the
                        // exact same references and image selection.
                        let matching = predicted
                            .take()
                            .filter(|_| self.opening.as_deref() == Some(&actual));
                        #[cfg(test)]
                        if matching.is_some() {
                            eprintln!("Lowerleaf opening draft confirmed");
                        }
                        let draft = Arc::new(actual);
                        prior = Some(matching.unwrap_or_else(|| draw(draft.clone())));
                        self.opening = Some(draft);
                    }
                }
            }
            let format = if engine == "-xelatex" { "xdv" } else { "pdf" };
            if let passes::Event::Cover(limit) = event
                && preview.is_some()
                && prior.is_none()
                && let Ok(dir) = tempdir()
                && fs::copy(
                    artifact(format),
                    dir.path().join("cover").with_extension(format),
                )
                .is_ok()
            {
                let xdv = (engine == "-xelatex").then(|| self.mirror.clone());
                let dir = Arc::new(dir);
                let index = if limit == usize::MAX && !inputs.reads_file_details() {
                    index_pass(
                        &pdf,
                        dir.clone(),
                        self.mirror.clone(),
                        inputs.clone(),
                        engine,
                        end.clone(),
                    )
                } else {
                    None
                };
                prior = Some(render_cover(dir, limit, xdv, end.clone(), index));
            }
            #[cfg(windows)]
            if matches!(event, passes::Event::Convert) && preview.is_some() && graphics && !verified
            {
                prefix = None;
                converting_page = true;
                let (path, root, stop) = (artifact("xdv"), self.mirror.clone(), end.clone());
                let converter = waiting.take();
                prior = Some(render_async(move || {
                    xdv::preview(&path, &root, page.unwrap_or(0), &stop, converter)
                }));
            }
            if let Some(send) = preview {
                if let Some(rx) = &prior {
                    match rx.try_recv() {
                        Ok(image) => {
                            preview = None;
                            send(image);
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) if prefix.is_some() => {
                            prior = None
                        }
                        _ => {}
                    }
                }
                if prior.is_none() {
                    if let Some(path) = &prefix
                        && let Ok(meta) = path.metadata()
                        && meta.len() > prefix_bytes
                    {
                        prefix_bytes = meta.len();
                        let path = path.clone();
                        let root = self.mirror.clone();
                        let stop = end.clone();
                        prior = Some(render_async(move || first_xdv(&path, &root, &stop)));
                    }
                }
            }
            (self.pending.is_none() && !matches!(event, passes::Event::Pass)) || current()
        };
        let restored = undo
            .or_else(|| {
                previous.filter(|doc| {
                    prior_state == Output::Complete
                        && same_text
                        && !replaced
                        && !changed_paths
                        && !doc.reads_file_details
                        && doc.inputs == inputs
                })
            })
            .filter(|doc| doc.auxiliary.is_some() && doc.shared.is_some())
            .and_then(|doc| {
                let mut pass = PassFiles::read(&pdf);
                if pass.auxiliary != doc.auxiliary {
                    return None;
                }
                pass.environment = tex_environment(&inputs, &pdf, &pass.recorder).ok();
                (pass.environment == doc.shared).then_some((doc.tex_peak, pass))
            });
        #[cfg(windows)]
        let ran = restored.is_none();
        let result = if let Some(saved) = restored {
            Ok(saved)
        } else {
            passes::Job {
                inputs: &inputs,
                main,
                pdf: &pdf,
                tex: cmd,
                converter,
                draft: defer_pdf,
                cover: first_pass.is_some(),
                trace: log,
                stop,
            }
            .run(
                head,
                #[cfg(windows)]
                &mut self.staged,
                &mut progress,
            )
        };
        end.store(true, std::sync::atomic::Ordering::Relaxed);
        #[cfg(windows)]
        if let Some(stage) = &mut self.staged {
            // The child still owns the search log. Check it after its
            // resumed pass has actually finished writing.
            stage.start.pdf = trace;
            anyhow::bail!("本次排版已被更新的稿件取代");
        }
        // A query may first occur after labels resolve. Discard the draft
        // before retrying, except when a new edit has already interrupted
        // this pass and we have a verified checkpoint to restore below.
        #[cfg(windows)]
        if ran
            && search.as_ref().is_some_and(|f| !unobserved(f, main))
            && !stop.load(std::sync::atomic::Ordering::Relaxed)
            && (self.pending.is_none() || current())
        {
            #[cfg(test)]
            eprintln!("Lowerleaf retrying with full PDF passes");
            // A manuscript that reads its last output needs native passes
            // for the rest of the session, including subsequent edits.
            self.native_pdf = true;
            self.opening = None;
            self.pending = None;
            let empty = tempfile::tempdir_in(self.mirror.parent().context("workspace")?)?;
            fs::create_dir(empty.path().join("saved"))?;
            restore(&self.output, empty)?;
            // The mirror is populated and the output is Unchecked, so this
            // retry cannot be mistaken for a fresh or a resumed opening.
            ensure!(
                !stop.load(std::sync::atomic::Ordering::Relaxed) && current(),
                "排版已取消"
            );
            return self.compile_with_preview(root, main, inputs, stop, None, current);
        }
        if !current() {
            self.finish(false)?;
            anyhow::bail!("本次排版已被更新的稿件取代");
        }
        let (peak, pass) = result.context("TeX 排版未完成")?;
        let draw = page.or_else(|| (!verified && preview.is_some()).then_some(0));
        let mut edition = Edition::read(
            Snapshot::read(&pdf, &self.mirror, &inputs, draw)?,
            pass,
            engine,
            inputs,
            stop,
            previous,
        )?;
        edition.tex_peak = peak;
        #[cfg(windows)]
        {
            edition.xdv_preview = converting_page && preview.is_none();
            edition.groups = self.groups.clone();
            if let Some((doc, time)) = unchanged
                && log_time() == Some(time)
            {
                edition.flow = doc.flow.clone();
                edition.tex_peak = doc.tex_peak;
                edition.xdv_preview = doc.xdv_preview;
            } else if let Some(file) = trace.as_ref().and_then(|t| t.points.as_ref()) {
                edition.flow = super::standby::Flow::read(file.path()).into();
            }
            edition.reads_file_details |= self.native_pdf;
            if let Some(dir) = trace.and_then(|t| t.pieces) {
                let path = dir.path().join("blocks");
                #[cfg(test)]
                if let Ok(raw) = fs::read(&path) {
                    eprintln!(
                        "image blocks: {}/{}",
                        raw.chunks_exact(16).filter(|row| row[14] == 1).count(),
                        raw.len() / 16
                    );
                }
                let _ = fs::rename(path, edition.pdf.with_extension("blocks"));
            }
        }
        // Reuse only the converted PDFs already approved for this revision.
        for (_, name, cache) in &self.generated {
            edition
                .converted
                .push((name.strip_prefix(&self.mirror)?.to_owned(), cache.clone()));
        }
        if let Some(path) = building {
            let snapshot = edition.auxiliary.as_ref();
            if let Ok(key) = edition.inputs.proof_key(
                engine,
                &edition.pdf,
                &artifact("synctex"),
                edition.shared,
                snapshot,
            ) {
                edition.proof_key = Some(key);
                let _ = fs::write(proof_key, key);
                #[cfg(any(windows, target_os = "linux"))]
                if !edition.reads_file_details {
                    edition.remember_words(&self.mirror, key);
                }
            }
            fs::remove_file(path)?;
        }
        self.state = Output::Complete;
        Ok(edition)
    }
}

// \include writes auxiliary files under the chapter's relative path.
// Neither a checkpoint nor a disposable pass should follow links out of
// the private output tree.
pub(super) fn output_entries(root: &Path) -> impl Iterator<Item = Result<walkdir::DirEntry>> {
    walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .into_iter()
        .map(|entry| {
            let entry = entry?;
            let ty = entry.file_type();
            ensure!(ty.is_dir() || (entry.depth() > 0 && ty.is_file()));
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                ensure!(entry.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0);
            }
            Ok(entry)
        })
}

struct Checkpoint {
    pdf: Option<fs::File>,
    dir: TempDir,
}

#[cfg(windows)]
impl Checkpoint {
    fn attach(&self, cmd: &mut std::process::Command, pdf: &Path, output: &Path) -> Result<()> {
        if self.pdf.is_some() {
            let old = self
                .dir
                .path()
                .join("saved")
                .join(pdf.strip_prefix(output)?);
            cmd.env("LOWERLEAF_PREVIOUS_PDF", old)
                .env("LOWERLEAF_PREVIEW_PDF", pdf);
        }
        Ok(())
    }
}

// Leave space for the new output while the backup still exists.
fn checkpoint(output: &Path, share_pdf: Option<&Path>) -> Result<Checkpoint> {
    let parent = output
        .parent()
        .and_then(Path::parent)
        .context("workspace")?;
    checkpoint_in(output, tempfile::tempdir_in(parent)?, share_pdf)
}

fn checkpoint_in(output: &Path, dir: TempDir, share_pdf: Option<&Path>) -> Result<Checkpoint> {
    #[cfg(windows)]
    let mut left =
        crate::platform::windows::free_space(dir.path()).map_or(u64::MAX, |free| free / 2);
    #[cfg(target_os = "linux")]
    let mut left = crate::platform::linux::free_space(dir.path()).map_or(u64::MAX, |free| free / 2);
    #[cfg(not(any(windows, target_os = "linux")))]
    let mut left = u64::MAX;
    let mut files = Vec::new();
    for entry in output_entries(output) {
        let file = entry?;
        if file.file_type().is_file() {
            left = left
                .checked_sub(file.metadata()?.len())
                .context("output size")?;
        }
        files.push(file);
    }
    let saved = dir.path().join("saved");
    let mut pdf = None;
    for file in files {
        let target = saved.join(file.path().strip_prefix(output)?);
        if file.file_type().is_dir() {
            fs::create_dir(target)?;
        } else if Some(file.path()) == share_pdf {
            pdf = super::standby::previous_pdf(file.path(), &target)?;
        } else {
            fs::copy(file.path(), target)?;
        }
    }
    Ok(Checkpoint { pdf, dir })
}

fn restore(output: &Path, backup: impl AsRef<Path>) -> Result<()> {
    fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
        // Windows denies a directory move while even a shared reader
        // still has a child open. Give closing handles time to drain.
        #[cfg(windows)]
        for ms in [4, 8, 16, 32, 64] {
            match fs::rename(from, to) {
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) => {
                    #[cfg(test)]
                    eprintln!("Lowerleaf retrying output move: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
                result => return result,
            }
        }
        fs::rename(from, to)
    }
    rename(output, &backup.as_ref().join("partial"))?;
    rename(&backup.as_ref().join("saved"), output)?;
    Ok(())
}

pub(super) const SEARCH_FILES: &str = "-kpathsea-debug=32";

// The recorder only lists successful opens. Kpathsea also logs searches
// that failed because a draft pass did not leave a PDF.
pub(super) fn unobserved(log: &tempfile::NamedTempFile, main: &Path) -> bool {
    use std::io::{BufRead, BufReader};
    let Ok(file) = log.reopen() else { return false };
    let pdf = main.with_extension("pdf");
    let mut saw_main = false;
    for line in BufReader::new(file).split(b'\n') {
        let Ok(bytes) = line else { return false };
        if bytes.starts_with(b"Lowerleaf: native pdfTeX required") {
            return false;
        }
        let text = String::from_utf8_lossy(&bytes);
        let name = if let Some(file) = text.strip_prefix("Lowerleaf: input ") {
            file.trim_end_matches('\r')
        } else if let Some((_, query)) = text.split_once("kdebug:kpse_find_file: searching for ") {
            let Some((name, _)) = query.rsplit_once(" of type ") else {
                return false;
            };
            name
        } else {
            continue;
        };
        if let Some(name) = Path::new(name.trim_end_matches([' ', '.'])).file_name() {
            if name.eq_ignore_ascii_case(pdf.file_name().unwrap_or_default()) {
                return false;
            }
            saw_main |= name.eq_ignore_ascii_case(main.file_name().unwrap_or_default());
        }
    }
    saw_main
}

fn fresh_output_reference(inputs: &Inputs, main: &Path) -> bool {
    let pdf = main.with_extension("pdf");
    let name = pdf.file_name().unwrap_or_default().to_string_lossy();
    inputs
        .texts
        .values()
        .any(|text| text.contains(r"\jobname") || text.contains(name.as_ref()))
}

// Keep the previous proof accessible to TeX. An input record or an
// existing file alone does not prove that a full pass followed draftmode.
pub(super) fn require_pdf_output(pdf: &Path) -> Result<()> {
    let bytes = fs::read(pdf.with_extension("fls"))?;
    require_recorded_output(pdf, &String::from_utf8_lossy(&bytes))
}

fn require_recorded_output(pdf: &Path, files: &str) -> Result<()> {
    let target = Path::new(".lowerleaf").join(pdf.file_name().context("PDF")?);
    ensure!(
        files
            .lines()
            .filter_map(|s| s.strip_prefix("OUTPUT "))
            .any(|s| Path::new(s).ends_with(&target)),
        "引擎未记录本轮 PDF 输出"
    );
    Ok(())
}

fn can_preview_first_pass(inputs: &Inputs, xdv: bool) -> bool {
    // An open XDV may precede the log. For a completed PDF the callback
    // can also observe actual shipouts and unresolved label lookups.
    !inputs.texts.values().any(|s| {
        s.split('\\').skip(1).any(|token| {
            let name = token
                .split(|c: char| !c.is_ascii_alphabetic() && c != '@')
                .next()
                .unwrap_or_default();
            // These queries can display old state without a reference warning.
            if matches!(
                name,
                "ifcsname"
                    | "csname"
                    | "@ifundefined"
                    | "PreviousTotalPages"
                    | "@abspage@last"
                    | "total"
                    | "totvalue"
                    | "@starttoc"
            ) {
                return true;
            }
            // A later special can affect every page (e.g. pdf:bop).
            // The prefix also precedes author and affiliation records.
            if xdv
                && (matches!(
                    name,
                    "special" | "ead" | "affiliation" | "address" | "elsRef"
                ) || name.starts_with("IfLabelExists")
                    || name.starts_with("IfPropertyRecorded")
                    || name == "author" && token[name.len()..].trim_start().starts_with('['))
            {
                return true;
            }
            if !xdv {
                return false;
            }
            let lower = name.to_ascii_lowercase();
            [
                "ref",
                "cite",
                "tableofcontents",
                "listof",
                "bibliography",
                "print",
                "iffileexists",
                "read",
                "total",
                "insert",
                "nofiles",
            ]
            .iter()
            .any(|key| lower.contains(key))
        })
    })
}

// Select just the complete pages on stdin. If XeTeX is still writing the
// first page, retry only after the input has grown.
fn first_xdv(src: &Path, root: &Path, stop: &AtomicBool) -> Result<Cover> {
    #[cfg(windows)]
    let mut cmd = super::texlive::xdv_preview();
    #[cfg(not(windows))]
    let mut cmd = command("xdvipdfmx");
    let dir = tempdir()?;
    let pdf = dir.path().join("cover.pdf");
    use std::io::{Seek, Write};
    // Freeze one prefix before the next pass can truncate the XDV.
    let mut bytes = fs::read(src)?;
    #[cfg(windows)]
    let (pages, end) = xdv::prefix(&mut bytes).context("incomplete XDV page")?;
    #[cfg(not(windows))]
    let (pages, end) = (1, bytes.len());
    let mut input = tempfile::tempfile()?;
    input.write_all(&bytes[..end])?;
    input.rewind()?;
    drop(bytes);
    cmd.current_dir(root)
        .env("TMPDIR", dir.path())
        .args(["-s", &format!("1-{pages}"), "-o"])
        .arg(&pdf);
    super::process::drain(cmd, input.into(), stop, 15)?;
    let mut cover = Edition::cover(&pdf, stop)?;
    cover.read = prefix_reader(dir.into(), pages);
    Ok(cover)
}

#[cfg(windows)]
#[test]
fn first_xdv_uses_the_page_boundary() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let stop = AtomicBool::new(false);
    // The first page alone exceeds the old fixed-size prefix.
    fs::write(
        root.join("paper.tex"),
        r"\documentclass{article}
\pagestyle{empty}
\begin{document}
Dense page.\par
\noindent\hbox{\count255=0\loop\vrule width .045pt height 7pt\advance\count255 by 1\ifnum\count255<5068\repeat}
\newpage Next page.
\newpage Still being written.
\end{document}",
    )?;
    let mut cmd = command("xelatex");
    cmd.current_dir(root)
        .args(["-no-shell-escape", "-halt-on-error", "-no-pdf", "paper.tex"]);
    super::process::drain(cmd, std::process::Stdio::null(), &stop, 40)?;
    let mut native = command("xdvipdfmx");
    native
        .current_dir(root)
        .args(["-o", "full.pdf", "paper.xdv"]);
    super::process::drain(native, std::process::Stdio::null(), &stop, 40)?;
    let pdf = root.join("full.pdf");
    let path = root.join("paper.xdv");
    let result = first_xdv(&path, root, &stop)?;
    ensure!(result.page == Edition::preview_page(&pdf, 0, &stop)?);
    let read = result.read.context("missing second page")?;
    ensure!(read(1, 1, &stop)?.0 == Edition::preview_page(&pdf, 1, &stop)?.0);
    ensure!(read(2, 2, &stop).is_err());
    Ok(())
}

impl Inputs {
    fn proof_key(
        &self,
        driver: &str,
        pdf: &Path,
        index: &Path,
        shared: Option<[u8; 32]>,
        snapshot: Option<&super::edition::Auxiliary>,
    ) -> Result<[u8; 32]> {
        use sha2::Digest;
        let mut key = self.proof_state(driver, pdf, index, shared)?;
        // On Linux a different system installation or user tree can shadow
        // recorded files even while every old input is still on disk.
        #[cfg(target_os = "linux")]
        for name in [
            "HOME",
            "PATH",
            "TEXMF",
            "TEXMFCNF",
            "TEXMFHOME",
            "TEXMFLOCAL",
            "TEXMFVAR",
            "TEXMFCONFIG",
            "TEXMFCACHE",
            "TEXMFDIST",
            "TEXMFSYSVAR",
            "TEXMFSYSCONFIG",
            "TEXFORMATS",
            "LUAINPUTS",
            "OSFONTDIR",
            "FONTCONFIG_FILE",
            "FONTCONFIG_PATH",
            "SOURCE_DATE_EPOCH",
            "FORCE_SOURCE_DATE",
        ] {
            let value = std::env::var_os(name);
            serde_json::to_writer(
                &mut key,
                &value.as_deref().map(std::ffi::OsStr::as_encoded_bytes),
            )?;
        }
        if let Some(outputs) = snapshot {
            key.update(b"native-pass-v1");
            for (path, contents) in outputs {
                serde_json::to_writer(&mut key, &(path, contents.len()))?;
                key.update(contents);
            }
        }
        // An earlier search directory may acquire a file that was missing
        // last time. Let Kpathsea resolve recursive paths and expansions.
        let root = index
            .parent()
            .and_then(Path::parent)
            .context("TeX 工作目录")?;
        for name in ["TEXINPUTS", "BIBINPUTS", "BSTINPUTS"] {
            let search = std::env::var_os(name);
            serde_json::to_writer(
                &mut key,
                &search.as_deref().map(std::ffi::OsStr::as_encoded_bytes),
            )?;
            let Some(value) = search else { continue };
            let path = value.to_str().context("TeX 搜索路径")?;
            let expanded;
            let dirs = if path.contains("//") || path.contains(['{', '$', '~', '!']) {
                #[cfg(windows)]
                let mut cmd = super::texlive::lookup();
                #[cfg(not(windows))]
                let mut cmd = command("kpsewhich");
                cmd.current_dir(root).arg(format!("--expand-path={path}"));
                expanded = super::process::capture(
                    cmd,
                    std::process::Stdio::null(),
                    &AtomicBool::new(false),
                    10,
                )?;
                std::str::from_utf8(&expanded)?.trim_end_matches(['\r', '\n'])
            } else {
                path
            };
            for dir in std::env::split_paths(dirs).filter(|p| !p.as_os_str().is_empty()) {
                let stamp = fs::metadata(root.join(&dir))
                    .and_then(|m| m.modified())
                    .ok();
                serde_json::to_writer(&mut key, &(dir, stamp))?;
            }
        }
        Ok(key.finalize().into())
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn cached_pass(pdf: &Path, inputs: &Inputs, engine: &str, stamp: &Path) -> Option<PassFiles> {
    let saved = fs::read(stamp).ok()?;
    let mut pass = PassFiles::read(pdf);
    pass.environment = tex_environment(inputs, pdf, &pass.recorder).ok();
    let key = inputs
        .proof_key(
            engine,
            pdf,
            &pdf.with_extension("synctex"),
            pass.environment,
            Some(pass.auxiliary.as_ref()?),
        )
        .ok()?;
    if saved != key {
        return None;
    }
    pass.verified = Some(key);
    Some(pass)
}

// The verified cache contains a complete PDF. Keep one private copy
// for read-only scrolling while TeX refreshes file-dependent output.
fn cached_cover(
    pdf: &Path,
    inputs: &Inputs,
    engine: &str,
    proof_key: &Path,
) -> Option<std::sync::mpsc::Receiver<Cover>> {
    let saved = fs::read(proof_key).ok()?;
    let dir = tempdir().ok()?;
    let copy = dir.path().join("cover.pdf");
    fs::copy(pdf, &copy).ok()?;
    let key = inputs
        .proof_key(
            engine,
            &copy,
            &pdf.with_extension("synctex"),
            tex_environment(
                inputs,
                pdf,
                &fs::read_to_string(pdf.with_extension("fls")).ok()?,
            )
            .ok(),
            super::edition::auxiliary_state(pdf).as_ref(),
        )
        .ok()?;
    if saved != key {
        return None;
    }
    Some(render_async(move || {
        let mut cover = Edition::cover(&copy, &AtomicBool::new(false))?;
        cover.proof_key = Some(key);
        cover.read = Some(Box::new(move |first, page, stop| {
            Edition::preview_span(&dir.path().join("cover.pdf"), first, page, stop)
        }));
        Ok(cover)
    }))
}

// The frozen PDF can contain pages beyond the last verified shipout.
fn prefix_reader(dir: Arc<TempDir>, limit: usize) -> Option<ReadPage> {
    if limit <= 1 {
        return None;
    }
    Some(Box::new(move |first, page, stop| {
        ensure!(page < limit, "unresolved page");
        Edition::preview_span(&dir.path().join("cover.pdf"), first, page, stop)
    }))
}

// Freeze the matching index before the next pass opens its outputs. This
// edition has no cache key or reusable auxiliary state. The complete PDF
// (or converted XDV) belongs to the same pass as its source coordinates.
fn index_pass(
    pdf: &Path,
    dir: Arc<TempDir>,
    mirror: PathBuf,
    inputs: Arc<Inputs>,
    engine: &'static str,
    stop: Arc<AtomicBool>,
) -> Option<IndexPass> {
    fs::copy(
        pdf.with_extension("synctex"),
        dir.path().join("cover.synctex"),
    )
    .ok()?;
    let recorder = fs::read_to_string(pdf.with_extension("fls")).ok()?;
    for name in [".ll-context", ".ll-vertical"] {
        let _ = fs::copy(pdf.with_file_name(name), dir.path().join(name));
    }
    Some(Box::new(move || {
        let path = dir.path().join("cover.pdf");
        let snapshot = Snapshot::read(&path, &mirror, &inputs, Some(0))?;
        let files = PassFiles {
            recorder,
            auxiliary: None,
            environment: None,
            verified: None,
            provisional: true,
        };
        Edition::read(snapshot, files, engine, inputs, &stop, None)
    }))
}

fn render_cover(
    dir: Arc<TempDir>,
    limit: usize,
    xdv_root: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    index: Option<IndexPass>,
) -> std::sync::mpsc::Receiver<Cover> {
    render_async(move || {
        let pdf = dir.path().join("cover.pdf");
        if let Some(root) = xdv_root {
            // An incomplete XDV may omit global specials. Convert only
            // the frozen, complete pass for this read-only preview.
            #[cfg(windows)]
            let mut cmd = super::texlive::xdv_preview();
            #[cfg(not(windows))]
            let mut cmd = command("xdvipdfmx");
            cmd.current_dir(root)
                .env("TMPDIR", dir.path())
                .args(["-E", "-o"])
                .arg(&pdf)
                .arg(dir.path().join("cover.xdv"));
            super::process::drain(cmd, std::process::Stdio::null(), &stop, 40)?;
        }
        let mut cover = Edition::cover(&pdf, &stop)?;
        cover.read = prefix_reader(dir, limit);
        cover.index = index;
        Ok(cover)
    })
}

fn render_async(
    render: impl FnOnce() -> Result<Cover> + Send + 'static,
) -> std::sync::mpsc::Receiver<Cover> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = render();
        #[cfg(test)]
        if let Err(ref error) = result {
            eprintln!("early preview: {error:#}");
        }
        if let Ok(page) = result {
            let _ = tx.send(page);
        }
    });
    rx
}

#[cfg(windows)]
#[test]
#[ignore = "requires LuaLaTeX"]
fn lua_opening_draft_keeps_its_own_unresolved_pages() -> Result<()> {
    let dir = tempdir()?;
    let main = Path::new("main.tex");
    fs::write(
        dir.path().join(main),
        r"% !TeX program = lualatex
\documentclass{article}
\begin{document}
See page \pageref{end}.
\newpage The same second page.
\newpage Last.\label{end}
\end{document}",
    )?;
    let stop = AtomicBool::new(false);
    let first = std::cell::RefCell::new(None);
    let capture = |cover| *first.borrow_mut() = Some(cover);
    let doc = Compiler::new()?.compile_with_preview(
        dir.path(),
        main,
        Arc::new(Inputs::read(dir.path(), main)?),
        &stop,
        Some(Preview::Cover(&capture)),
        || true,
    )?;
    let cover = first.into_inner().context("no draft")?;
    ensure!(cover.proof_key.is_none());
    ensure!(cover.page.0 != doc.raster(0, &stop)?);
    let read = cover.read.context("no second page")?;
    ensure!(read(1, 1, &stop)?.0 == doc.raster(1, &stop)?);
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires the bundled pdfTeX and TeX Live"]
fn ordinary_first_pass_stops_before_an_unresolved_page() -> Result<()> {
    for query in [
        r"\listof{Scheme}{List of schemes}",
        r"\IfLabelExistsTF{end}{Known}{Missing}",
    ] {
        let dir = tempdir()?;
        let main = Path::new("main.tex");
        fs::write(
            dir.path().join(main),
            r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{float}
\newfloat{Scheme}{htbp}{lls}
\begin{document}
\setcounter{page}{-2}
Opening.\newpage
Second.\newpage
\immediate\write16{[1000] [1001]}
QUERY\newpage
See page \pageref{end}.
\begin{Scheme}\caption{Result}\end{Scheme}
\newpage Last.\label{end}
\end{document}"
                .replace("QUERY", query),
        )?;
        let stop = AtomicBool::new(false);
        let first = std::cell::RefCell::new(None);
        let capture = |cover| *first.borrow_mut() = Some(cover);
        let inputs = Arc::new(Inputs::read(dir.path(), main)?);
        let doc = Compiler::new()?.compile_with_preview(
            dir.path(),
            main,
            inputs,
            &stop,
            Some(Preview::Cover(&capture)),
            || true,
        )?;
        let cover = first.into_inner().context("no cover")?;
        ensure!(cover.page.0 == doc.raster(0, &stop)?);
        let read = cover.read.context("only the first page")?;
        ensure!(read(1, 1, &stop)?.0 == doc.raster(1, &stop)?);
        ensure!(read(2, 2, &stop).is_err());
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn native_reopen_requires_the_same_auxiliary_state() -> Result<()> {
    let dir = tempdir()?;
    let main = Path::new("main.tex");
    fs::write(dir.path().join(main), "Paper")?;
    let inputs = Inputs::read(dir.path(), main)?;
    let out = dir.path().join(".lowerleaf");
    fs::create_dir(&out)?;
    let pdf = out.join("main.pdf");
    let sync = out.join("main.synctex");
    let stamp = dir.path().join("proof");
    fs::write(&pdf, "proof")?;
    fs::write(&sync, "index")?;
    fs::write(out.join("main.aux"), "original")?;
    fs::write(out.join("main.fls"), "INPUT ./main.tex\n")?;
    let pass = PassFiles::read(&pdf);
    let shared = tex_environment(&inputs, &pdf, &pass.recorder).ok();
    fs::write(
        &stamp,
        inputs.proof_key("-pdf", &pdf, &sync, shared, pass.auxiliary.as_ref())?,
    )?;
    let read = || cached_pass(&pdf, &inputs, "-pdf", &stamp);
    assert!(read().is_some());
    fs::write(out.join("main.aux"), "modified")?;
    assert!(read().is_none());
    Ok(())
}

#[test]
fn reopening_uses_one_immutable_copy_for_every_preview_page() -> Result<()> {
    use lopdf::{Document, dictionary};
    let dir = tempdir()?;
    let path = dir.path().join("cached.pdf");
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let mut kids = Vec::new();
    for (w, h) in [(210, 300), (300, 210)] {
        let id = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Resources" => dictionary! {},
            "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()]
        });
        kids.push(id.into());
    }
    doc.set_object(
        pages,
        dictionary! {"Type" => "Pages", "Count" => 2, "Kids" => kids},
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    doc.save(&path)?;
    let main = Path::new("main.tex");
    fs::write(dir.path().join(main), "Paper")?;
    let inputs = Inputs::read(dir.path(), main)?;
    let sync = path.with_extension("synctex");
    let stamp = dir.path().join("proof");
    let style = dir.path().join("shared.sty");
    let bib = dir.path().join("shared library.bib");
    fs::write(&style, "Alpha")?;
    fs::write(&bib, "Alpha")?;
    // Include the external files read by bibliography tasks.
    fs::write(
        path.with_extension("fls"),
        format!(
            "INPUT {}
INPUT {}
",
            style.display(),
            bib.display()
        ),
    )?;
    fs::write(&sync, "first index")?;
    let shared = tex_environment(
        &inputs,
        &path,
        &fs::read_to_string(path.with_extension("fls"))?,
    )
    .ok();
    let key = inputs.proof_key("-pdf", &path, &sync, shared, None)?;
    fs::write(&stamp, key)?;
    let cached = || cached_cover(&path, &inputs, "-pdf", &stamp);
    let first = cached().context("snapshot")?;
    for file in [&style, &bib] {
        let modified = file.metadata()?.modified()?;
        fs::write(file, "Bravo")?;
        fs::File::options()
            .write(true)
            .open(file)?
            .set_modified(modified)?;
        assert!(cached().is_none());
        fs::write(file, "Alpha")?;
        assert_eq!(inputs.proof_key("-pdf", &path, &sync, shared, None)?, key);
    }
    fs::write(&sync, "other index")?;
    assert!(cached().is_none());
    fs::write(&sync, "first index")?;
    fs::write(&path, b"being rebuilt")?;
    assert!(cached().is_none());
    let cover = first.recv()?;
    assert_eq!(cover.proof_key, Some(key));
    assert_eq!(cover.page.1, [210., 300.]);
    let read = cover.read.context("second page unavailable")?;
    let (image, sizes) = read(0, 1, &AtomicBool::new(false))?;
    assert_eq!(sizes, [[210., 300.], [300., 210.]]);
    assert!(image.width() > image.height());
    assert!(read(1, 2, &AtomicBool::new(false)).is_err());
    Ok(())
}

#[test]
fn open_xdv_can_precede_label_state_and_later_specials() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    fs::write(root.path().join(main), r"\documentclass{article}")?;
    let mut inputs = Inputs::read(root.path(), main)?;
    assert!(can_preview_first_pass(&inputs, true));
    for probe in [
        r"\IfLabelExistsTF{key}{A}{B}",
        r"\IfPropertyRecordedTF{key}{abspage}{A}{B}",
    ] {
        inputs.texts.insert("later.tex".into(), probe.into());
        assert!(!can_preview_first_pass(&inputs, true));
    }
    inputs.texts.insert(
        "later.tex".into(),
        r"\newpage\special{pdf:bop q 1 0 0 1 10 15 cm}\special{pdf:eop Q}".into(),
    );
    assert!(!can_preview_first_pass(&inputs, true));
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_direct_output_read_can_bypass_the_search_path() -> Result<()> {
    use std::io::Write;
    let main = Path::new("main.tex");
    for access in [
        "Lowerleaf: input .lowerleaf/MAIN.pdf",
        "Lowerleaf: native pdfTeX required",
    ] {
        let mut trace = tempfile::NamedTempFile::new()?;
        writeln!(
            trace,
            "kdebug:kpse_find_file: searching for ./main.tex of type tex"
        )?;
        writeln!(trace, "Lowerleaf: input .lowerleaf/main.aux")?;
        assert!(unobserved(&trace, main));
        writeln!(trace, "{access}")?;
        assert!(!unobserved(&trace, main));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn an_up_to_date_document_does_not_require_native_only_passes() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    fs::write(
        root.join(main),
        r"% !TeX program = pdflatex
\documentclass{article}\begin{document}No changes.\end{document}",
    )?;
    let inputs = Arc::new(Inputs::read(root, main)?);
    let mut compiler = Compiler::new()?;
    let stop = AtomicBool::new(false);
    let first = compiler.compile(root, main, inputs.clone(), &stop)?;
    assert!(!compiler.native_pdf);
    let _ = compiler.compile_with_preview(
        root,
        main,
        inputs,
        &stop,
        Some(Preview::Previous(&first)),
        || true,
    )?;
    assert!(!compiler.native_pdf);
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_late_output_query_sees_the_previous_pdf() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("main.tex");
    fs::create_dir(root.join("sections"))?;
    fs::write(root.join("sections/a.tex"), r"\section{Result}\label{a}")?;
    fs::write(
        root.join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\begin{document}
\ifcsname r@a\endcsname
\def\stem{ma}
\IfFileExists{\stem in.pdf}{\typeout{PREVIOUS-PDF-FOUND}Present}{Absent}
\fi
See \ref{a}.
\include{sections/a}
\newsavebox{\panel}\sbox{\panel}{\includegraphics[width=1cm]{plot.png}}
\end{document}",
    )?;
    // An unused savebox exercises the large-image estimate cheaply.
    let mut encoder = png::Encoder::new(fs::File::create(root.join("plot.png"))?, 5120, 5000);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::One);
    encoder.set_palette(vec![10, 20, 30, 220, 221, 222]);
    encoder
        .write_header()?
        .write_image_data(&vec![0; 640 * 5000])?;
    let inputs = Arc::new(Inputs::read(root, main)?);
    assert!(super::standby::heavy_figures(&inputs, root));
    let mut compiler = Compiler::new()?;
    compiler.compile(root, main, inputs, &AtomicBool::new(false))?;
    assert!(fs::read_to_string(compiler.artifact(main, "log"))?.contains("PREVIOUS-PDF-FOUND"));
    Ok(())
}

#[test]
fn a_log_dependency_can_require_a_second_pass_without_a_recorder_input() -> Result<()> {
    let dir = tempdir()?;
    let main = Path::new("main.tex");
    // A failed size query leaves no INPUT in the first .fls. The package
    // reports its dependency through the log before creating that file.
    fs::write(
        dir.path().join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\newwrite\hint
\begin{document}
\typeout{(.lowerleaf/hint.dat)}
\ifnum0\pdffilesize{hint.dat}>0 \typeout{HINT-PRESENT}Present\else Absent\fi.
\immediate\openout\hint=hint.dat
\immediate\write\hint{new}
\immediate\closeout\hint
\end{document}",
    )?;
    let inputs = Arc::new(Inputs::read(dir.path(), main)?);
    let mut compiler = Compiler::new()?;
    compiler.compile(dir.path(), main, inputs, &AtomicBool::new(false))?;
    assert!(fs::read_to_string(compiler.artifact(main, "log"))?.contains("HINT-PRESENT"));
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires bundled engines and TeX Live"]
fn a_page_move_must_reach_generated_and_aliased_references() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let stop = AtomicBool::new(false);
    for engine in ["pdflatex", "xelatex", "lualatex"] {
        let mut compiler = Compiler::new()?;
        let mut build = |pre: &str, read: &str, page: usize| -> Result<String> {
            let mark = |n| if page == n { r"\label{eq:one}" } else { "" };
            let text = format!(
                r"% !TeX program = {engine}
\documentclass{{article}}
\usepackage{{refcount}}
{pre}
\begin{{document}}
One.\refstepcounter{{equation}} {read}\newpage
Two. {}\newpage
Three. {}
\end{{document}}",
                mark(2),
                mark(3)
            );
            fs::write(root.path().join(main), text)?;
            compiler.compile(
                root.path(),
                main,
                Inputs::read(root.path(), main)?.into(),
                &stop,
            )?;
            Ok(fs::read_to_string(compiler.artifact(main, "log"))?)
        };
        build("", "", 2)?;
        // A one-pass completion preserves the kernel's final comparison
        // in the transcript. The next edit consumes this new value.
        assert!(
            build("", "", 3)?.contains(super::log::LABEL_RERUN),
            "{engine}"
        );
        let read = r"\def\key{eq:one}\pageref{\key}\typeout{DYNAMIC=\getpagerefnumber{\key}}";
        assert!(build("", read, 2)?.contains("DYNAMIC=2"), "{engine}");
        let alias = r"\let\oldlabel\newlabel
\def\newlabel#1#2{\oldlabel{#1}{#2}\gdef\copied{#2}}";
        let read = r"\def\second#1#2#3\stop{#2}\typeout{COPIED=\expandafter\second\copied\stop}";
        assert!(build(alias, read, 3)?.contains("COPIED=3"), "{engine}");
    }
    Ok(())
}

#[test]
fn include_can_open_chapter_auxiliaries_in_the_private_output() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    fs::create_dir_all(root.path().join("chapters/part"))?;
    fs::write(
        root.path().join("chapters/part/text.tex"),
        r"Text.\label{t}",
    )?;
    fs::write(
        root.path().join(main),
        r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
\include{chapters/part/text}
Page \pageref{t}.
\end{document}",
    )?;
    let mut compiler = Compiler::new()?;
    let inputs = Arc::new(Inputs::read(root.path(), main)?);
    compiler.compile(root.path(), main, inputs, &AtomicBool::new(false))?;
    let file = Path::new("chapters/part/text.aux");
    assert!(fs::read_to_string(compiler.output.join(file))?.contains(r"\newlabel{t}"));
    assert!(!root.path().join(file).exists());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires TeX Live with Biber"]
fn bibliography_is_visible_to_a_preamble_query_on_the_next_pass() -> Result<()> {
    for engine in ["pdflatex", "xelatex", "lualatex"] {
        let project = tempdir()?;
        let main = Path::new("main.tex");
        fs::write(
            project.path().join(main),
            r"% !TeX program = ENGINE
\documentclass{article}
\IfFileExists{main.bbl}{}{\IfFileExists{main.bcf}{\errmessage{Missing bibliography}}{}}
\usepackage{biblatex}
\addbibresource{refs.bib}
\begin{document}
See \cite{a}.\printbibliography
\end{document}"
                .replace("ENGINE", engine),
        )?;
        fs::write(project.path().join("refs.bib"), "@misc{a,title={Amber}}")?;
        let stop = AtomicBool::new(false);
        let mut compiler = Compiler::new()?;
        let first = std::cell::RefCell::new(None);
        let capture = |cover| *first.borrow_mut() = Some(cover);
        let doc = compiler.compile_with_preview(
            project.path(),
            main,
            Inputs::read(project.path(), main)?.into(),
            &stop,
            Some(Preview::Cover(&capture)),
            || true,
        )?;
        let cover = first.into_inner().context("missing first pass")?;
        assert!(cover.proof_key.is_none());
        ensure!(cover.page.0 != doc.raster(0, &stop)?);
        assert!(fs::read_to_string(compiler.artifact(main, "bbl"))?.contains("Amber"));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires TeX Live with Biber and MakeIndex"]
fn bibliography_and_index_follow_independent_edits() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let mut compiler = Compiler::new()?;
    let stop = AtomicBool::new(false);
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{biblatex}
\addbibresource{refs.bib}
\usepackage{makeidx}\makeindex
\begin{document}
Body \cite{a}.\index{First}
\printbibliography
\printindex
\end{document}";
    let bbl = compiler.artifact(main, "bbl");
    let ind = compiler.artifact(main, "ind");
    let mut build = |topic: &str, title: &str| -> Result<_> {
        fs::write(root.path().join(main), source.replace("First", topic))?;
        fs::write(
            root.path().join("refs.bib"),
            format!("@misc{{a,title={{{title}}}}}"),
        )?;
        compiler.compile(
            root.path(),
            main,
            Inputs::read(root.path(), main)?.into(),
            &stop,
        )?;
        assert!(fs::read_to_string(&bbl)?.contains(title));
        assert!(fs::read_to_string(&ind)?.contains(topic));
        Ok((bbl.metadata()?.modified()?, ind.metadata()?.modified()?))
    };
    let (first_bib, _) = build("First", "Amber")?;
    let (second_bib, second_index) = build("Other", "Amber")?;
    assert_eq!(first_bib, second_bib);
    let (_, third_index) = build("Other", "Coral")?;
    assert_eq!(second_index, third_index);
    Ok(())
}

#[cfg(windows)]
#[test]
fn an_authors_bibliography_can_replace_a_generated_one() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let mut compiler = Compiler::new()?;
    let stop = AtomicBool::new(false);
    let mut build = |body: &str| -> Result<_> {
        fs::write(
            root.path().join(main),
            format!(
                "% !TeX program = pdflatex\n\\documentclass{{article}}\n\\begin{{document}}\nSee \\cite{{a}}. {body}\n\\end{{document}}"
            ),
        )?;
        compiler.compile(
            root.path(),
            main,
            Inputs::read(root.path(), main)?.into(),
            &stop,
        )
    };
    fs::write(root.path().join("refs.bib"), r"@misc{a,title={Generated}}")?;
    let bib = r"\bibliographystyle{plain}\bibliography{refs.bib}";
    let initial = build(bib)?;
    assert!(
        initial.pages[0]
            .words
            .iter()
            .any(|w| w.text.starts_with("Generated"))
    );
    fs::write(
        root.path().join("main.bbl"),
        r"\begin{thebibliography}{1}\bibitem{a} Supplied.\end{thebibliography}",
    )?;
    let supplied = build(r"\newcommand{\refs}{\input{main.bbl}}\refs")?;
    assert!(
        supplied.pages[0]
            .words
            .iter()
            .any(|w| w.text.starts_with("Supplied"))
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_restored_bibliography_follows_the_actual_citations() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let files = || Inputs::read(root.path(), main).map(Arc::new);
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
First \cite{a}.
\bibliographystyle{plain}
\bibliography{refs}
\end{document}";
    fs::write(root.path().join(main), source)?;
    fs::write(
        root.path().join("refs.bib"),
        r"@misc{a,title={Amber}}
@misc{b,title={Violet}}",
    )?;
    let stop = AtomicBool::new(false);
    let mut compiler = Compiler::new()?;
    let mut doc = compiler.compile(root.path(), main, files()?, &stop)?;
    let log = compiler.artifact(main, "blg");
    for (cite, title) in [("a", "Amber"), ("b", "Violet")] {
        let text = source
            .replace("First", "Later text")
            .replace("{a}", &format!("{{{cite}}}"));
        fs::write(root.path().join(main), &text)?;
        compiler.compile_with_preview(
            root.path(),
            main,
            files()?,
            &stop,
            Some(Preview::Previous(&doc)),
            || true,
        )?;
        compiler.finish(false)?;
        let before = log.metadata()?.modified()?;
        fs::write(root.path().join(main), text.replace("Later text", "Saved"))?;
        doc = compiler.compile_with_preview(
            root.path(),
            main,
            files()?,
            &stop,
            Some(Preview::Previous(&doc)),
            || true,
        )?;
        compiler.finish(true)?;
        let bbl = fs::read_to_string(compiler.artifact(main, "bbl"))?;
        ensure!(bbl.contains(title) && doc.pages[0].words.iter().any(|w| w.text == "Saved"));
        assert_eq!(before == log.metadata()?.modified()?, cite == "a");
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn undo_lets_the_driver_reuse_the_restored_edition() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let saved = |text: &str| -> Result<_> {
        fs::write(root.path().join(main), text)?;
        Inputs::read(root.path(), main).map(Arc::new)
    };
    let stop = AtomicBool::new(false);
    let mut compiler = Compiler::new()?;
    // An input known only to the recorder can change independently of the editor.
    let external = compiler.mirror.join("extra.tex");
    fs::write(&external, "Last.")?;
    let text = r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}
Initial text.\newpage \input{extra}
\end{document}";
    let original = compiler.compile(root.path(), main, saved(text)?, &stop)?;
    let build = |c: &mut Compiler, text: &str, prior: &Edition| {
        c.compile_with_preview(
            root.path(),
            main,
            saved(text)?,
            &stop,
            Some(Preview::Previous(prior)),
            || true,
        )
    };
    let edit = text.replace("Initial text.", r"B.\newpage C.");
    assert_eq!(edit.len(), text.len());
    ensure!(build(&mut compiler, &edit, &original)?.pages.len() == 3);
    compiler.finish(false)?;
    let log = compiler.artifact(main, "log");
    let restored = log.metadata()?.modified()?;
    // Even equal-length saves can arrive within one filesystem clock tick.
    fs::File::options()
        .write(true)
        .open(compiler.mirror.join(main))?
        .set_modified(std::time::SystemTime::now())?;
    let undo = build(&mut compiler, text, &original)?;
    compiler.finish(true)?;
    ensure!(
        log.metadata()?.modified()? == restored,
        "forced unchanged TeX pass"
    );
    ensure!(!compiler.native_pdf && undo.pages.len() == 2);
    ensure!(Arc::ptr_eq(&undo.flow, &original.flow));
    ensure!(undo.raster(0, &stop)? == original.raster(0, &stop)?);

    let invalid = text.replace("Initial text.", r"\badCommand");
    ensure!(build(&mut compiler, &invalid, &undo).is_err());
    compiler.finish(false)?;
    fs::write(&external, r"Two.\newpage Three.")?;
    let current = build(&mut compiler, text, &undo)?;
    compiler.finish(true)?;
    ensure!(current.pages.len() == 3 && !Arc::ptr_eq(&current.flow, &undo.flow));
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
#[cfg_attr(target_os = "linux", ignore = "requires pdfLaTeX and Poppler")]
#[test]
fn a_completed_but_superseded_edition_cannot_seed_the_next_save() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let files = || Inputs::read(root.path(), main).map(Arc::new);
    let stop = AtomicBool::new(false);
    let mut compiler = Compiler::new()?;
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{refcount}
\begin{document}
Page \pageref{target}. Old
\section{Result}\label{target}
\end{document}";
    fs::write(root.path().join(main), source)?;
    let first = compiler.compile(root.path(), main, files()?, &stop)?;
    fs::write(root.path().join(main), source.replace("Old", r"\newpage"))?;
    let next = compiler.compile_with_preview(
        root.path(),
        main,
        files()?,
        &stop,
        Some(Preview::Previous(&first)),
        || true,
    )?;
    assert_eq!((first.pages.len(), next.pages.len()), (1, 2));
    compiler.finish(false)?;
    // The file watcher and the editor's save can report the same text
    // separately. Another save must still be able to interrupt that retry.
    let retry = compiler.compile_with_preview(
        root.path(),
        main,
        files()?,
        &stop,
        Some(Preview::Previous(&first)),
        || false,
    );
    assert!(retry.is_err());
    assert!(
        compiler.state == Output::Restored,
        "retry lost its checkpoint"
    );
    assert_eq!(
        fs::read(compiler.artifact(main, "pdf"))?,
        fs::read(&first.pdf)?
    );
    let last = source.replace("Old", r"\ifnum\getpagerefnumber{target}=2\relax\newpage\fi");
    fs::write(root.path().join(main), last)?;
    let doc = compiler.compile(root.path(), main, files()?, &stop)?;
    assert_eq!(doc.pages.len(), 1);
    Ok(())
}

#[cfg(windows)]
#[test]
fn interrupted_opening_keeps_the_drivers_labels_without_a_partial_pdf() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let main = Path::new("paper.tex");
    let mut plot = png::Encoder::new(fs::File::create(root.join("plot.png"))?, 5000, 5000);
    plot.set_color(png::ColorType::Indexed);
    plot.set_depth(png::BitDepth::One);
    plot.set_palette(vec![0, 0, 0, 255, 255, 255]);
    plot.write_header()?
        .write_image_data(&vec![0; 625 * 5000])?;
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\usepackage{graphicx}
\pagestyle{empty}
\begin{document}
See \pageref{plot}
\newpage
\includegraphics[width=40pt]{plot.png}\label{plot}
\end{document}";
    let mut compiler = Compiler::new()?;
    let stop = AtomicBool::new(false);
    let files = || Inputs::read(root, main).map(Arc::new);
    fs::write(root.join(main), source)?;
    let cover = |_| {};
    let run = |compiler: &mut Compiler, current| {
        compiler.compile_with_preview(
            root,
            main,
            files()?,
            &stop,
            Some(Preview::Cover(&cover)),
            || current,
        )
    };
    ensure!(files()?.driver(main) == "-pdf");
    assert!(run(&mut compiler, false).is_err());
    ensure!(compiler.state == Output::Restored);
    let labels = compiler.artifact(main, "aux");
    let first = fs::read_to_string(&labels)?;
    assert!(first.contains(r"\newlabel{plot}"));
    assert!(!compiler.artifact(main, "pdf").exists());
    fs::write(
        root.join(main),
        source.replace(r"\newpage", r"\newpage More\newpage"),
    )?;
    assert!(run(&mut compiler, false).is_err());
    assert_eq!(first, fs::read_to_string(&labels)?);
    let doc = run(&mut compiler, true)?;
    compiler.finish(true)?;
    assert_eq!(doc.pages.len(), 3);
    assert!(doc.pages[0].words.iter().any(|word| word.text == "3"));
    Ok(())
}

#[cfg(windows)]
#[test]
fn shared_checkpoint_survives_earlier_writes_and_cancellation() -> Result<()> {
    let root = tempdir()?;
    let main = Path::new("main.tex");
    let inputs = || Inputs::read(root.path(), main).map(Arc::new);
    let stop = AtomicBool::new(false);
    let mut compiler = Compiler::new()?;
    let source = r"% !TeX program = pdflatex
\documentclass{article}
\begin{document}Original\end{document}";
    fs::write(root.path().join(main), source)?;
    let first = compiler.compile(root.path(), main, inputs()?, &stop)?;
    let original = fs::read(&first.pdf)?;
    let output = compiler.artifact(main, "pdf");
    let shared = super::texlive::pdftex().is_some()
        && fs::hard_link(&first.pdf, first.pdf.with_extension("probe")).is_ok();
    for body in [
        r"Revised.",
        r"\newwrite\fp\immediate\openout\fp=\jobname.pdf\relax
          \immediate\write\fp{temporary}\immediate\closeout\fp Revised.",
    ] {
        fs::write(root.path().join(main), source.replace("Original", body))?;
        let next = compiler.compile_with_preview(
            root.path(),
            main,
            inputs()?,
            &stop,
            Some(Preview::Previous(&first)),
            || true,
        )?;
        let backup = compiler.pending.as_ref().context("missing backup")?;
        assert_eq!(backup.pdf.is_some(), shared);
        assert_eq!(
            fs::read(backup.dir.path().join("saved/main.pdf"))?,
            original
        );
        assert_eq!(fs::read(&output)?, fs::read(&next.pdf)?);
        assert_ne!(fs::read(&output)?, original);
        compiler.finish(false)?;
        assert_eq!(fs::read(&output)?, original);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_closing_output_handle_keeps_the_last_complete_pass() -> Result<()> {
    let mut compiler = Compiler::new()?;
    let file = compiler.output.join("main.aux");
    fs::write(&file, "stable")?;
    compiler.pending = Some(checkpoint(&compiler.output, None)?);
    fs::write(&file, "partial")?;
    let reader = fs::File::open(&file)?;
    let closing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(35));
        drop(reader);
    });
    compiler.finish(false)?;
    closing.join().unwrap();
    ensure!(compiler.state == Output::Restored);
    assert_eq!(fs::read(&file)?, b"stable");
    Ok(())
}

#[test]
fn checkpoint_restores_auxiliary_files_and_large_proofs() -> Result<()> {
    let root = tempdir()?;
    let output = root.path().join("source/.lowerleaf");
    fs::create_dir_all(&output)?;
    fs::write(output.join("main.aux"), "label 1")?;
    fs::write(output.join("main.toc"), "chapter")?;
    let backup = checkpoint(&output, None)?.dir;
    fs::write(output.join("main.aux"), "partial")?;
    fs::remove_file(output.join("main.toc"))?;
    fs::write(output.join("main.tmp"), "incomplete")?;
    restore(&output, backup)?;
    assert_eq!(fs::read(output.join("main.aux"))?, b"label 1");
    assert_eq!(fs::read(output.join("main.toc"))?, b"chapter");
    assert!(!output.join("main.tmp").exists());
    fs::create_dir_all(output.join("chapter/part"))?;
    fs::write(output.join("chapter/part/main.aux"), "chapter label")?;
    let backup = checkpoint(&output, None)?.dir;
    fs::write(output.join("chapter/part/main.aux"), "partial")?;
    restore(&output, backup)?;
    assert_eq!(
        fs::read(output.join("chapter/part/main.aux"))?,
        b"chapter label"
    );
    assert_eq!(fs::read(output.join("main.aux"))?, b"label 1");
    let pdf = output.join("main.pdf");
    fs::File::create(&pdf)?.set_len(33 * 1024 * 1024)?;
    let backup = checkpoint(&output, None)?.dir;
    fs::write(&pdf, b"partial")?;
    restore(&output, backup)?;
    assert_eq!(pdf.metadata()?.len(), 33 * 1024 * 1024);
    Ok(())
}
