//! Native pass scheduling. Earlier passes may supply an indexed preview.
//! Only the converged pass supplies the PDF for export.
use super::{SEARCH_FILES, TEX_FLAGS, check_progress, evidence, jobs::Jobs};
use crate::{
    platform::command,
    project::Inputs,
    typeset::{
        edition::{Auxiliary, PassFiles, auxiliary_state},
        process::Running,
    },
};
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path, process::Command, sync::atomic::AtomicBool};

const MAX_PASSES: usize = 5;

pub(super) enum Event<#[cfg(windows)] 'a> {
    Tick,
    Pass,
    #[cfg(windows)]
    Draft(&'a PassFiles),
    Cover(usize),
    Convert,
}

pub(super) struct Job<'a> {
    pub inputs: &'a Inputs,
    pub main: &'a Path,
    pub pdf: &'a Path,
    pub tex: Command,
    pub converter: Option<Command>,
    pub draft: bool,
    pub cover: bool,
    pub trace: Option<&'a fs::File>,
    pub stop: &'a AtomicBool,
}

fn consumed(name: &Path, files: &str, log: &str) -> bool {
    let target = Path::new(".lowerleaf").join(name);
    files
        .lines()
        .filter_map(|s| s.strip_prefix("INPUT "))
        .any(|input| Path::new(input).ends_with(&target))
        || name.to_str().is_some_and(|s| {
            let file = s.replace('\\', "/");
            log.lines()
                .any(|line| !line.starts_with(r"\openout") && line.contains(&file))
        })
}

fn needs_pass(
    before: &Auxiliary,
    after: &Auxiliary,
    files: &str,
    log: &str,
    unused: impl Fn(&Path, &[u8], &[u8]) -> bool,
) -> bool {
    // Failed opens are absent from .fls. Packages also announce missing
    // inputs in the log, notably on the first pass with a table of contents.
    after.iter().any(|(name, data)| {
        let old = before.get(name);
        old != Some(data)
            && consumed(name, files, log)
            && !old.is_some_and(|old| unused(name, old, data))
    }) || before.keys().any(|name| !after.contains_key(name))
}

fn rerun_requests(log: &str) -> impl Iterator<Item = &str> {
    // A package may describe itself as "Rerun checks for auxiliary files"
    // even when all of its checks have passed.
    log.lines().filter(|line| {
        !line.starts_with("Package: ")
            && (line.contains("Rerun ") || line.contains("rerun ") || line.contains("Rerun."))
    })
}

// The kernel writes the total even for documents that never display it.
// Only its final numeric definition may differ. Chapter labels, list entries
// and everything before that definition must still agree byte for byte.
fn except_total(aux: &[u8]) -> Option<&[u8]> {
    let body = aux.trim_ascii_end();
    let start = body.iter().rposition(|&c| c == b'\n')? + 1;
    let total = body[start..]
        .strip_prefix(br"\gdef \@abspage@last{")?
        .strip_suffix(b"}")?;
    (!total.is_empty() && total.iter().all(u8::is_ascii_digit)).then_some(&body[..start])
}

fn total_only(before: &Auxiliary, after: &Auxiliary, main: &Path) -> bool {
    let aux = Path::new(main.file_name().unwrap_or_default()).with_extension("aux");
    before.len() == after.len()
        && after.iter().all(|(name, data)| {
            before.get(name).is_some_and(|old| {
                old == data
                    || *name == aux
                        && except_total(old).is_some_and(|p| Some(p) == except_total(data))
            })
        })
}

pub(super) struct Start {
    pub child: Running,
    pub round: usize,
    pub signals: tempfile::TempDir,
    pub initial: Auxiliary,
    pub jobs: Jobs,
    #[cfg(windows)]
    pub pdf: Option<super::PdfTrace>,
}

