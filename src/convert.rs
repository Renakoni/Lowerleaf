use crate::{editor::Editor, project::Inputs, typeset};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{path::Path, sync::mpsc, thread};

#[derive(Clone, Copy, Default, PartialEq)]
enum Format {
    #[default]
    Word,
    Markdown,
    Html,
}
impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Word => "docx",
            Self::Markdown => "md",
            Self::Html => "html",
        }
    }
    fn writer(self) -> &'static str {
        match self {
            Self::Word => "docx",
            Self::Markdown => "markdown",
            Self::Html => "html5",
        }
    }
}
#[derive(Default)]
pub struct Convert {
    format: Format,
    task: Option<mpsc::Receiver<Result<String>>>,
    pub error: Option<String>,
}
impl Convert {
    pub fn show(&mut self, ctx: &egui::Context, e: &mut Editor) -> Result<bool> {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(Ok(msg)) => {
                    e.status = msg;
                    return Ok(true);
                }
                Ok(Err(err)) => {
                    self.error = Some(format!("{err:#}"));
                    self.task = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some("转换进程已停止".into());
                    self.task = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut choose = false;
        let mut close = false;
        let modal = egui::Modal::new("convert".into()).show(ctx, |ui| {
            ui.set_width(380.);
            ui.heading("导出文稿");
            ui.small(format!("编译主文件  {}", e.main.display()));
            if self.task.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在转换文稿…");
                });
                return;
            }
            ui.horizontal(|ui| {
                for (f, label) in [
                    (Format::Word, "Word"),
                    (Format::Markdown, "Markdown"),
                    (Format::Html, "HTML"),
                ] {
                    ui.selectable_value(&mut self.format, f, label);
                }
            });
            ui.label(if self.format == Format::Markdown {
                "使用本机 Pandoc 转换，Markdown 沿用工程中的相对图片路径。"
            } else {
                "使用本机 Pandoc 转换章节、公式和文献引用。"
            });
            if let Some(msg) = &self.error {
                egui::ScrollArea::vertical()
                    .max_height(120.)
                    .show(ui, |ui| {
                        ui.label(msg);
                    });
            }
            ui.horizontal(|ui| {
                choose = ui.button("选择保存位置…").clicked();
                close = ui.button("取消").clicked();
            });
        });
        if choose {
            let format = self.format;
            let ext = format.extension();
            if let Some(dest) = rfd::FileDialog::new()
                .set_directory(&e.root)
                .set_file_name(
                    e.main
                        .with_extension(ext)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                )
                .add_filter(ext, &[ext])
                .save_file()
            {
                ensure!(
                    dest.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case(ext)),
                    "请选择 .{ext} 文件"
                );
                e.flush()?;
                let root = e.root.clone();
                let main = e.main.clone();
                let (tx, rx) = mpsc::channel();
                let ctx = ctx.clone();
                self.task = Some(rx);
                self.error = None;
                thread::spawn(move || {
                    let _ = tx.send(run(&root, &main, &dest, format));
                    ctx.request_repaint();
                });
            }
        }
        Ok(self.task.is_none() && (close || modal.should_close()))
    }
}
fn run(root: &Path, main: &Path, dest: &Path, format: Format) -> Result<String> {
    let inputs = Inputs::read(root, main)?;
    let stage = tempfile::tempdir()?;
    inputs.mirror(root, stage.path(), None)?;
    ensure!(
        Inputs::read(root, main)? == inputs,
        "导出时工程已更新，请重试"
    );
    let mut tmp = tempfile::Builder::new()
        .suffix(&format!(".{}", format.extension()))
        .tempfile_in(dest.parent().context("缺少输出目录")?)?;
    let mut cmd = typeset::command("pandoc");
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
        .context("无法启动 Pandoc，请安装后重试")?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    tmp.as_file_mut().sync_all()?;
    tmp.persist(dest)?;
    let warning = String::from_utf8_lossy(&out.stderr);
    Ok(format!(
        "已导出 {}{}",
        dest.display(),
        warning
            .lines()
            .next()
            .map(|s| format!(" · {s}"))
            .unwrap_or_default()
    ))
}
