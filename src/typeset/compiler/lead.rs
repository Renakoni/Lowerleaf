//! Let the first native pass consume an unchanged prefix during reading and typing.
//! The engine stops at a line boundary and drops its buffered read-ahead.
use super::{
    Checkpoint, Compiler, Output, PdfTrace, checkpoint, checkpoint_in,
    jobs::Jobs,
    passes::{Job, Start},
    restore,
};
use crate::{
    platform::windows::file_identity,
    project::{Inputs, tex_environment},
    typeset::{Edition, edition::PassFiles, process::Running, texlive},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

// The GUI may close while the native reader is parked. Only that state
// still has the exact source mirror of the previous successful build.
// A claimed pass clears the marker before changing any source file.
pub(super) fn recover(cache: &Path, output: &Path) -> Result<()> {
    let parked = cache.join("prefix");
    let building = cache.join("building");
    if fs::read(&building).is_ok_and(|b| b == b"prefix") {
        let saved = parked.join("saved");
        if saved.exists() {
            ensure!(saved.canonicalize()? == saved);
            let mirror = output.parent().context("workspace")?;
            ensure!(mirror.canonicalize()? == mirror);
            if output.exists() {
                restore(output, &parked)?;
            } else {
                fs::rename(saved, output)?;
            }
        }
        if output.is_dir() {
            fs::remove_file(&building)?;
        }
    }
    if parked.is_dir() {
        ensure!(parked.canonicalize()? == parked);
        fs::remove_dir_all(parked)?;
    }
    Ok(())
}

// The first editable proof may arrive while Biber and the next preamble
// are already running. Neither the edited file nor its line is known yet.
pub(super) struct Boundary {
    end: usize,
    environment: [u8; 32],
    started: Instant,
}

impl Boundary {
    pub(super) fn attach(
        job: &Job<'_>,
        cmd: &mut std::process::Command,
        dir: &Path,
        files: &str,
    ) -> Option<Self> {
        if job.inputs.reads_file_details() {
            return None;
        }
        let text = job.inputs.texts.get(job.main)?;
        let before = text.split_once(r"\begin{document}")?.0;
        let end = before.rfind('\n')? + 1;
        let lines = before[..end].lines().count();
        let [vol, hi, lo] = file_identity(&cmd.get_current_dir()?.join(job.main))?;
        let environment = tex_environment(job.inputs, job.pdf, files).ok()?;
        cmd.env("LOWERLEAF_PREFIX", format!("{lines} {vol} {hi} {lo}"))
            .env("LOWERLEAF_SEEN", dir.join("seen"))
            .env("LOWERLEAF_RESUME", dir.join("ready"));
        Some(Self {
            end,
            environment,
            started: Instant::now(),
        })
    }
}

pub(super) struct Staged {
    pub start: Start,
    pub boundary: Boundary,
    pub pass: PassFiles,
}

impl Staged {
    fn edit<'a>(&self, old: &Inputs, next: &'a Inputs, main: &Path) -> Option<(&'a Path, usize)> {
        let (file, text) = next
            .texts
            .iter()
            .find(|(p, s)| old.texts.get(*p) != Some(*s))?;
        if !old.matches_edit(next, file, text)
            || old.driver(main) != next.driver(main)
            || Inputs::text_reads_file_details(text)
        {
            return None;
        }
        if file != main {
            return Some((file, 0));
        }
        let prefix = old.texts.get(main)?.get(..self.boundary.end)?;
        let crlf = next.driver(main) == "-xelatex" && prefix.ends_with("\r\n");
        text.starts_with(prefix)
            .then_some((file, prefix.len() - usize::from(crlf)))
    }

    fn unread(&self, mirror: &Path, main: &Path, file: &Path) -> Option<()> {
        // Compare actual file identities. A relative alias in \input can
        // refer to a chapter under a different name in the recorder.
        let seen = fs::read(self.start.signals.path().join("seen")).ok()?;
        let reads = |path: &Path| {
            let id = file_identity(&mirror.join(path))?.map(u32::to_le_bytes);
            Some(
                seen.chunks_exact(12)
                    .filter(|b| *b == id.as_flattened())
                    .count(),
            )
        };
        (seen.len().is_multiple_of(12) && reads(main)? == 1 && (file == main || reads(file)? == 0))
            .then_some(())
    }
}

