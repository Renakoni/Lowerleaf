use super::App;
use crate::i18n::{self, Text};
use crate::{editor::Editor, project::draft};
use anyhow::Result;
#[cfg(windows)]
use anyhow::{Context, ensure};
use eframe::egui::Context as Gui;

impl App {
    pub(super) fn save_page_image(&mut self) -> Result<()> {
        let e = self.editor.as_ref().unwrap();
        let name = format!(
            "{}-p{}.png",
            e.main.file_stem().unwrap_or_default().to_string_lossy(),
            e.page + 1
        );
        if let Some(path) = rfd::FileDialog::new()
            .set_file_name(name)
            .add_filter("PNG", &["png"])
            .save_file()
        {
            e.export_page_png(&path)?;
            self.message = Some(i18n::page_exported(e.page + 1, path.display()));
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn print_document(&mut self, ctx: &Gui) -> Result<()> {
        let e = self.editor.as_ref().unwrap();
        let proof = if e.reviewing {
            None
        } else {
            let doc = e.edition.clone().context(Text::WaitForCompilation.get())?;
            ensure!(
                !doc.provisional && e.current_inputs()? == *doc.inputs,
                Text::ProjectChanged.get()
            );
            Some(doc)
        };
        let root = e.root.clone();
        let main = e.main.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.pdf_task = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = (|| {
                let stage;
                let pdf = if let Some(doc) = &proof {
                    doc.pdf.clone()
                } else {
                    stage = tempfile::tempdir()?;
                    let pdf = stage.path().join("manuscript.pdf");
                    Editor::export_accepted(&root, &main, &pdf)?;
                    pdf
                };
                let out = crate::platform::command("pdftocairo")
                    .arg("-printdlg")
                    .arg(pdf)
                    .output()
                    .context(Text::NoPrintTool.get())?;
                ensure!(
                    out.status.success(),
                    i18n::print_failed(String::from_utf8_lossy(&out.stderr).trim())
                );
                Ok(Text::PrintClosed.get().to_owned())
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        Ok(())
    }

    pub(super) fn copy_project(&mut self, archive: bool) -> Result<()> {
        let e = self.editor.as_mut().unwrap();
        let picker = rfd::FileDialog::new().set_title(Text::SaveProjectFiles.get());
        let picker = if archive {
            picker
                .set_file_name("manuscript.zip")
                .add_filter("ZIP", &["zip"])
        } else {
            picker.set_file_name("manuscript-copy")
        };
        if let Some(p) = picker.save_file() {
            e.flush()?;
            draft::export_project(&e.root, &e.main, &p, archive)?;
            e.status = i18n::saved_to(p.display());
        }
        Ok(())
    }

    pub(super) fn save_pdf(&mut self, ctx: &Gui) -> Result<()> {
        let e = self.editor.as_mut().unwrap();
        if let Some(p) = rfd::FileDialog::new()
            .set_file_name(
                e.main
                    .with_extension("pdf")
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
            )
            .add_filter("PDF", &["pdf"])
            .save_file()
        {
            if e.reviewing {
                let root = e.root.clone();
                let main = e.main.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                self.pdf_task = Some(rx);
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = Editor::export_accepted(&root, &main, &p)
                        .map(|()| i18n::accepted_exported(p.display()));
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
                e.status = Text::ExportingAccepted.get().into();
            } else {
                e.export(&p)?;
                e.status = i18n::exported(p.display());
            }
        }
        Ok(())
    }
}