impl Job<'_> {
    pub(super) fn pass(&self, signals: &Path, draft: bool, round: usize) -> Result<Command> {
        let mut cmd = command(self.tex.get_program().to_str().context("TeX 路径")?);
        for (name, value) in self.tex.get_envs() {
            if let Some(value) = value {
                cmd.env(name, value);
            } else {
                cmd.env_remove(name);
            }
        }
        if self.converter.is_some() {
            cmd.arg("-no-pdf");
        }
        if draft {
            cmd.arg("-draftmode");
        }
        if self.cover {
            // Ask the bundled pdfTeX to report silent label tests between shipouts.
            cmd.env("LOWERLEAF_COVER", "1");
        }
        if std::env::var_os("max_print_line").is_none() {
            cmd.arg("-cnf-line=max_print_line=1024");
        }
        if self.trace.is_some() {
            cmd.arg(SEARCH_FILES);
        }
        // Backslashes on TeX's initial input line start control sequences.
        let source = format!("./{}", self.main.to_string_lossy().replace('\\', "/"));
        cmd.current_dir(self.tex.get_current_dir().context("TeX 工作目录")?)
            .args(TEX_FLAGS)
            .args(["-recorder", "-output-directory=.lowerleaf"])
            .arg(source);
        cmd.env(
            "LOWERLEAF_TOTAL_REPORT",
            signals.join(format!("total{round}")),
        );
        let aux = self.pdf.with_extension("aux");
        let name = Path::new(aux.file_name().context("aux")?);
        cmd.env(
            "LOWERLEAF_AUX_FILE",
            format!(".lowerleaf/{}", name.display()),
        );
        if !draft {
            cmd.env(
                "LOWERLEAF_LABEL_REPORT",
                signals.join(format!("labels{round}")),
            );
        }
        if self.bibliography() {
            if round == 0 && !draft && self.own_xml() {
                cmd.env("LOWERLEAF_BIBER_SYNC", signals.join("biber"));
            }
            cmd.env(
                "LOWERLEAF_AUX_REPORT",
                signals.join(format!("definitions{round}")),
            );
        }
        Ok(cmd)
    }

    fn bibliography(&self) -> bool {
        self.inputs
            .texts
            .values()
            .any(|s| s.contains("{biblatex}") || s.contains(r"\addbibresource"))
    }

    fn own_xml(&self) -> bool {
        !self.inputs.reads_file_details()
            && !self.inputs.texts.values().any(|s| s.contains("run.xml"))
    }

    pub(super) fn run(
        mut self,
        start: Option<Start>,
        #[cfg(windows)] staged: &mut Option<super::lead::Staged>,
        mut progress: impl FnMut(Event) -> bool,
    ) -> Result<(u64, PassFiles)> {
        let pdf = self.pdf;
        let aux = pdf.with_extension("aux");
        let aux_name = Path::new(aux.file_name().context("aux")?);
        let first = start.as_ref().map_or(0, |head| head.round);
        let (initial, mut jobs, signals, mut prepared) = if let Some(head) = start {
            (head.initial, head.jobs, head.signals, Some(head.child))
        } else {
            // Match the initial total expected by LaTeX on a fresh run. A
            // different seed can select a different stable pagination.
            if !aux.exists() {
                fs::write(&aux, b"\\relax \n\\gdef \\@abspage@last{1}\n")?;
            }
            (
                auxiliary_state(pdf).context("无法读取辅助文件")?,
                Jobs::read(pdf),
                tempfile::tempdir()?,
                None,
            )
        };
        let mut history = Vec::new();
        let mut peak = 0;
        let mut draft = self.draft;
        let xml = aux_name.with_extension("run.xml");
        let gate = signals.path().join("biber");
        let total_path = |round| signals.path().join(format!("total{round}"));
        let report_path = |round| signals.path().join(format!("definitions{round}"));
        let mut pass = loop {
            let round = first + history.len();
            let total = total_path(round);
            let report = report_path(round);
            ensure!(progress(Event::Tick), "本次排版已被更新的稿件取代");
            let tick = || progress(Event::Tick);
            peak = peak.max(if let Some(child) = prepared.take() {
                child.finish(self.stop, 120, tick)?
            } else {
                check_progress(
                    self.pass(signals.path(), draft, round)?,
                    self.stop,
                    120,
                    self.trace,
                    tick,
                )?
            });
            ensure!(progress(Event::Tick), "本次排版已被更新的稿件取代");
            let mut pass = PassFiles::read(pdf);
            ensure!(!pass.recorder.is_empty(), "缺少 TeX 文件记录");
            let before = history.last().unwrap_or(&initial);
            let mut log = None;
            let mut offer = None;
            #[cfg(windows)]
            let recorder =
                (self.cover && !draft && round == 0 && gate.metadata().is_ok_and(|m| m.len() == 1))
                    .then(|| pass.recorder.clone());
            if self.cover
                && !draft
                && (self.converter.is_some() || pdf.is_file())
                && pass.auxiliary.as_ref() != Some(before)
            {
                offer = if self.converter.is_some() || self.inputs.driver(self.main) == "-lualatex"
                {
                    // The successful first pass can be indexed while
                    // references converge. It has no proof key.
                    Some(usize::MAX)
                } else {
                    let bytes = fs::read(pdf.with_extension("log"))?;
                    let points = self.tex.get_envs().find_map(|(key, value)| {
                        if key == "LOWERLEAF_POINTS" {
                            value.map(Path::new)
                        } else {
                            None
                        }
                    });
                    let limit = evidence::cover(&pass, history.last(), &bytes, points);
                    log = Some(bytes);
                    limit.or_else(|| (round == 0).then_some(usize::MAX))
                };
                self.cover = offer.is_none();
            }
            // Snapshot only when starting an actual auxiliary job or a
            // subsequent TeX pass. A one-pass document needs no extra copy.
            let mut abandoned = false;
            #[cfg(windows)]
            let mut boundary = None;
            let (usage, generated) = jobs.apply(pdf, &mut pass, self.stop, |prepare| {
                if prepared.is_some() {
                    #[cfg(windows)]
                    if boundary.is_some() && progress(Event::Tick) {
                        return true;
                    }
                    if !progress(Event::Pass) {
                        // Let Biber finish for the next revision but stop
                        // expanding the obsolete source right away.
                        prepared = None;
                        abandoned = true;
                    }
                    return true;
                }
                if !progress(offer.take().map_or(Event::Tick, Event::Cover)) {
                    return false;
                }
                // Only a cooperating engine can stop before the first
                // auxiliary read or write. Older engines stay sequential.
                if prepare
                    && round == 0
                    && gate.is_file()
                    && progress(Event::Pass)
                    && let Ok(mut cmd) = self.pass(signals.path(), false, round + 1)
                {
                    #[cfg(windows)]
                    if crate::platform::windows::available_memory()
                        .is_some_and(|free| peak > free / 2)
                    {
                        return true;
                    }
                    cmd.env("LOWERLEAF_BIBER_SYNC", "-");
                    #[cfg(windows)]
                    if let Some(files) = &recorder {
                        boundary =
                            super::lead::Boundary::attach(&self, &mut cmd, signals.path(), files);
                    }
                    prepared = Running::prepare(cmd, self.trace).ok();
                }
                true
            })?;
            peak = peak.max(usage);
            // Even a cold build with no rollback copy can hand off here.
            // Preserve completed tool requests for the next revision.
            if !draft && !progress(Event::Pass) {
                #[cfg(windows)]
                if let Some(boundary) = boundary
                    && progress(Event::Tick)
                    && let Some(child) = prepared.take()
                {
                    *staged = Some(super::lead::Staged {
                        start: Start {
                            child,
                            round: round + 1,
                            initial: pass.auxiliary.take().context("辅助文件")?,
                            jobs,
                            signals,
                            pdf: None,
                        },
                        boundary,
                        pass,
                    });
                    anyhow::bail!("本次排版已被更新的稿件取代");
                }
                if abandoned || prepared.take().is_some() {
                    fs::write(pdf.with_extension("fls"), &pass.recorder)?;
                }
                jobs.finish(pdf, &mut pass)?;
                anyhow::bail!("本次排版已被更新的稿件取代");
            }
            let next = pass.auxiliary.as_ref().context("辅助文件")?;
            let repeat = if generated {
                true
            } else if next == before {
                false
            } else {
                let bytes = match log {
                    Some(data) => data,
                    None => fs::read(pdf.with_extension("log"))?,
                };
                let text = String::from_utf8_lossy(&bytes);
                let mut requests = rerun_requests(&text);
                let warning = requests.next();
                let only_total =
                    warning.is_none() && total.is_file() && total_only(before, next, self.main);
                let only_unused_labels = !draft
                    && warning == Some(crate::typeset::log::LABEL_RERUN)
                    && requests.next().is_none()
                    && !self.inputs.reads_file_details()
                    && evidence::unused_label_pages(
                        before,
                        next,
                        aux_name,
                        &pass.recorder,
                        self.inputs.driver(self.main) == "-lualatex",
                        &signals.path().join(format!("labels{round}")),
                    );
                if only_total || only_unused_labels {
                    false
                } else {
                    warning.is_some()
                        || needs_pass(before, next, &pass.recorder, &text, |name, old, new| {
                            (name == aux_name && evidence::unused_definitions(old, new, &report))
                                || (name == xml
                                    && self.bibliography()
                                    && self.own_xml()
                                    && evidence::completed_request(old, new, name, &pass.recorder))
                        })
                }
            };
            if !repeat && !draft {
                break pass;
            }
            // Without a tool to wait for, leave XDV conversion to the
            // final pass. The prefix reader can still show simple books.
            if let Some(limit) = offer
                && self.converter.is_none()
            {
                ensure!(progress(Event::Cover(limit)), "本次排版已被更新的稿件取代");
            }
            ensure!(
                !repeat || (next != &initial && !history.contains(next)),
                "交叉引用或分页在多个状态之间循环"
            );
            ensure!(
                history.len() + 1 < MAX_PASSES,
                "排版 {MAX_PASSES} 遍后辅助文件仍未收敛"
            );
            if draft && !generated {
                draft = false;
                jobs.finish(pdf, &mut pass)?;
                #[cfg(windows)]
                ensure!(progress(Event::Draft(&pass)), "本次排版已被更新的稿件取代");
            }
            history.push(pass.auxiliary.take().unwrap());
        };
        if let Some(mut converter) = self.converter {
            super::require_recorded_output(&pdf.with_extension("xdv"), &pass.recorder)?;
            ensure!(progress(Event::Convert), "本次排版已被更新的稿件取代");
            let target = Path::new(".lowerleaf").join(pdf.file_name().context("PDF")?);
            converter
                .args(["-E", "-o"])
                .arg(&target)
                .arg(target.with_extension("xdv"));
            peak = peak.max(check_progress(converter, self.stop, 120, None, || {
                progress(Event::Tick)
            })?);
        } else {
            super::require_recorded_output(pdf, &pass.recorder)?;
        }
        jobs.finish(pdf, &mut pass)?;
        Ok((peak, pass))
    }
}
