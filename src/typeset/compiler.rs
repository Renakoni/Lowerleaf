use super::{Edition, process::check_progress};
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
use tempfile::{TempDir, tempdir};

#[derive(Default, PartialEq)]
enum Output {
    #[default]
    Unchecked,
    Complete,
    Restored,
}

pub(super) type Cover = (eframe::egui::ColorImage, [f32; 2]);

pub(super) enum Preview<'a> {
    Cover(&'a dyn Fn(Cover)),
    Previous(&'a Edition),
}

mod eps;

// A supplied bibliography must be the one the manuscript explicitly inputs.
// The driver checks the actual .aux and recorder before skipping BibTeX.
fn supplied_bibliography(inputs: &Inputs, main: &Path) -> bool {
    let file = main.with_extension("bbl");
    if main.components().count() != 1
        || !inputs
            .texts
            .get(&file)
            .is_some_and(|s| s.contains(r"\begin{thebibliography}"))
    {
        return false;
    }
    let Some(name) = file.to_str() else {
        return false;
    };
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
    {
        return false;
    }
    let input = format!(r"\input{{{name}}}");
    let mut supplied = false;
    for line in inputs.texts[main].lines() {
        let code = line.split_once('%').map_or(line, |v| v.0).trim();
        if code.contains(r"\bibliography{")
            || code.contains(r"\addbibresource")
            || code.contains("biblatex")
        {
            return false;
        }
        supplied |= code == input;
    }
    supplied
}

pub struct Compiler {
    generated: Vec<(PathBuf, PathBuf, Arc<TempDir>)>,
    _scratch: Option<TempDir>,
    _lease: Option<fs::File>,
    mirror: PathBuf,
    output: PathBuf,
    previous: Option<Arc<Inputs>>,
    state: Output,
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
            _scratch: Some(scratch),
            _lease: None,
        })
    }
    // Keep one ordinary project warm across launches. latexmk owns its dependency
    // database; it still checks the mirrored sources, figures and bibliography.
    // An overlapping window or temporary manuscript gets its own workspace.
    pub(super) fn last_project(root: &Path, main: &Path) -> Result<Self> {
        ensure!(
            !root.starts_with(std::env::temp_dir().canonicalize()?),
            "临时工程"
        );
        let local = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
            .context("找不到本地缓存目录")?;
        let cache = local.join("Lowerleaf/tex-work-v1");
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
        let identity = serde_json::to_vec(&(root, main))?;
        let owner = cache.join("project.json");
        let mirror = cache.join("source");
        let output = mirror.join(".lowerleaf");
        let same = fs::read(&owner).ok().as_ref() == Some(&identity);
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
            fs::write(owner, identity)?;
        }
        fs::create_dir_all(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: previous.map(Arc::new),
            generated: Vec::new(),
            state: Output::Unchecked,
            _scratch: None,
            _lease: Some(lease),
        })
    }
    pub(super) fn picture(
        &self,
        root: &Path,
        main: &Path,
        next: &Inputs,
    ) -> Option<super::picture::Replacement> {
        let old = self.previous.as_ref()?;
        let file = next.replaced_picture(old)?;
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
            old.clone(),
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
        self.compile_with_preview(root, main, inputs, stop, None, || true)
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
        let (mut preview, previous) = match preview {
            Some(Preview::Cover(send)) => (Some(send), None),
            Some(Preview::Previous(doc)) => (None, Some(doc)),
            None => (None, None),
        };
        let building = self
            ._lease
            .as_ref()
            .map(|_| self.mirror.with_file_name("building"));
        let proof_key = self.mirror.with_file_name("proof-v1");
        // Only the first build in a leased workspace can reopen an old proof.
        // A changed or truncated artifact may still look current to latexmk.
        let reopening = preview.is_some()
            && self.previous.is_some()
            && building.as_ref().is_some_and(|p| !p.exists());
        if let Some(path) = &building {
            fs::write(path, [])?;
        }
        // BibTeX's old output would shadow the author's .bbl after a switch.
        let supplied = supplied_bibliography(&inputs, main);
        let stale = supplied && self.artifact(main, "bbl").is_file();
        if stale {
            fs::remove_file(self.artifact(main, "bbl"))?;
        }
        let replaced = inputs
            .mirror(root, &self.mirror, self.previous.as_deref())
            .context("无法准备排版工作目录")?
            || stale;
        // Added files can shadow system packages or change \IfFileExists branches
        // that were absent from the previous recorder file.
        let engine = inputs.driver(main);
        let changed_paths = self.previous.as_ref().is_some_and(|old| {
            !old.paths().eq(inputs.paths())
                || old.manifest() != inputs.manifest()
                || old.driver(main) != engine
        });
        let same_text = self
            .previous
            .as_ref()
            .is_some_and(|old| old.texts == inputs.texts);
        let prior_state = std::mem::take(&mut self.state);
        let retry = prior_state != Output::Complete && !reopening && self.previous.is_some();
        let interruptible = cfg!(windows)
            && prior_state != Output::Unchecked
            && self.previous.as_ref().is_some_and(|old| {
                (!same_text && inputs.same_dependencies(old))
                    || (same_text && inputs.replaced_picture(old).is_some())
            });
        // Never interrupt a first pass or a build without a restorable
        // output tree. A new revision must not see half-written aux files.
        let backup = interruptible
            .then(|| checkpoint(&self.output).ok())
            .flatten();
        #[cfg(windows)]
        let fresh = self.previous.is_none();
        #[cfg(windows)]
        let caption = prior_state == Output::Complete
            && !replaced
            && !changed_paths
            && !same_text
            && engine == "-pdf"
            && backup.is_some()
            && previous.is_some_and(|doc| {
                self.previous
                    .as_ref()
                    .is_some_and(|old| Arc::ptr_eq(old, &doc.inputs))
                    && super::standby::caption_pass(doc, &inputs, main)
            });
        self.previous = Some(inputs.clone());
        let artifact = |ext: &str| self.artifact(main, ext);
        let verified = reopening
            && same_text
            && !replaced
            && !changed_paths
            && inputs
                .proof_key(engine, &artifact("pdf"), &artifact("synctex"))
                .is_ok_and(|key| fs::read(&proof_key).is_ok_and(|saved| saved == key));
        let mut prior = verified.then(|| cached_cover(&artifact("pdf"))).flatten();
        let mut cmd = command("latexmk");
        cmd.current_dir(&self.mirror).arg("-norc");
        // Some journal archives supply their styles in bst/. BibTeX
        // runs in the output directory. Search the default paths first.
        if inputs.dirs.iter().any(|p| p == Path::new("bst"))
            && std::env::var_os("BSTINPUTS").is_none()
            && let Ok(paths) =
                std::env::join_paths(["", &crate::project::display_path(&self.mirror.join("bst"))])
        {
            cmd.env("BSTINPUTS", paths);
        }
        let first_pass = preview.filter(|_| {
            !artifact("pdf").exists() && can_preview_first_pass(&inputs, engine == "-xelatex")
        });
        #[cfg(windows)]
        let tex_live = super::texlive::launcher(&mut cmd);
        #[cfg(windows)]
        if tex_live
            // Keep the first real PDF if it can provide a page while references settle.
            && first_pass.is_none()
            && engine == "-pdf"
            && ((fresh && !artifact("pdf").exists() && !artifact("aux").exists()) || caption)
            && super::standby::heavy_figures(&inputs, &self.mirror)
            // Set aside just the private output, after checkpointing it. A
            // successful build must produce a PDF even if the hint was wrong.
            && (fresh || backup.as_ref().is_some_and(|b| {
                fs::rename(artifact("pdf"), b.path().join("prior.pdf")).is_ok()
            }))
        {
            cmd.args(["-e", include_str!("cold.latexmkrc")]);
        }
        #[cfg(windows)]
        if tex_live
            && inputs.paths().any(|path| {
                path.components().count() == 1
                    && path
                        .extension()
                        .is_some_and(|ext| ext == "bib" || ext == "bst")
            })
        {
            cmd.args(["-e", include_str!("localbib.latexmkrc")]);
        }
        if supplied {
            cmd.args(["-e", include_str!("supplied.latexmkrc")]);
        }
        // TeX can rewrite e.g. .toc in the same second without changing its
        // length. Refresh just the private outputs before latexmk decides
        // whether another pass is needed. Keep its per-rule input hashes.
        cmd.args([
            "-e",
            r"if (defined &add_hook) { add_hook('after_xlatex', sub {
            delete @main::fdb_current{grep { m{\A(?:\./)?\.lowerleaf/} } keys %main::fdb_current};
            return 0;
        }); }",
        ]);
        // Older latexmk versions rerun for logreq's own acknowledgement.
        // Leave documents that inspect generated files to the usual driver.
        let bib = (inputs
            .texts
            .values()
            .any(|s| s.contains("{biblatex}") || s.contains(r"\addbibresource"))
            && !inputs.reads_file_details()
            && !inputs.texts.values().any(|s| s.contains("run.xml")))
        .then(tempdir);
        if let Some(Ok(dir)) = &bib {
            let file = dir.path().join("bibpass.latexmkrc");
            if fs::write(&file, include_bytes!("bibpass.latexmkrc")).is_ok() {
                cmd.arg("-r").arg(file);
            }
        }
        if changed_paths || replaced || retry || (reopening && !verified) {
            cmd.arg("-g");
        }
        let preview_dir = first_pass.and_then(|_| tempdir().ok()).map(Arc::new);
        if let Some(dir) = &preview_dir {
            let rc = dir.path().join("cover.latexmkrc");
            if fs::write(&rc, include_bytes!("first_page.latexmkrc")).is_ok() {
                cmd.arg("-r")
                    .arg(rc)
                    .env("LOWERLEAF_PASS_PDF", artifact("pdf"))
                    .env("LOWERLEAF_COVER", dir.path().join("cover"));
            }
        }
        #[cfg(windows)]
        if engine == "-xelatex" {
            super::texlive::font_cache(&mut cmd);
        }
        // The Windows TeX Live driver can wait on stdin while XeTeX runs.
        // Keep the rc alive through all passes, including error recovery.
        #[cfg(windows)]
        let converter_dir = (tex_live && engine == "-xelatex").then(tempdir);
        #[cfg(windows)]
        if let Some(Ok(dir)) = &converter_dir {
            let file = dir.path().join("convert.latexmkrc");
            if fs::write(&file, include_bytes!("convert.latexmkrc")).is_ok() {
                cmd.arg("-r").arg(file);
            }
        }
        cmd.args([
            engine,
            // This private index is read immediately, then rewritten with
            // source aliases. Avoid compressing it just to decompress it.
            "-synctex=-1",
            "-file-line-error",
            "-interaction=nonstopmode",
            "-halt-on-error",
            "-no-shell-escape",
        ])
        .arg("-outdir=.lowerleaf")
        .arg(Path::new(".").join(main));
        let cover = preview_dir.as_ref().map(|d| d.path().join("cover.pdf"));
        let mut prefix = (engine == "-xelatex" && cover.is_some() && !artifact("xdv").exists())
            .then(|| artifact("xdv"));
        let end = Arc::new(AtomicBool::new(false));
        let result = check_progress(cmd, stop, 120, || {
            if prefix
                .as_ref()
                .is_some_and(|path| path.metadata().is_ok_and(|s| s.len() >= XDV_CHUNK))
                && let Some(path) = prefix.take()
            {
                let (tx, rx) = std::sync::mpsc::channel();
                prior = Some(rx);
                let root = self.mirror.clone();
                let stop = end.clone();
                std::thread::spawn(move || {
                    if let Ok(image) = first_xdv(&path, &root, &stop) {
                        let _ = tx.send(image);
                    }
                });
            }
            if prior.is_none()
                && let Some(dir) = &preview_dir
                && cover.as_ref().is_some_and(|file| file.is_file())
            {
                prior = Some(render_cover(dir.clone(), end.clone()));
            }
            if let Some(send) = preview
                && let Some(image) = prior.as_ref().and_then(|rx| rx.try_recv().ok())
            {
                preview = None;
                send(image);
            }
            backup.is_none() || current()
        });
        end.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(backup) = backup
            && result.is_err()
            && !current()
        {
            // The next pass always rechecks the recovered dependency database
            // with -g. Abandon this private mirror if a handle is still open.
            if restore(&self.output, backup).is_ok() {
                self.state = Output::Restored;
                #[cfg(test)]
                eprintln!("Lowerleaf superseded pass restored");
            } else {
                *self = Self::new()?;
            }
            anyhow::bail!("本次排版已被更新的稿件取代");
        }
        result.context("TeX 排版未完成")?;
        ensure!(current(), "本次排版已被更新的稿件取代");
        let mut edition = Edition::read(
            &artifact("pdf"),
            &artifact("synctex"),
            &self.mirror,
            engine,
            inputs,
            stop,
            previous,
        )?;
        // Reuse only the converted PDFs already approved for this revision.
        for (_, name, cache) in &self.generated {
            edition
                .converted
                .push((name.strip_prefix(&self.mirror)?.to_owned(), cache.clone()));
        }
        if let Some(path) = building {
            if let Ok(key) =
                edition
                    .inputs
                    .proof_key(engine, &artifact("pdf"), &artifact("synctex"))
            {
                let _ = fs::write(proof_key, key);
            }
            fs::remove_file(path)?;
        }
        self.state = Output::Complete;
        Ok(edition)
    }
}

