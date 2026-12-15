//! Disposable native preview. Keep the original line count and stop at
//! the start of the body. Never promote this PDF or its output files.
mod offpage;
use super::*;
use anyhow::ensure;
use std::{
    io::PipeWriter,
    sync::{Weak, atomic::Ordering},
    time::Duration,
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
            && let Some(((w, h), _)) = offpage::header(&root.join(path))
        {
            pixels += u64::from(w) * u64::from(h);
            if pixels >= 25_000_000 {
                return true;
            }
        }
    }
    false
}

// Restrict geometry-only processing to inputs from a successful native run.
pub(super) fn recorded_png(data: &str, driver: &str, inputs: &Inputs) -> Vec<PathBuf> {
    let png = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
    if driver != "-pdf" || !inputs.paths().any(|p| png(p)) {
        return Vec::new();
    }
    let mut result = Vec::new();
    for name in data.lines().filter_map(|s| s.strip_prefix("INPUT ")) {
        let p = Path::new(name.strip_prefix("./").unwrap_or(name));
        if png(p) && inputs.has_asset(p) && !result.iter().any(|f| f == p) {
            result.push(p.to_owned());
        }
    }
    result
}

struct Ready {
    source: PathBuf,
    resume: PipeWriter,
    done: mpsc::Receiver<Result<(TempDir, PathBuf)>>,
}

