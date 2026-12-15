use super::Editor;
use crate::project::Inputs;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

impl Editor {
    pub fn export(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
            "请选择 .pdf 文件"
        );
        let doc = self.edition.as_ref().context("等待首次排版完成")?;
        ensure!(
            !self.dirty()
                && !self.conflict
                && !self.pending
                && self.inline.is_none()
                && self.error.is_none(),
            "等待当前稿件完成排版后再导出"
        );
        ensure!(
            Inputs::read(&self.root, &self.main)? == *doc.inputs,
            "工程已改变，等待最新排版后再导出"
        );
        Self::copy_output(&doc.pdf, path)
    }
    pub fn export_page_png(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            "请选择 .png 文件"
        );
        let doc = self.edition.as_ref().context("等待首次排版完成")?;
        ensure!(
            self.raster_ready
                && self.texture.is_some()
                && !self.dirty()
                && !self.conflict
                && !self.pending
                && self.error.is_none()
                && self.inline.is_none()
                && self.current_inputs()? == *doc.inputs,
            "等待当前页面完成排版后再导出"
        );
        let image = self.proof.as_ref().context("等待页面绘制完成")?;
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("无输出目录")?)?;
        let [w, h] = image.size;
        let [pw, ph] = doc.pages[self.page].size;
        let ppm =
            (crate::typeset::Edition::RASTER_EDGE as f32 * 72. / (pw.max(ph) * 0.0254)) as u32;
        let mut encoder = png::Encoder::new(&mut tmp, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_pixel_dims(Some(png::PixelDimensions {
            xppu: ppm,
            yppu: ppm,
            unit: png::Unit::Meter,
        }));
        let mut writer = encoder.write_header()?;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for p in &image.pixels {
            rgb.extend_from_slice(&[p.r(), p.g(), p.b()]);
        }
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        tmp.persist(path)?;
        Ok(())
    }
    pub fn export_accepted(root: &Path, main: &Path, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pdf")),
            "请选择 .pdf 文件"
        );
        let inputs = Arc::new(Inputs::read(root, main)?);
        let doc = crate::typeset::Compiler::new()?.compile(
            root,
            main,
            inputs.clone(),
            &AtomicBool::new(false),
        )?;
        ensure!(
            Inputs::read(root, main)? == *inputs,
            "正式稿在导出期间已更新，请重试"
        );
        Self::copy_output(&doc.pdf, path)
    }
    fn copy_output(source: &Path, path: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("无输出目录")?)?;
        std::io::copy(&mut fs::File::open(source)?, &mut tmp)?;
        tmp.persist(path)?;
        Ok(())
    }
}