// Bound both copy cost and space. Projects with subdirectories, links,
// or large outputs finish the current pass and skip indexing it instead.
fn checkpoint(output: &Path) -> Result<TempDir> {
    ensure!(output.symlink_metadata()?.is_dir());
    let mut left = 32 * 1024 * 1024u64;
    let mut files = Vec::new();
    for entry in fs::read_dir(output)? {
        let file = entry?;
        ensure!(files.len() < 128 && file.file_type()?.is_file());
        left = left
            .checked_sub(file.metadata()?.len())
            .context("output size")?;
        files.push(file);
    }
    let dir = tempfile::tempdir_in(
        output
            .parent()
            .and_then(Path::parent)
            .context("workspace")?,
    )?;
    let saved = dir.path().join("saved");
    fs::create_dir(&saved)?;
    for file in files {
        fs::copy(file.path(), saved.join(file.file_name()))?;
    }
    Ok(dir)
}

fn restore(output: &Path, backup: TempDir) -> Result<()> {
    fs::rename(output, backup.path().join("partial"))?;
    fs::rename(backup.path().join("saved"), output)?;
    Ok(())
}

fn can_preview_first_pass(inputs: &Inputs, xdv: bool) -> bool {
    // An open XDV may precede the log. A message like "[300]" can
    // also look like a completed page to the first-pass log reader.
    let trust_log = !xdv
        && !inputs
            .texts
            .values()
            .any(|s| s.contains(r"\typeout") || s.contains(r"\message"));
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
                    | "getrefnumber"
                    | "getpagerefnumber"
                    | "getrefbykeydefault"
                    | "PreviousTotalPages"
                    | "@abspage@last"
                    | "total"
                    | "totvalue"
                    | "@starttoc"
            ) {
                return true;
            }
            // An XDV prefix can arrive before the auxiliary records
            // for author footnotes and affiliations have been written.
            if xdv
                && (matches!(name, "ead" | "affiliation" | "address" | "elsRef")
                    || name == "author" && token[name.len()..].trim_start().starts_with('['))
            {
                return true;
            }
            if trust_log {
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

const XDV_CHUNK: u64 = 32 * 1024;

// xdvipdfmx reads its input sequentially on stdin. Request just the
// first page. If the prefix ends too soon the driver will reject it.
fn first_xdv(src: &Path, root: &Path, stop: &AtomicBool) -> Result<Cover> {
    use std::io::{Read, Seek};
    let mut input = tempfile::tempfile()?;
    let mut first = fs::File::open(src)?.take(XDV_CHUNK);
    ensure!(std::io::copy(&mut first, &mut input)? == XDV_CHUNK);
    input.rewind()?;
    let mut cmd = command("xdvipdfmx");
    cmd.current_dir(root).args(["-s", "1", "-o", "-"]);
    #[cfg(windows)]
    super::texlive::font_cache(&mut cmd);
    let raw = super::process::capture(cmd, input.into(), stop, 15, 16 * 1024 * 1024)?;
    ensure!(raw.starts_with(b"%PDF-"));
    let dir = tempdir()?;
    let pdf = dir.path().join("preview.pdf");
    fs::write(&pdf, raw)?;
    Edition::cover(&pdf, stop)
}

// Render a private copy while latexmk checks dependencies. A late cover is
// discarded when the receiver goes away. No cached proof enters the editor.
fn cached_cover(pdf: &Path) -> Option<std::sync::mpsc::Receiver<Cover>> {
    let dir = tempdir().ok()?;
    fs::copy(pdf, dir.path().join("cover.pdf")).ok()?;
    Some(render_cover(
        Arc::new(dir),
        Arc::new(AtomicBool::new(false)),
    ))
}

fn render_cover(dir: Arc<TempDir>, stop: Arc<AtomicBool>) -> std::sync::mpsc::Receiver<Cover> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(page) = Edition::cover(&dir.path().join("cover.pdf"), &stop) {
            let _ = tx.send(page);
        }
    });
    rx
}

#[test]
fn checkpoint_restores_all_auxiliary_files_or_declines_the_tree() -> Result<()> {
    let root = tempdir()?;
    let output = root.path().join("source/.lowerleaf");
    fs::create_dir_all(&output)?;
    fs::write(output.join("main.aux"), "label 1")?;
    fs::write(output.join("main.toc"), "chapter")?;
    let backup = checkpoint(&output)?;
    fs::write(output.join("main.aux"), "partial")?;
    fs::remove_file(output.join("main.toc"))?;
    fs::write(output.join("main.tmp"), "incomplete")?;
    restore(&output, backup)?;
    assert_eq!(fs::read(output.join("main.aux"))?, b"label 1");
    assert_eq!(fs::read(output.join("main.toc"))?, b"chapter");
    assert!(!output.join("main.tmp").exists());
    fs::create_dir(output.join("chapter"))?;
    assert!(checkpoint(&output).is_err());
    fs::remove_dir(output.join("chapter"))?;
    fs::File::create(output.join("main.pdf"))?.set_len(33 * 1024 * 1024)?;
    assert!(checkpoint(&output).is_err());
    Ok(())
}
