//! Page access for project documents, independent of the current manuscript.
use super::{Edition, edition::bounded_ppm, process::capture};
use crate::platform::command;
use anyhow::{Context, Result, ensure};
use eframe::egui::{ColorImage, Vec2, vec2};
use std::{
    path::Path,
    process::Stdio,
    sync::{Arc, atomic::AtomicBool},
};
use tempfile::TempDir;

impl Edition {
    pub(crate) fn eps_preview(&self, root: &Path, file: &Path) -> Option<Arc<TempDir>> {
        let mut name = file.with_extension("").into_os_string();
        name.push("-eps-converted-to.pdf");
        let (_, dir) = self.converted.iter().find(|(p, _)| p == Path::new(&name))?;
        self.inputs
            .asset_current(file, root)
            .ok()?
            .then(|| dir.clone())
    }
}

pub(crate) fn pages(pdf: &Path, stop: &AtomicBool) -> Result<Vec<Vec2>> {
    let mut cmd = command("pdfinfo");
    cmd.args(["-f", "1", "-l", "-1"]).arg(pdf);
    let bytes = capture(cmd, Stdio::null(), stop, 20)?;
    let info = String::from_utf8_lossy(&bytes);
    let mut pages = Vec::new();
    let mut count = 0;
    for line in info.lines() {
        let mut parts = line.split_ascii_whitespace();
        match parts.next() {
            Some("Pages:") => {
                count = parts.next().context("缺少页数")?.parse::<usize>()?;
            }
            Some("Page") => {
                let Some(n) = parts.next().and_then(|v| v.parse::<usize>().ok()) else {
                    continue;
                };
                match parts.next() {
                    Some("size:") => {
                        let x = parts.next().context("缺少页面宽度")?.parse::<f32>()?;
                        ensure!(parts.next() == Some("x"), "PDF 页面尺寸无效");
                        let y = parts.next().context("缺少页面高度")?.parse::<f32>()?;
                        ensure!(
                            n == pages.len() + 1
                                && x > 0.
                                && y > 0.
                                && x.is_finite()
                                && y.is_finite(),
                            "PDF 页面尺寸无效"
                        );
                        pages.push(vec2(x, y));
                    }
                    Some("rot:")
                        if matches!(parts.next(), Some("90" | "270" | "-90"))
                            && n == pages.len()
                            && n > 0 =>
                    {
                        let p = &mut pages[n - 1];
                        std::mem::swap(&mut p.x, &mut p.y);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    ensure!(count > 0 && pages.len() == count, "无法读取 PDF 页数或尺寸");
    Ok(pages)
}

pub(crate) fn render(pdf: &Path, index: usize, edge: u32, stop: &AtomicBool) -> Result<ColorImage> {
    let page = (index + 1).to_string();
    let mut cmd = command("pdftoppm");
    cmd.args([
        "-f",
        &page,
        "-l",
        &page,
        "-scale-to",
        &edge.to_string(),
        "-singlefile",
    ])
    .arg(pdf);
    let limit = edge as usize + 1;
    let bytes = capture(cmd, Stdio::null(), stop, 20)?;
    bounded_ppm(&bytes, limit)
}
