use crate::i18n::Text;
use crate::{
    project::files::Kind,
    typeset::{Compiler, preview},
};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui::{ColorImage, Vec2, vec2};
use image::{DynamicImage, ImageDecoder, ImageReader};
use resvg::{tiny_skia, usvg};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tempfile::TempDir;

pub(super) enum Document {
    Text(ReadOnly),
    Graphic(Graphic),
    ConvertEps,
}

// Limit per-frame text layout even for minified SVG with long embedded data URLs.
pub(super) struct ReadOnly {
    pub text: String,
    pub rows: Vec<usize>,
}

impl ReadOnly {
    fn new(text: String) -> Self {
        let mut rows = vec![0];
        for line in text.split_inclusive('\n') {
            let mut rest = line;
            while !rest.is_empty() {
                let len = rest.floor_char_boundary(2048.min(rest.len()));
                rows.push(rows.last().unwrap() + len);
                rest = &rest[len..];
            }
        }
        Self { text, rows }
    }
}

pub(super) struct Graphic {
    pub sizes: Vec<Vec2>,
    pub source: Source,
    pub note: &'static str,
}

#[derive(Clone)]
pub(super) enum Source {
    Pdf(PathBuf, Option<Arc<TempDir>>),
    Svg(Arc<usvg::Tree>, Arc<ReadOnly>),
    Bitmap(Option<ColorImage>),
}

impl Source {
    pub fn render(&self, page: usize, edge: u32, stop: &AtomicBool) -> Result<ColorImage> {
        match self {
            Self::Pdf(path, _keep) => preview::render(path, page, edge, stop),
            Self::Svg(tree, _) => {
                let size = tree.size();
                let scale = edge as f32 / size.width().max(size.height());
                let w = (size.width() * scale).round().max(1.) as u32;
                let h = (size.height() * scale).round().max(1.) as u32;
                let mut pixmap = tiny_skia::Pixmap::new(w, h).context(Text::SvgCanvas.get())?;
                resvg::render(
                    tree,
                    tiny_skia::Transform::from_scale(scale, scale),
                    &mut pixmap.as_mut(),
                );
                Ok(ColorImage::from_rgba_premultiplied(
                    [w as usize, h as usize],
                    pixmap.data(),
                ))
            }
            Self::Bitmap(_) => unreachable!("bitmap already decoded"),
        }
    }
}

pub(super) fn open(
    root: &Path,
    file: &Path,
    converted: Option<Arc<TempDir>>,
    convert: bool,
    max_texture: u32,
    stop: &AtomicBool,
) -> Result<Document> {
    let path = root.join(file);
    let meta = path.symlink_metadata().context(Text::Unreadable.get())?;
    ensure!(
        meta.is_file() && path.canonicalize()?.starts_with(root),
        Text::NotInProject.get()
    );
    let kind = Kind::of(file);
    let graphic = match kind {
        Kind::Pdf | Kind::Eps => {
            let mut cache = converted;
            let pdf = if kind == Kind::Eps {
                if cache.is_none() {
                    if !convert {
                        return Ok(Document::ConvertEps);
                    }
                    let dir = tempfile::tempdir()?;
                    fs::copy(&path, dir.path().join("figure.eps"))?;
                    Compiler::render_eps(&dir, stop, &|| true)?;
                    cache = Some(Arc::new(dir));
                }
                cache.as_ref().unwrap().path().join("figure.pdf")
            } else {
                path
            };
            let sizes = preview::pages(&pdf, stop).map_err(|err| {
                let message = format!("{err:#}");
                if message.to_lowercase().contains("password") {
                    anyhow::anyhow!(Text::ProtectedPdf.get())
                } else if err.is::<std::io::Error>() {
                    err
                } else {
                    err.context(Text::BadPdf.get())
                }
            })?;
            Graphic {
                sizes,
                source: Source::Pdf(pdf, cache),
                note: if kind == Kind::Eps {
                    Text::ConvertedEps.get()
                } else {
                    ""
                },
            }
        }
        Kind::Svg => svg(fs::read_to_string(path).context(Text::SvgReadError.get())?)?,
        Kind::Raster | Kind::Artwork => bitmap(&path, max_texture)?,
        Kind::Text | Kind::Source => {
            let text = fs::read_to_string(path).context(Text::ReadError.get())?;
            ensure!(!text.contains('\0'), Text::Unsupported.get());
            return Ok(Document::Text(ReadOnly::new(text)));
        }
        _ => bail!(Text::Unsupported.get()),
    };
    Ok(Document::Graphic(graphic))
}

fn svg(data: String) -> Result<Graphic> {
    static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);
    let skipped = AtomicBool::new(false);
    let defaults = usvg::ImageHrefResolver::default_data_resolver();
    let mut resolvers = usvg::Resolvers {
        font: &*FONTS,
        ..Default::default()
    };
    // usvg's default string resolver reads arbitrary filesystem paths.
    resolvers.image_href.resolve_string = Box::new(|_, _, _| {
        skipped.store(true, Ordering::Relaxed);
        None
    });
    resolvers.image_href.resolve_data = Box::new(|mime, bytes, opts, resolvers| {
        let dimensions = ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok());
        if !dimensions.is_some_and(|(w, h)| {
            crate::platform::image_limits()
                .reserve((u64::from(w) * u64::from(h)).saturating_mul(4))
                .is_ok()
        }) {
            skipped.store(true, Ordering::Relaxed);
            return None;
        }
        defaults(mime, bytes, opts, resolvers)
    });
    let tree = usvg::Tree::from_str(&data, &usvg::Options::default(), &resolvers)
        .context(Text::BadSvg.get())?;
    let size = tree.size();
    Ok(Graphic {
        sizes: vec![vec2(size.width(), size.height())],
        source: Source::Svg(Arc::new(tree), Arc::new(ReadOnly::new(data))),
        note: if skipped.load(Ordering::Relaxed) {
            Text::MissingImages.get()
        } else {
            ""
        },
    })
}

fn bitmap(path: &Path, max_texture: u32) -> Result<Graphic> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = crate::platform::image_limits();
    reader.limits(limits.clone());
    let note = match reader.format() {
        Some(image::ImageFormat::Tiff) => Text::FirstTiffPage.get(),
        Some(image::ImageFormat::Gif | image::ImageFormat::WebP) => Text::FirstFrame.get(),
        _ => "",
    };
    let mut decoder = reader
        .into_decoder()
        .context(Text::UnsupportedImage.get())?;
    limits
        .reserve(decoder.total_bytes())
        .context(Text::ImageMemory.get())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).context(Text::BadImage.get())?;
    image.apply_orientation(orientation);
    let size = vec2(image.width() as f32, image.height() as f32);
    if size.max_elem() > max_texture as f32 {
        image = image.thumbnail(max_texture, max_texture);
    }
    let rgba = image.into_rgba8();
    let pixels =
        ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], &rgba);
    Ok(Graphic {
        sizes: vec![size],
        source: Source::Bitmap(Some(pixels)),
        note,
    })
}
