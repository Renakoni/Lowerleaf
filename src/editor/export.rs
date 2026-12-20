use super::Editor;
use crate::i18n::Text;
use crate::project::Inputs;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

impl Editor {
    // Cheap shared UI state. Re-read project inputs only when producing output.
    pub fn proof_ready(&self) -> bool {
        !self.pending
            && !self.conflict
            && !self.composing
            && self.inline.is_none()
            && self.error.is_none()
            && self.pages() > 0
            && self.edition.as_ref().is_none_or(|doc| !doc.provisional)
            && !self.dirty()
            && !self.external_pending()
    }

    pub fn export(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("pdf")),
            Text::ChoosePdf.get()
        );
        ensure!(self.proof_ready(), Text::ExportAfterBuild.get());
        if let Some(proof) = &self.typst.proof {
            ensure!(
                proof.matches(&self.current_inputs()?),
                Text::ExportChanged.get()
            );
            return Self::copy_output(proof.pdf.path(), path);
        }
        let doc = self.edition.as_ref().context(Text::InitialBuild.get())?;
        ensure!(
            Inputs::read(&self.root, &self.main)? == *doc.inputs,
            Text::ExportChanged.get()
        );
        Self::copy_output(&doc.pdf, path)
    }
    pub fn export_page_png(&self, path: &Path) -> Result<()> {
        ensure!(
            path.extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("png")),
            Text::ChoosePng.get()
        );
        let doc = self.edition.as_ref().context(Text::InitialBuild.get())?;
        ensure!(
            self.proof_ready()
                && self.raster_ready
                && self.texture.is_some()
                && self.current_inputs()? == *doc.inputs,
            Text::ExportAfterPage.get()
        );
        let image = self.proof.as_ref().context(Text::WaitForPage.get())?;
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().context(Text::NoOutputFolder.get())?)?;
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
            Text::ChoosePdf.get()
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
            Text::AcceptedChanged.get()
        );
        Self::copy_output(&doc.pdf, path)
    }
    fn copy_output(source: &Path, path: &Path) -> Result<()> {
        let mut tmp =
            tempfile::NamedTempFile::new_in(path.parent().context(Text::NoOutputFolder.get())?)?;
        std::io::copy(&mut fs::File::open(source)?, &mut tmp)?;
        tmp.persist(path)?;
        Ok(())
    }
}
