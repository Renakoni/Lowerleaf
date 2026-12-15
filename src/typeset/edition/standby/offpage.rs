//! Omit expensive pixels in the disposable pass only. A surrogate has the
//! original geometry. Never draw a page that can reach it, even inside a Form.
use super::*;
use std::io::{BufReader, Read};

type Size = (u32, u32);

fn images(pdf: &Path, page: usize) -> Result<Vec<Size>> {
    ensure!(fs::metadata(pdf)?.len() <= 20 * 1024 * 1024);
    let mut doc = lopdf::Document::load(pdf)?;
    ensure!(
        doc.reference_table.entries.len() <= 8192
            && !doc.is_encrypted()
            && !doc.trailer.has(b"Prev")
            && !doc.trailer.has(b"XRefStm")
    );
    let id = doc.page_iter().nth(page).context("page")?;
    let mut root = doc.get_dictionary(id)?.clone();
    root.get_deref(b"Resources", &doc)?.as_dict()?;
    root.remove(b"Parent");
    // Hyperlinks can point back to the whole page tree. Do not cross those
    // edges, but reject annotations with their own appearance streams.
    if root.has(b"Annots") {
        for a in root.get_deref(b"Annots", &doc)?.as_array()? {
            let d = doc.dereference(a)?.1.as_dict()?;
            ensure!(d.get(b"Subtype")?.as_name()? == b"Link" && !d.has(b"AP"));
        }
        root.remove(b"Annots");
    }
    doc.trailer = root;
    let mut sizes = Vec::new();
    for id in doc.traverse_objects(|_| {}) {
        if let Ok(s) = doc.get_object(id)?.as_stream()
            && s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Image")
        {
            let dim =
                |k: &[u8]| -> Result<u32> { Ok(s.dict.get_deref(k, &doc)?.as_i64()?.try_into()?) };
            sizes.push((dim(b"Width")?, dim(b"Height")?));
        }
    }
    Ok(sizes)
}

fn suitable(text: &str) -> bool {
    [
        r"\openin",
        r"\readline",
        r"\pdflast",
        r"\pdfximage",
        r"\pdfobj",
        r"\pdfrefximage",
        r"\pdfimage",
    ]
    .iter()
    .all(|cmd| !text.contains(cmd))
}

pub(super) fn header(file: &Path) -> Option<(Size, Option<png::PixelDimensions>)> {
    let mut decoder = png::Decoder::new(BufReader::new(fs::File::open(file).ok()?));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let data = decoder.read_info().ok()?;
    let info = data.info();
    let pixels = u64::from(info.width) * u64::from(info.height);
    (info.color_type == png::ColorType::Rgba
        && info.bit_depth == png::BitDepth::Eight
        && info.animation_control.is_none()
        && info.exif_metadata.is_none()
        && (4_000_000..=80_000_000).contains(&pixels))
    .then_some((info.size(), info.pixel_dims))
}

pub(super) fn substitute(
    doc: &Edition,
    work: &Path,
    text: &str,
    page: usize,
    stop: &AtomicBool,
) -> Result<Vec<Size>> {
    let mut changed = Vec::new();
    if doc.recorded_png.is_empty()
        || !suitable(text)
        || !doc.inputs.texts.values().all(|v| suitable(v))
    {
        return Ok(changed);
    }
    let mut visible = None;
    let mut budget = 640_000_000u64;
    for name in &doc.recorded_png {
        let path = work.join(name);
        let Some((size, dpi)) = header(&path) else {
            continue;
        };
        if visible.is_none() {
            let Ok(active) = images(&doc.pdf, page) else {
                return Ok(changed);
            };
            visible = Some(active);
        }
        if visible.as_ref().is_some_and(|v| v.contains(&size)) {
            continue;
        }
        let (w, h) = size;
        let n = u64::from(w) * u64::from(h);
        let Some(left) = budget.checked_sub(n) else {
            continue;
        };
        budget = left;
        // A single 1-bit plane with filter byte zero. pdfTeX can embed the
        // IDAT directly, without expanding or recompressing the original RGBA.
        ensure!(!stop.load(Ordering::Relaxed));
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let bytes = (u64::from(w).div_ceil(8) + 1) * u64::from(h);
        std::io::copy(&mut std::io::repeat(0).take(bytes), &mut z)?;
        let mut file = tempfile::NamedTempFile::new_in(work)?;
        let mut enc = png::Encoder::new(file.as_file_mut(), w, h);
        enc.set_depth(png::BitDepth::One);
        enc.set_pixel_dims(dpi);
        let mut out = enc.write_header()?;
        out.write_chunk(png::chunk::IDAT, &z.finish()?)?;
        out.finish()?;
        file.persist(path)?;
        changed.push(size);
    }
    #[cfg(test)]
    if !changed.is_empty() {
        eprintln!("off-page images: {}", changed.len());
    }
    Ok(changed)
}

pub(super) fn verify(pdf: &Path, page: usize, changed: &[Size]) -> Result<()> {
    if !changed.is_empty() {
        ensure!(
            images(pdf, page)?.iter().all(|sz| !changed.contains(sz)),
            "image entered page"
        );
    }
    Ok(())
}