pub(crate) struct Warm {
    doc: Weak<Edition>,
    prefix: usize,
    ready: Mutex<Option<mpsc::Receiver<Ready>>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Warm {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn prefix(text: &str) -> Option<usize> {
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

impl Warm {
    pub(crate) fn start(doc: &Arc<Edition>, root: &Path, main: &Path) -> Option<Arc<Self>> {
        let text = doc.inputs.texts.get(main)?;
        if doc.reads_file_details
            || doc.auxiliary.is_none()
            || doc.pages.len() > 128
            || main.components().count() != 1
            || text.len() > 1024 * 1024
            || doc.inputs.texts.len() > 128
            || doc.inputs.paths().count() > 512
            || doc.inputs.paths().try_fold(0_u64, |total, p| {
                total.checked_add(
                    doc.inputs
                        .asset_size(p)
                        .unwrap_or_else(|| doc.inputs.texts[p].len() as u64),
                )
            })? > 24 * 1024 * 1024
        {
            return None;
        }
        let prefix = prefix(text)?;
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let warm = Self {
            doc: Arc::downgrade(doc),
            prefix,
            ready: Mutex::new(Some(rx)),
            cancel: cancel.clone(),
        };
        let (root, main, doc) = (root.to_owned(), main.to_owned(), doc.clone());
        thread::spawn(move || {
            let result = prepare(&doc, &root, &main, prefix, &cancel, tx);
            #[cfg(test)]
            if let Err(ref e) = result {
                eprintln!("standby: {e:#}");
            }
            drop(result);
        });
        Some(Arc::new(warm))
    }
    pub(crate) fn accepts(
        &self,
        doc: &Arc<Edition>,
        before: &str,
        after: &str,
        main: bool,
    ) -> bool {
        let cut = if main { self.prefix } else { 0 };
        if !self.doc.ptr_eq(&Arc::downgrade(doc))
            || after.len() > 1024 * 1024
            || !after.starts_with(&before[..cut])
        {
            return false;
        }
        let (old, new) = mapping::changed_bytes(before, after);
        // This runs the actual engine. Commands and changes of font or math
        // structure do not have to satisfy the glyph substitution rules.
        old.len().max(new.len()) <= 4096 && old.start >= cut
    }
    pub(crate) fn render(
        &self,
        doc: &Edition,
        file: &Path,
        text: &str,
        page: usize,
        stop: &AtomicBool,
    ) -> Result<ColorImage> {
        ensure!(!stop.load(Ordering::Relaxed));
        ensure!(!Inputs::text_reads_file_details(text), "source metadata");
        let rx = self
            .ready
            .lock()
            .ok()
            .and_then(|mut r| r.take())
            .context("already spent")?;
        let mut ready = rx.recv()?;
        if stop.load(Ordering::Relaxed) {
            self.cancel.store(true, Ordering::Relaxed);
            anyhow::bail!("superseded");
        }
        let main = Path::new(ready.source.file_name().context("main")?);
        let before = &doc.inputs.texts[file];
        let body = if file == main {
            text
        } else {
            let target = ready.source.parent().context("project")?.join(file);
            ensure!(
                fs::read(&target)? == before.as_bytes(),
                "early source write"
            );
            fs::write(target, text)?;
            doc.inputs.texts[main].as_str()
        };
        let figures = offpage::substitute(
            doc,
            ready.source.parent().context("project")?,
            text,
            page,
            stop,
        )?;
        let name = main.with_extension("aux");
        let key = name.to_str().context("aux")?;
        let mut expected = doc.auxiliary.as_ref().context("state")?.clone();
        let mut changed_labels = false;
        if let Some(bytes) = expected.get_mut(key)
            && let Some(next) = caption_aux(before, text, bytes)
        {
            let target = ready.source.with_file_name(".lowerleaf").join(name);
            ensure!(fs::read(&target)? == *bytes, "early auxiliary write");
            fs::write(target, &next)?;
            *bytes = next;
            changed_labels = true;
        }
        fs::OpenOptions::new()
            .append(true)
            .open(&ready.source)?
            .write_all(&body.as_bytes()[self.prefix..])?;
        ready.resume.write_all(b"\n")?;
        drop(ready.resume);
        let (dir, pdf) = loop {
            if stop.load(Ordering::Relaxed) {
                self.cancel.store(true, Ordering::Relaxed);
                anyhow::bail!("superseded");
            }
            match ready.done.recv_timeout(Duration::from_millis(30)) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                result => break result??,
            }
        };
        // The main file is temporarily split. A second open could expose
        // our marker or a truncated body to a macro that inspects the source.
        let recorder = fs::read_to_string(pdf.with_extension("fls"))?;
        let mut resumed = false;
        let mut opened = false;
        let mut read = file == main;
        for entry in recorder.lines().filter_map(|s| s.strip_prefix("INPUT ")) {
            let p = Path::new(entry);
            let Some(name) = p.file_name() else { continue };
            if name == MARK {
                ensure!(!resumed, "marker read");
                resumed = true;
            } else if !figures.is_empty()
                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"))
            {
                ensure!(resumed, "early image read");
            } else if name.eq_ignore_ascii_case(main.as_os_str()) {
                ensure!(!opened && !resumed, "main source reread");
                opened = true;
            } else if file != main && name.eq_ignore_ascii_case(file.file_name().unwrap()) {
                // A package can load a chapter before the body via a macro.
                ensure!(resumed, "early source read");
                read |= p.ends_with(file);
            } else if changed_labels
                && p.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("aux"))
            {
                ensure!(resumed, "early auxiliary read");
            }
        }
        ensure!(opened && resumed && read, "missing source read");
        let first = auxiliary_state(&pdf).context("unavailable state")?;
        if first != expected {
            ensure!(layout_change(&expected, &first), "needs external tools");
            ensure!(!stop.load(Ordering::Relaxed), "superseded");
            // Consume the new references in their actual order. The first pass
            // can have the right labels but still show their previous values.
            let work = dir.path();
            fs::write(&ready.source, body)?;
            fs::remove_file(work.join(MARK))?;
            fs::remove_file(&pdf)?;
            #[cfg(test)]
            eprintln!("standby: confirming references");
            let cmd = engine(doc.driver, work, main)?;
            capture(cmd, std::process::Stdio::null(), stop, 90, 1024 * 1024)?;
            ensure!(
                auxiliary_state(&pdf).as_ref() == Some(&first),
                "still changing"
            );
        }
        // A legacy TeX font can put non-UTF-8 bytes in the warning text.
        // The diagnostics checked below are all ASCII.
        let bytes = fs::read(pdf.with_extension("log"))?;
        let log = String::from_utf8_lossy(&bytes);
        ensure!(
            ![
                "Missing character:",
                "Rerun to get",
                "Please (re)run",
                "Label(s) may have changed"
            ]
            .iter()
            .any(|s| log.contains(s)),
            "unsettled"
        );
        offpage::verify(&pdf, page, &figures)?;
        Edition::raster_pdf(&pdf, page, stop)
    }
}

// A new pass can resolve numbering or a list, but not rebuild an index
// or bibliography. Keep citation and inclusion records in order.
fn layout_change(previous: &Auxiliary, next: &Auxiliary) -> bool {
    fn other(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
        bytes.split(|&c| c == b'\n').filter(|line| {
            !line.starts_with(br"\newlabel{")
                && !line.starts_with(br"\@writefile{")
                && !line.starts_with(br"\gdef \@abspage@last{")
        })
    }
    previous.keys().eq(next.keys())
        && previous.iter().all(|(name, before)| {
            let after = &next[name];
            before == after
                || match Path::new(name).extension().and_then(|s| s.to_str()) {
                    Some("aux") => other(before).eq(other(after)),
                    Some("lof" | "lot" | "toc" | "out") => true,
                    _ => false,
                }
        })
}

// A changed caption that actually occurs in the auxiliary records normally
// needs another pass. Only use this as a scheduling hint for the full build.
#[cfg(windows)]
pub(in crate::typeset) fn caption_pass(doc: &Edition, inputs: &Inputs, main: &Path) -> bool {
    if doc.recorded_png.is_empty()
        || doc.reads_file_details
        || main.components().count() != 1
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
        .and_then(|files| files.get(key.to_str()?))
        .is_some_and(|aux| caption_aux(&doc.inputs.texts[main], &inputs.texts[main], aux).is_some())
}

// A caption can be repeated in the list-of-figures entry and in the title
// field of a label. Predict only the literal text. Page numbers, links and
// every other byte must still be reproduced by the real engine.
fn caption_aux(before: &str, after: &str, previous: &[u8]) -> Option<Vec<u8>> {
    let (change, _) = mapping::changed_bytes(before, after);
    let command = r"\caption{";
    let start = before[..change.start].rfind(command)? + command.len();
    let (a, end) = before[start..].split_once('}')?;
    let (b, rest) = after.get(start..)?.split_once('}')?;
    if end != rest
        || a == b
        || a.len() < 8
        || a.len() > 1024
        || b.len() < 8
        || b.len() > 1024
        || !a
            .bytes()
            .chain(b.bytes())
            .all(|c| c.is_ascii_alphanumeric() || b" .,;:?!'()-".contains(&c))
        || a.ends_with('.') != b.ends_with('.')
    {
        return None;
    }
    let (old, new) = (
        a.strip_suffix('.').unwrap_or(a),
        b.strip_suffix('.').unwrap_or(b),
    );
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

const MARK: &str = "lowerleaf-body.tmp";

fn prepare(
    doc: &Edition,
    root: &Path,
    main: &Path,
    prefix: usize,
    stop: &AtomicBool,
    tx: mpsc::Sender<Ready>,
) -> Result<()> {
    let folder = tempdir()?;
    let work = folder.path();
    let out = work.join(".lowerleaf");
    fs::create_dir(&out)?;
    for (file, data) in doc.auxiliary.as_ref().context("auxiliary")? {
        fs::write(out.join(file), data)?;
    }
    ensure!(!stop.load(Ordering::Relaxed));
    doc.inputs.mirror(root, work, None)?;
    for name in &doc.recorded_png {
        ensure!(doc.inputs.asset_current(name, root)?, "figure changed");
    }
    let mut left = 24 * 1024 * 1024u64;
    for (name, cache) in &doc.converted {
        let file = cache.path().join("figure.pdf");
        left = left
            .checked_sub(file.metadata()?.len())
            .context("large figures")?;
        fs::copy(file, work.join(name))?;
    }
    let source = work.join(main);
    let pdf = out.join(main).with_extension("pdf");
    let before = &doc.inputs.texts[main];
    let header = &before[..prefix];
    let start = header[..prefix - 1].rfind('\n').map_or(0, |i| i + 1);
    let mut f = fs::File::create(&source)?;
    f.write_all(&header.as_bytes()[..start])?;
    // Pause before LaTeX reads the label table, on the original source line.
    fs::File::create_new(work.join(MARK))?.write_all(b"\\endinput\n")?;
    write!(
        f,
        r"\begingroup\csname @@input\endcsname ./{MARK} \read-1 to\LLWaitInput\endgroup"
    )?;
    f.write_all(&header.as_bytes()[start..])?;
    drop(f);
    ensure!(!stop.load(Ordering::Relaxed));
    let (input, resume) = std::io::pipe()?;
    let (done, rx) = mpsc::channel();
    tx.send(Ready {
        source,
        resume,
        done: rx,
    })
    .map_err(|_| anyhow::anyhow!("released"))?;
    let cmd = engine(doc.driver, work, main)?;
    let proof = capture(cmd, input.into(), stop, 90, 1024 * 1024).map(|_| (folder, pdf));
    let _ = done.send(proof);
    Ok(())
}

fn engine(driver: &str, work: &Path, main: &Path) -> Result<std::process::Command> {
    let program = match driver {
        "-pdf" => "pdflatex",
        "-xelatex" => "xelatex",
        _ => "lualatex",
    };
    let mut cmd = command(program);
    #[cfg(windows)]
    if program == "xelatex" {
        crate::typeset::texlive::font_cache(&mut cmd);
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
        .arg(format!("./{}", main.to_str().context("file name")?));
    Ok(cmd)
}
