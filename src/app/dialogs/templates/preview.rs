use super::catalog::{self, Origin, Row};
use crate::{i18n::Text, typeset};
use anyhow::{Result, ensure};
use eframe::egui::ColorImage;
use std::{fs, io::Read, path::Path, sync::atomic::AtomicBool};
use typst_syntax::package::PackageSpec;

pub(super) enum Preview {
    Paper(ColorImage),
    Source(String),
}

fn image(path: &Path) -> Result<ColorImage> {
    let reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let (w, h) = reader.into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 16_000_000,
        Text::TemplatePreviewFailed.get()
    );
    let rgba = image::load_from_memory(&fs::read(path)?)?.into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        rgba.as_raw(),
    ))
}

fn store(img: &ColorImage, path: &Path) -> Result<()> {
    let file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    let bytes: Vec<_> = img
        .pixels
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    image::save_buffer_with_format(
        file.path(),
        &bytes,
        img.width() as u32,
        img.height() as u32,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )?;
    file.persist(path)?;
    Ok(())
}

pub(super) fn snapshot(pdf: &Path, cover: &Path, stop: &AtomicBool) -> Result<()> {
    let page = typeset::preview::render(pdf, 0, 1024, stop)?;
    store(&page, cover)
}

fn thumbnail(spec: &PackageSpec, large: bool, stop: &AtomicBool) -> Result<ColorImage> {
    let suffix = if large { "" } else { "-small" };
    let url = format!(
        "https://packages.typst.org/preview/thumbnails/{}-{}{suffix}.webp",
        spec.name, spec.version
    );
    let tmp = catalog::fetch(&url, 8 << 20, stop)?;
    image(tmp.path())
}

pub(super) fn enlarge(row: &Row, stop: &AtomicBool) -> Result<Preview> {
    let Origin::Universe(spec) = &row.origin else {
        unreachable!()
    };
    let page = thumbnail(spec, true, stop)?;
    let _ = store(&page, &catalog::cover(&row.entry)?);
    Ok(Preview::Paper(page))
}

pub(super) fn load(row: &Row, stop: &AtomicBool) -> Result<Preview> {
    let dir = row.entry.folder()?;
    if let Ok(img) = image(&dir.join("cover.png")) {
        return Ok(Preview::Paper(img));
    }
    let path = catalog::cover(&row.entry)?;
    if let Ok(img) = image(&path) {
        return Ok(Preview::Paper(img));
    }
    let page = match &row.origin {
        Origin::Local => {
            let mut buf = Vec::new();
            fs::File::open(dir.join("files").join(&row.entry.main))?
                .take(4096)
                .read_to_end(&mut buf)?;
            return Ok(Preview::Source(String::from_utf8_lossy(&buf).into_owned()));
        }
        Origin::Universe(spec) => thumbnail(spec, false, stop)?,
        #[cfg(windows)]
        Origin::Overleaf {
            path: link,
            preview,
        } => {
            // Search results and expired thumbnails still have a public PDF.
            if let Some(url) = preview
                .as_deref()
                .filter(|s| s.starts_with("https://writelatex.s3.amazonaws.com/published_ver/"))
                && let Ok(img) = catalog::fetch(url, 8 << 20, stop).and_then(|f| image(f.path()))
            {
                img
            } else {
                let tmp = catalog::fetch(
                    &format!("https://www.overleaf.com{link}.pdf"),
                    48 << 20,
                    stop,
                )?;
                typeset::preview::render(tmp.path(), 0, 1120, stop)?
            }
        }
    };
    let _ = store(&page, &path);
    Ok(Preview::Paper(page))
}