pub(super) struct Lead {
    first: Start,
    backup: Checkpoint,
    file: PathBuf,
    end: usize,
    pauses: usize,
    started: Instant,
}

impl Start {
    fn wait(
        &mut self,
        pauses: usize,
        started: Instant,
        active: &impl Fn() -> bool,
    ) -> Result<Option<i64>> {
        let path = self.signals.path().join("ready");
        // Each forward request appends an offset. Ignore earlier replies.
        loop {
            ensure!(active(), "本次排版已被更新的稿件取代");
            if let Ok(data) = fs::read(&path)
                && let Some(bytes) = data.get((pauses - 1) * 8..).and_then(|b| b.try_into().ok())
            {
                return Ok(Some(i64::from_le_bytes(bytes)));
            }
            if !self.child.active() || started.elapsed() >= Duration::from_secs(120) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    }
}

impl Lead {
    fn compatible(&self, main: &Path, next: &Inputs, doc: &Edition) -> Option<usize> {
        let previous = &doc.inputs;
        let original = previous.texts.get(&self.file)?;
        let text = next.texts.get(&self.file)?;
        if text == original
            || !text.starts_with(&original[..self.end])
            || !previous.matches_edit(next, &self.file, text)
            || next.driver(main) != doc.driver
            || Inputs::text_reads_file_details(text)
        {
            return None;
        }
        // XeTeX consumes the LF of a CRLF on the next line.
        let crlf = doc.driver == "-xelatex" && original[..self.end].ends_with("\r\n");
        Some(self.end - usize::from(crlf))
    }

    fn environment(&self, pdf: &Path, doc: &Edition) -> Option<()> {
        let saved = self
            .backup
            .dir
            .path()
            .join("saved")
            .join(pdf.file_name()?)
            .with_extension("fls");
        let recorder = fs::read_to_string(saved).ok()?;
        (tex_environment(&doc.inputs, pdf, &recorder).ok()? == doc.shared?).then_some(())
    }
}

impl Compiler {
    pub(in crate::typeset) fn prefix_cost(&self) -> Duration {
        self.lead
            .as_ref()
            .and_then(|p| p.first.child.cpu_time())
            .unwrap_or_default()
    }

