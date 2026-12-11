mod review;
mod synctex;
use super::{
    mapping::{self, Page},
    paint::Paint,
    process::check,
};
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result};
pub use review::ReviewMark;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
};
pub use synctex::Hit;
use synctex::{SyncIndex, sync_index};
use tempfile::{TempDir, tempdir};

pub struct Edition {
    pub review_marks: Vec<ReviewMark>,
    pub original: Option<Arc<Edition>>,
    review_textures: Mutex<HashMap<usize, Option<eframe::egui::TextureHandle>>>,
    pub inputs: Arc<Inputs>,
    pub pages: Vec<Page>,
    pub pdf: PathBuf,
    dir: TempDir,
    sync: SyncIndex,
}

impl Edition {
    pub(super) fn read(
        pdf_file: &Path,
        sync_file: &Path,
        mirror: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
    ) -> Result<Self> {
        let dir = tempdir()?;
        let pdf = dir.path().join("proof.pdf");
        fs::copy(pdf_file, &pdf).context("无法读取排版生成的 PDF")?;
        let sync = sync_index(
            sync_file,
            &dir.path().join("proof.synctex.gz"),
            mirror,
            &inputs,
        )
        .context("PDF 已生成，无法建立 SyncTeX 源码索引")?;
        let xml = dir.path().join("words.xml");
        let mut cmd = command("pdftotext");
        cmd.args(["-enc", "UTF-8", "-bbox-layout"])
            .arg(&pdf)
            .arg(&xml);
        check(cmd, stop, 40).context("PDF 已生成，无法提取文字坐标")?;
        Ok(Self {
            review_marks: Vec::new(),
            review_textures: Default::default(),
            original: None,
            pages: mapping::pages(&fs::read_to_string(xml).context("无法读取 PDF 文字坐标")?)
                .context("PDF 已生成，无法解析文字坐标")?,
            inputs,
            pdf,
            dir,
            sync,
        })
    }

    pub fn inspect_paint(&self, page: usize) {
        let p = &self.pages[page];
        p.paint.get_or_init(|| Paint::read(&self.pdf, page, p.size));
    }

    pub fn raster(&self, page: usize, stop: &AtomicBool) -> Result<eframe::egui::ColorImage> {
        self.raster_named(page, stop, "page")
    }
    pub fn raster_path(&self, page: usize, name: &str) -> PathBuf {
        self.dir.path().join(format!("{name}-{}.png", page + 1))
    }
    fn raster_named(
        &self,
        page: usize,
        stop: &AtomicBool,
        name: &str,
    ) -> Result<eframe::egui::ColorImage> {
        let png = self.raster_path(page, name);
        if !png.is_file() {
            let mut cmd = command("pdftoppm");
            cmd.args([
                "-f",
                &(page + 1).to_string(),
                "-l",
                &(page + 1).to_string(),
                "-scale-to",
                "1700",
                "-singlefile",
                "-png",
            ])
            .arg(&self.pdf)
            .arg(png.with_extension(""));
            check(cmd, stop, 40)?;
        }
        let img = image::open(png)?.into_rgba8();
        Ok(eframe::egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            &img,
        ))
    }
}
