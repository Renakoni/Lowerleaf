//! Single owner for stdin/stdout. No compiler or PDF I/O on the egui thread.
use super::protocol::{Input, Reply, Request};
use crate::project::Inputs;
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Stdio},
    sync::{Arc, Mutex},
};

pub(super) type ChildSlot = Arc<Mutex<Option<Child>>>;

pub(super) fn executable() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("无法定位应用目录")?;
    let binary = format!("lowerleaf-typst{}", std::env::consts::EXE_SUFFIX);
    let bundled = dir.join("engine/bin").join(&binary);
    if bundled.is_file() {
        return Ok(bundled);
    }
    // A Cargo workspace build places both executables in the same directory.
    let sibling = dir.join(&binary);
    if sibling.is_file() {
        return Ok(sibling);
    }
    #[cfg(any(debug_assertions, test))]
    {
        let built = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/release")
            .join(binary);
        if built.is_file() {
            return Ok(built);
        }
    }
    anyhow::bail!("找不到 Typst 引擎，请检查 engine/bin 目录或运行 scripts/build-typst.ps1")
}

pub(super) struct Pipe {
    process: ChildSlot,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    sent: Option<Arc<Inputs>>,
}

impl Pipe {
    pub fn start(root: &Path, main: &Path, process: ChildSlot) -> Result<Self> {
        let binary = executable()?;
        let mut child = crate::platform::command(binary.to_str().context("引擎路径编码无效")?)
            .arg(root)
            .arg(main)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("无法启动 Typst 引擎")?;
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        *process.lock().unwrap() = Some(child);
        Ok(Self {
            process,
            input,
            output,
            sent: None,
        })
    }
    // Bind every source, including dynamic imports, to the editor's snapshot.
    // Only changed text travels over the pipe. A new child starts with no cache.
    pub fn build(
        &mut self,
        inputs: &Arc<Inputs>,
        download: bool,
        preview: Option<super::View>,
    ) -> Result<Reply> {
        let files = inputs
            .paths()
            .map(|file| {
                let data = match inputs.texts.get(file) {
                    None => Input::Asset,
                    Some(text)
                        if self.sent.as_ref().and_then(|old| old.texts.get(file)) == Some(text) =>
                    {
                        Input::Unchanged
                    }
                    Some(text) => Input::Text(text.clone()),
                };
                (file.clone(), data)
            })
            .collect();
        let reply = self.request(&Request::Build {
            files,
            download,
            preview,
        })?;
        self.sent = Some(inputs.clone());
        Ok(reply)
    }
    pub fn request(&mut self, request: &Request) -> Result<Reply> {
        let mut header = serde_json::to_vec(request)?;
        header.push(b'\n');
        self.input.write_all(&header)?;
        let mut line = String::new();
        ensure!(
            self.output.read_line(&mut line)? > 0,
            "Typst 引擎已停止，请重新排版"
        );
        Ok(serde_json::from_str(&line)?)
    }
    pub fn pdf(&mut self, bytes: usize) -> Result<tempfile::NamedTempFile> {
        let mut file = tempfile::Builder::new().suffix(".pdf").tempfile()?;
        let copied = std::io::copy(&mut self.output.by_ref().take(bytes as u64), &mut file)?;
        ensure!(copied == bytes as u64, "Typst 输出不完整");
        Ok(file)
    }
    pub fn image(&mut self, width: usize, height: usize) -> Result<eframe::egui::ColorImage> {
        ensure!(
            (1..=4097).contains(&width) && (1..=4097).contains(&height),
            "页面尺寸无效"
        );
        let mut data = vec![0; width * height * 4];
        self.output.read_exact(&mut data)?;
        Ok(eframe::egui::ColorImage::from_rgba_premultiplied(
            [width, height],
            &data,
        ))
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        if let Some(mut child) = self.process.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