    pub(in crate::typeset) fn begin_prefix(
        &mut self,
        doc: &Edition,
        main: &Path,
        file: PathBuf,
        end: usize,
        stop: &AtomicBool,
    ) -> Result<()> {
        ensure!(self.pending.is_none() && self.state != Output::Unchecked);
        let prior = self.previous.as_ref().context("source")?;
        let original = doc.inputs.texts.get(&file).context("source")?;
        ensure!(end == 0 || original.get(..end).is_some_and(|s| s.ends_with('\n')));
        if self.state == Output::Restored {
            // Output is back at the displayed edition but the mirror can
            // contain a later autosave. Never read beyond their common lines.
            let text = prior.texts.get(&file).context("source")?;
            ensure!(
                self.checkpoint_inputs.ptr_eq(&Arc::downgrade(&doc.inputs))
                    && text.starts_with(&original[..end])
                    && doc.inputs.matches_edit(prior, &file, text)
                    && !Inputs::text_reads_file_details(text)
            );
        } else {
            ensure!(Arc::ptr_eq(prior, &doc.inputs));
        }
        ensure!(
            !doc.reads_file_details
                && doc.shared.is_some()
                && texlive::can_pause_chapter(doc.driver)
        );
        ensure!(doc.driver != "-pdf" || !self.native_pdf);
        let lines = original.as_bytes()[..end]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        if let Some(lead) = &mut self.lead
            && lead.file == file
            && lead.end <= end
            && lead.first.child.active()
        {
            if lead.end == end {
                return Ok(());
            }
            lead.first.child.advance(lines)?;
            lead.end = end;
            lead.pauses += 1;
            lead.started = Instant::now();
            return Ok(());
        }
        self.cancel_prefix()?;
        ensure!(self.state != Output::Unchecked);
        let [vol, hi, lo] = file_identity(&self.mirror.join(&file)).context("source")?;
        let pdf = self.artifact(main, "pdf");
        let images = doc.driver == "-pdf" && super::has_png(&doc.inputs);
        let mut tex = self.tex_command(doc.driver, images);
        let trace = if doc.driver == "-pdf" {
            let trace = PdfTrace::new(images).context("file trace")?;
            trace.attach(
                &mut tex,
                texlive::pdftex().context("pdfTeX")?,
                &mut self.groups,
                Some(doc),
            );
            Some(trace)
        } else {
            None
        };
        let job = Job {
            inputs: &doc.inputs,
            main,
            pdf: &pdf,
            tex,
            converter: (doc.driver == "-xelatex").then(texlive::xdv_preview),
            draft: false,
            cover: false,
            trace: trace.as_ref().map(|t| t.search.as_file()),
            stop,
        };
        let signals = tempfile::tempdir()?;
        let mut cmd = job.pass(signals.path(), false, 0)?;
        cmd.env("LOWERLEAF_PREFIX", format!("{lines} {vol} {hi} {lo}"))
            .env("LOWERLEAF_RESUME", signals.path().join("ready"));
        let initial = doc.auxiliary.clone().context("auxiliary files")?;
        let jobs = Jobs::read(&pdf);
        let building = self.mirror.with_file_name("building");
        let share_pdf = trace.as_ref().map(|_| pdf.as_path());
        let backup = if self._lease.is_some() {
            let dir = tempfile::Builder::new()
                .prefix("prefix")
                .rand_bytes(0)
                .tempdir_in(self.mirror.parent().context("workspace")?)?;
            let backup = checkpoint_in(&self.output, dir, share_pdf)?;
            if self.state == Output::Complete {
                fs::write(&building, b"prefix")?;
            }
            backup
        } else {
            checkpoint(&self.output, share_pdf)?
        };
        backup.attach(&mut cmd, &pdf, &self.output)?;
        let child = Running::prepare(cmd, job.trace).inspect_err(|_| {
            if self._lease.is_some() && self.state == Output::Complete {
                let _ = fs::remove_file(&building);
            }
        })?;
        self.lead = Some(Lead {
            first: Start {
                child,
                round: 0,
                signals,
                initial,
                jobs,
                pdf: trace,
            },
            backup,
            file,
            end,
            pauses: 1,
            started: Instant::now(),
        });
        Ok(())
    }

    pub(in crate::typeset) fn cancel_prefix(&mut self) -> Result<()> {
        if let Some(lead) = self.lead.take() {
            drop(lead.first);
            drop(lead.backup.pdf);
            if restore(&self.output, &lead.backup.dir).is_err() {
                *self = Self::new()?;
                return Ok(());
            }
            if self._lease.is_some() && self.state == Output::Complete {
                fs::remove_file(self.mirror.with_file_name("building"))?;
            }
        }
        Ok(())
    }

