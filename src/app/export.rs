use super::App;
use crate::{editor::Editor, project::draft};
use anyhow::Result;
#[cfg(windows)]
use {
    anyhow::{Context, ensure},
    eframe::egui::Context as Gui,
};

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
            self.message = Some(format!("已导出第 {} 页 · {}", e.page + 1, path.display()));
        }
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn print_document(&mut self, ctx: &Gui) -> Result<()> {
        let e = self.editor.as_ref().unwrap();
        let proof = if e.reviewing {
            None
        } else {
            let doc = e.edition.clone().context("等待排版完成")?;
            ensure!(
                e.current_inputs()? == *doc.inputs,
                "工程已更新，请等待当前排版"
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
                    .context("无法启动 PDF 打印工具 pdftocairo")?;
                ensure!(
                    out.status.success(),
                    "打印未完成 · {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                );
                Ok("打印对话框已关闭".to_owned())
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        Ok(())
    }

    pub(super) fn copy_project(&mut self, archive: bool) -> Result<()> {
        let e = self.editor.as_mut().unwrap();
        let picker = rfd::FileDialog::new().set_title("保存文件树中的源码、资源与工程批注");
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
            e.status = format!("已保存到 {}", p.display());
        }
        Ok(())
    }

    pub(super) fn save_pdf(&mut self) -> Result<()> {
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
                std::thread::spawn(move || {
                    let result = Editor::export_accepted(&root, &main, &p)
                        .map(|()| format!("已导出已接受稿 PDF · {}", p.display()));
                    let _ = tx.send(result);
                });
                e.status = "正在导出已接受稿 PDF".into();
            } else {
                e.export(&p)?;
                e.status = format!("已导出 {}", p.display());
            }
        }
        Ok(())
    }
}
