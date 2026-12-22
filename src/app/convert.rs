use crate::i18n::{self, Text};
use crate::{editor::Editor, platform::command, project::Inputs};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{path::Path, sync::mpsc, thread};

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Word,
    Odt,
    Markdown,
    Html,
    Epub,
}
impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Word => "docx",
            Self::Odt => "odt",
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Epub => "epub",
        }
    }
    fn writer(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Html => "html5",
            Self::Epub => "epub3",
            f => f.extension(),
        }
    }
}

pub struct Convert {
    task: mpsc::Receiver<Result<String>>,
}
impl Convert {
    pub fn start(ctx: &egui::Context, e: &mut Editor, format: Format) -> Result<Option<Self>> {
        let ext = format.extension();
        let mut picker = rfd::FileDialog::new()
            .set_title(if e.reviewing {
                Text::ConvertAcceptedTitle.get()
            } else {
                Text::ConvertTitle.get()
            })
            .set_file_name(
                e.main
                    .with_extension(ext)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
            )
            .add_filter(ext, &[ext]);
        if e.untitled.is_none() {
            picker = picker.set_directory(&e.root);
        }
        let Some(dest) = picker.save_file() else {
            return Ok(None);
        };
        ensure!(
            dest.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case(ext)),
            i18n::choose_extension(ext)
        );
        e.flush()?;
        let root = e.root.clone();
        let main = e.main.clone();
        let (tx, task) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(run(&root, &main, &dest, format));
            ctx.request_repaint();
        });
        Ok(Some(Self { task }))
    }
    pub fn show(&self, ctx: &egui::Context, e: &mut Editor) -> Result<bool> {
        match self.task.try_recv() {
            Ok(result) => {
                e.status = result?;
                Ok(true)
            }
            Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!(Text::ConversionStopped.get()),
            Err(mpsc::TryRecvError::Empty) => {
                crate::app::dialogs::dialog(ctx, "convert").show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(Text::Exporting.get());
                    });
                });
                Ok(false)
            }
        }
    }
}
fn run(root: &Path, main: &Path, dest: &Path, format: Format) -> Result<String> {
    let inputs = Inputs::read(root, main)?;
    let stage = tempfile::tempdir()?;
    inputs.mirror(root, stage.path(), None)?;
    ensure!(Inputs::read(root, main)? == inputs, Text::RetryExport.get());
    let mut tmp = tempfile::Builder::new()
        .suffix(&format!(".{}", format.extension()))
        .tempfile_in(dest.parent().context(Text::OutputMissing.get())?)?;
    let mut cmd = command("pandoc");
    cmd.current_dir(stage.path()).args([
        "--from=latex",
        "--to",
        format.writer(),
        "--standalone",
        "--citeproc",
    ]);
    if format == Format::Html {
        cmd.arg("--embed-resources");
    }
    let out = cmd
        .arg("--output")
        .arg(tmp.path())
        .arg("--")
        .arg(main)
        .output()
        .context(Text::PandocMissing.get())?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    tmp.as_file_mut().sync_all()?;
    tmp.persist(dest)?;
    let warning = String::from_utf8_lossy(&out.stderr);
    Ok(i18n::export_done(
        dest.display(),
        warning
            .lines()
            .next()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default(),
    ))
}