    pub(super) fn claim(
        &mut self,
        main: &Path,
        inputs: &Inputs,
        previous: Option<&Edition>,
        stop: &AtomicBool,
        current: &impl Fn() -> bool,
    ) -> Result<Option<Start>> {
        let pdf = self.artifact(main, "pdf");
        let active = || !stop.load(std::sync::atomic::Ordering::Relaxed) && current();
        if let Some(stage) = &mut self.staged {
            let ready = if let Some(old) = self.previous.as_deref()
                && let Some((file, expected)) = stage.edit(old, inputs, main)
                && let Some(offset) = stage.start.wait(1, stage.boundary.started, &active)?
            {
                offset >= -1
                    && (file != main || offset == expected as i64)
                    && stage.unread(&self.mirror, main, file).is_some()
                    && tex_environment(old, &pdf, &stage.pass.recorder).ok()
                        == Some(stage.boundary.environment)
            } else {
                false
            };
            ensure!(active(), "本次排版已被更新的稿件取代");
            let mut stage = self.staged.take().unwrap();
            if ready {
                #[cfg(test)]
                eprintln!("Lowerleaf resumed preamble after Biber");
                return Ok(Some(stage.start));
            }
            drop(stage.start.child);
            fs::write(pdf.with_extension("fls"), &stage.pass.recorder)?;
            stage.start.jobs.finish(&pdf, &mut stage.pass)?;
            return Ok(None);
        }
        if let Some(lead) = self.lead.as_mut()
            && let Some(doc) = previous
            && let Some(offset) = lead.compatible(main, inputs, doc)
        {
            // Until the reader reaches the edit, a newer keystroke can keep
            // using this same process. The mirror has not been changed yet.
            let ready = lead.first.wait(lead.pauses, lead.started, &active)? == Some(offset as i64);
            if ready && lead.environment(&pdf, doc).is_some() {
                // Reading the previous recorder can span another key.
                // Keep the parked engine until the mirror really changes.
                ensure!(active(), "本次排版已被更新的稿件取代");
                let lead = self.lead.take().unwrap();
                self.pending = Some(lead.backup);
                #[cfg(test)]
                eprintln!("prefix resumed {:?}", lead.started.elapsed());
                return Ok(Some(lead.first));
            }
        }
        self.cancel_prefix()?;
        Ok(None)
    }
}

#[test]
fn a_parked_pass_can_close_during_either_directory_move() -> Result<()> {
    for phase in 0..=3 {
        let dir = tempfile::tempdir()?;
        let cache = dir.path().canonicalize()?;
        let output = cache.join("source/.lowerleaf");
        let parked = cache.join("prefix");
        fs::create_dir_all(&output)?;
        fs::create_dir_all(parked.join("saved"))?;
        fs::write(parked.join("saved/main.aux"), "good")?;
        fs::write(output.join("main.aux"), "partial")?;
        let building = cache.join("building");
        fs::write(&building, if phase == 3 { "" } else { "prefix" })?;
        if matches!(phase, 1 | 2) {
            fs::rename(&output, parked.join("partial"))?;
        }
        if phase == 2 {
            fs::rename(parked.join("saved"), &output)?;
        }
        recover(&cache, &output)?;
        assert_eq!(building.exists(), phase == 3);
        assert!(!parked.exists());
        assert_eq!(
            fs::read_to_string(output.join("main.aux"))?,
            if phase == 3 { "partial" } else { "good" }
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires the bundled engine and TeX Live with Biber"]
fn biber_handoff_keeps_only_unread_text() -> Result<()> {
    let stop = AtomicBool::new(false);
    let source = tempfile::tempdir()?;
    let root = source.path();
    let main = Path::new("main.tex");
    let intro = Path::new("intro.tex");
    let body = Path::new("body.tex");
    let text = "% !TeX program = pdflatex\r\n\\documentclass{article}\r\n\\usepackage[backend=biber]{biblatex}\r\n\\addbibresource{refs.bib}\r\n\\input{intro}\r\n\\begin{document}\r\n\\input{body} \\cite{a}\\printbibliography\r\n\\end{document}\r\n";
    fs::write(root.join(main), text)?;
    fs::write(root.join(intro), "\\newcommand\\word{Hello}\n")?;
    fs::write(root.join(body), "\\word{} reader.\n")?;
    fs::write(
        root.join("refs.bib"),
        "@misc{a,title={Old},year={2020}}\n@misc{b,title={New},year={2021}}\n",
    )?;
    let input = || Inputs::read(root, main).map(Arc::new);
    let mut c = Compiler::new()?;
    let bbl = c.artifact(main, "bbl");
    let result = c.compile_with_preview(
        root,
        main,
        input()?,
        &stop,
        Some(super::Preview::Cover(&|_| {})),
        || !bbl.exists(),
    );
    assert!(result.is_err());
    let stage = c.staged.as_mut().context("no preamble")?;
    assert_eq!(
        stage.start.wait(1, stage.boundary.started, &|| true)?,
        Some(stage.boundary.end as i64)
    );
    assert!(stage.unread(&c.mirror, main, intro).is_none());
    assert!(stage.unread(&c.mirror, main, body).is_some());
    let old = c.previous.as_deref().unwrap();
    assert!(stage.edit(old, old, main).is_none());
    fs::write(root.join(main), text.replace("article", "report"))?;
    assert!(stage.edit(old, input()?.as_ref(), main).is_none());
    fs::write(root.join(main), text.replace("cite{a}", "cite{b}"))?;
    let edited = input()?;
    assert!(stage.edit(old, &edited, main).is_some());
    let mut changed = (*edited).clone();
    changed
        .texts
        .get_mut(Path::new("refs.bib"))
        .unwrap()
        .push(' ');
    assert!(stage.edit(old, &changed, main).is_none());
    assert!(c.claim(main, &edited, None, &stop, &|| false).is_err());
    assert!(c.staged.is_some());
    c.compile(root, main, edited, &stop)?;
    let bibliography = fs::read_to_string(bbl)?;
    assert!(bibliography.contains(r"\entry{b}") && !bibliography.contains(r"\entry{a}"));
    Ok(())
}

#[test]
#[ignore = "requires the bundled engines and TeX Live"]
fn resume_only_past_an_unchanged_line() -> Result<()> {
    use super::Preview;
    let stop = AtomicBool::new(false);
    for (engine, driver) in [
        ("pdflatex", "-pdf"),
        ("xelatex", "-xelatex"),
        ("lualatex", "-lualatex"),
    ] {
        ensure!(texlive::can_pause_chapter(driver));
        let source = tempfile::tempdir()?;
        let root = source.path();
        let main = Path::new("main.tex");
        let chapter = Path::new("words.tex");
        let body = "Already read.\r\nOld ending.\\index{Old}\r\n";
        fs::write(
            root.join(main),
            format!(
                "% !TeX program = {engine}\n\\documentclass{{article}}\n\\usepackage{{makeidx}}\\makeindex\n\\begin{{document}}\n\\input{{words}}\n\\printindex\n\\end{{document}}\n"
            ),
        )?;
        let save = |text: &str| -> Result<Arc<Inputs>> {
            fs::write(root.join(chapter), text)?;
            Ok(Arc::new(Inputs::read(root, main)?))
        };
        let mut c = Compiler::new()?;
        let mut doc = c.compile(root, main, save(body)?, &stop)?;
        let prefix = body.find("Old").unwrap();
        // A file can already be buffered to EOF at the first line. The
        // changed suffix must be reread even when it has exactly the same size.
        for text in [
            "Already read.\r\nNew ending.\\index{New}\r\n",
            "Earlier edit.\r\nNew ending.\\index{New}\r\n",
        ] {
            c.begin_prefix(&doc, main, chapter.to_owned(), 0, &stop)?;
            c.begin_prefix(&doc, main, chapter.to_owned(), prefix, &stop)?;
            assert_eq!(c.lead.as_ref().unwrap().pauses, 2);
            let input = save(text)?;
            let valid = c
                .lead
                .as_ref()
                .unwrap()
                .compatible(main, &input, &doc)
                .is_some();
            assert_eq!(valid, text.starts_with("Already"));
            if valid {
                // Another key before the mirror changes need not discard any work.
                assert!(c.claim(main, &input, Some(&doc), &stop, &|| false).is_err());
                c.finish(false)?;
                assert!(c.lead.is_some());
                // A later keystroke can also supersede an already claimed
                // revision. Its source remains in the mirror after rollback.
                c.compile_with_preview(
                    root,
                    main,
                    save(&text.replace("New", "Mid"))?,
                    &stop,
                    Some(Preview::Previous(&doc)),
                    || true,
                )?;
                c.finish(false)?;
                assert!(c.state == Output::Restored);
                save(text)?;
                assert!(
                    c.begin_prefix(&doc, main, chapter.to_owned(), body.len(), &stop)
                        .is_err()
                );
                c.begin_prefix(&doc, main, chapter.to_owned(), prefix, &stop)?;
                assert_eq!(c.lead.as_ref().unwrap().pauses, 1);
            }
            let next = c.compile_with_preview(
                root,
                main,
                input.clone(),
                &stop,
                Some(Preview::Previous(&doc)),
                || true,
            )?;
            c.finish(true)?;
            let fresh = Compiler::new()?.compile(root, main, input, &stop)?;
            assert_eq!(next.raster(0, &stop)?, fresh.raster(0, &stop)?);
            assert_eq!(next.raster(1, &stop)?, fresh.raster(1, &stop)?);
            doc = next;
        }
        let pdf = c.artifact(main, "pdf");
        let bytes = fs::read(&pdf)?;
        let record = fs::read(pdf.with_extension("fls"))?;
        c.begin_prefix(&doc, main, chapter.to_owned(), prefix, &stop)?;
        c.cancel_prefix()?;
        assert!(fs::read(&pdf)? == bytes && fs::read(pdf.with_extension("fls"))? == record);
    }
    Ok(())
}
