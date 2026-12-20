//! Preview a replacement in the last proof's coordinate system. Only this
//! temporary increment sees the new pixels. The export still comes from TeX.
mod origin;
use super::Edition;
use crate::project::Inputs;
use anyhow::{Context, Result, ensure};
use eframe::egui::ColorImage;
use lopdf::{IncrementalDocument, Stream, dictionary};
pub(super) use origin::bind_images;
use std::{
    fs,
    io::{Cursor, Read},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

#[derive(Clone)]
pub struct Replacement {
    pub base: Arc<Inputs>,
    target: Arc<origin::Target>,
    pub(super) before: Arc<Vec<u8>>,
    pub(super) after: Arc<Vec<u8>>,
}

pub(super) fn png_decoder<R: std::io::BufRead + std::io::Seek>(input: R) -> png::Decoder<R> {
    let mut decoder = png::Decoder::new(input);
    let bytes = crate::platform::image_limits()
        .max_alloc
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(usize::MAX);
    decoder.set_limits(png::Limits { bytes });
    decoder.set_ignore_text_chunk(true);
    decoder
}

fn png(bytes: &[u8]) -> Result<png::Reader<Cursor<&[u8]>>> {
    let decoder = png_decoder(Cursor::new(bytes));
    let reader = decoder.read_info()?;
    let info = reader.info();
    ensure!(
        info.bit_depth == png::BitDepth::Eight
            && info.icc_profile.is_none()
            && info.animation_control.is_none()
            && info.coding_independent_code_points.is_none()
            && info.exif_metadata.is_none()
    );
    Ok(reader)
}

fn pixels(mut reader: png::Reader<Cursor<&[u8]>>) -> Result<Vec<u8>> {
    let n = reader.output_buffer_size().context("PNG dimensions")?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(n)?;
    bytes.resize(n, 0);
    reader.next_frame(&mut bytes)?;
    reader.finish()?;
    Ok(bytes)
}

// Compare a row at a time without expanding another full-size image from the PDF.
fn embedded(image: &Stream, w: u32, h: u32, colors: usize, expected: &[u8]) -> Result<bool> {
    let dict = &image.dict;
    let name: &[u8] = if colors == 3 {
        b"DeviceRGB"
    } else {
        b"DeviceGray"
    };
    ensure!(
        dict.get(b"ColorSpace")?.as_name()? == name
            && dict.get(b"BitsPerComponent")?.as_i64()? == 8
            && dict.get(b"Filter")?.as_name()? == b"FlateDecode"
            && !dict.has(b"Decode")
            && !dict.has(b"Matte")
    );
    let predictor = if dict.has(b"DecodeParms") {
        let parms = dict.get(b"DecodeParms")?.as_dict()?;
        ensure!(
            parms.get(b"Columns")?.as_i64()? == i64::from(w)
                && parms.get(b"Colors")?.as_i64()? == colors as i64
                && parms.get(b"BitsPerComponent")?.as_i64()? == 8
        );
        parms.get(b"Predictor")?.as_i64()?
    } else {
        1
    };
    let stride = w as usize * colors;
    ensure!(stride.checked_mul(h as usize) == Some(expected.len()));
    if predictor == 1 || predictor == 2 {
        let mut source = flate2::read::ZlibDecoder::new(image.content.as_slice());
        let mut row = vec![0; stride];
        for check in expected.chunks_exact(stride) {
            source.read_exact(&mut row)?;
            if predictor == 2 {
                // TIFF horizontal differencing in xdvipdfmx's 8-bit masks.
                for i in colors..stride {
                    row[i] = row[i].wrapping_add(row[i - colors]);
                }
            }
            if row != check {
                return Ok(false);
            }
        }
        return Ok(source.read(&mut [0])? == 0);
    }
    ensure!((10..=15).contains(&predictor));
    // PNG prediction uses IDAT scanline filters, including Average and Paeth.
    let mut data = Vec::new();
    let mut encoder = png::Encoder::new(&mut data, w, h);
    encoder.set_color(if colors == 3 {
        png::ColorType::Rgb
    } else {
        png::ColorType::Grayscale
    });
    let mut stream = encoder.write_header()?;
    stream.write_chunk(png::chunk::IDAT, &image.content)?;
    stream.finish()?;
    let mut source = png(&data)?;
    for check in expected.chunks_exact(stride) {
        if !source.next_row()?.is_some_and(|row| row.data() == check) {
            return Ok(false);
        }
    }
    source.finish()?;
    Ok(true)
}

fn planes(mut data: Vec<u8>, colors: usize, alpha: bool) -> (Vec<u8>, Option<Vec<u8>>) {
    if !alpha {
        return (data, None);
    }
    let mut opacity = Vec::with_capacity(data.len() / (colors + 1));
    for i in (0..data.len()).step_by(colors + 1) {
        data.copy_within(i..i + colors, opacity.len() * colors);
        opacity.push(data[i + colors]);
    }
    data.truncate(opacity.len() * colors);
    (data, Some(opacity))
}

fn dimensions(dict: &lopdf::Dictionary, w: u32, h: u32) -> bool {
    let eq =
        |key: &[u8], n: u32| dict.get(key).and_then(lopdf::Object::as_i64).ok() == Some(n.into());
    dict.get(b"Subtype").and_then(lopdf::Object::as_name).ok() == Some(b"Image")
        && eq(b"Width", w)
        && eq(b"Height", h)
}

// Check the old data at that exact object, including its opacity plane.
fn locate(
    doc: &lopdf::Document,
    id: lopdf::ObjectId,
    w: u32,
    h: u32,
    matches: impl FnOnce(&Stream) -> Result<bool>,
) -> Result<lopdf::Dictionary> {
    let image = doc.get_object(id)?.as_stream()?;
    ensure!(dimensions(&image.dict, w, h) && matches(image)?);
    for stream in doc.objects.values().filter_map(|o| o.as_stream().ok()) {
        ensure!(
            stream
                .dict
                .get(b"SMask")
                .and_then(lopdf::Object::as_reference)
                .ok()
                != Some(id)
        );
    }
    Ok(image.dict.clone())
}

fn raw(mut dict: lopdf::Dictionary, data: Vec<u8>) -> Stream {
    dict.remove(b"DecodeParms");
    dict.remove(b"Filter");
    Stream::new(dict, data)
}

// The same PNG transparency key becomes a direct colour range in
// xdvipdfmx, and a separate opacity plane in pdfTeX and LuaTeX.
enum Opacity {
    Flat,
    Key(Vec<u8>),
    Soft(Vec<u8>),
}

fn split_png(
    reader: png::Reader<Cursor<&[u8]>>,
    colors: usize,
    direct_key: bool,
) -> Result<(Vec<u8>, Opacity)> {
    let key = reader.info().trns.as_deref().map(<[_]>::to_vec);
    let alpha = reader.info().color_type.samples() > colors;
    let (data, mask) = planes(pixels(reader)?, colors, alpha);
    let opacity = if let Some(values) = mask {
        Opacity::Soft(values)
    } else if let Some(key) = key {
        ensure!(key.len() == colors);
        if direct_key {
            Opacity::Key(key)
        } else {
            Opacity::Soft(
                data.chunks_exact(colors)
                    .map(|p| if p == key { 0 } else { 255 })
                    .collect(),
            )
        }
    } else {
        Opacity::Flat
    };
    Ok((data, opacity))
}

// Re-exporting a figure with more samples can preserve its printed size.
// pdfTeX and LuaTeX round PNG densities to integer DPI. XeTeX keeps the
// original pixels per metre. Compare ratios without a layout tolerance.
fn same_print_size(a: &png::Info, b: &png::Info, xdv: bool) -> bool {
    let (Some(x), Some(y)) = (a.pixel_dims, b.pixel_dims) else {
        return false;
    };
    let equal =
        |p: u32, q: u32, m: u32, n: u32| u64::from(p) * u64::from(n) == u64::from(q) * u64::from(m);
    let axis = |p: u32, q: u32, m: u32, n: u32| {
        let dpi = |v: u32| f64::from(v) * 0.0254;
        let [s, t] = [m, n].map(dpi);
        if !(1.0..=65535.0).contains(&s) || !(1.0..=65535.0).contains(&t) {
            return false;
        }
        if xdv {
            equal(p, q, m, n) && f64::from(p) * 72.27 / s == f64::from(q) * 72.27 / t
        } else {
            equal(p, q, s.round() as u32, t.round() as u32)
        }
    };
    x.unit == png::Unit::Meter
        && y.unit == png::Unit::Meter
        && equal(a.width, b.width, a.height, b.height)
        && axis(a.width, b.width, x.xppu, y.xppu)
        && axis(a.height, b.height, x.yppu, y.yppu)
}

fn update_png(
    pdf: &mut IncrementalDocument,
    repaged: bool,
    before: &[u8],
    after: &[u8],
    id: lopdf::ObjectId,
) -> Result<()> {
    let old = png(before)?;
    let replacement = png(after)?;
    let channels = |color| match color {
        png::ColorType::Rgb | png::ColorType::Rgba => 3,
        png::ColorType::Grayscale | png::ColorType::GrayscaleAlpha => 1,
        png::ColorType::Indexed => 0,
    };
    let shape = |i: &png::Info| {
        (
            i.width,
            i.height,
            i.pixel_dims.map(|p| (p.xppu, p.yppu, p.unit as u8)),
        )
    };
    let colour = |i: &png::Info| {
        (
            channels(i.color_type),
            i.source_gamma,
            i.source_chromaticities,
            i.srgb,
        )
    };
    ensure!(colour(old.info()) == colour(replacement.info()));
    let resized = shape(old.info()) != shape(replacement.info());
    let (w, h) = (old.info().width, old.info().height);
    let colors = channels(old.info().color_type);
    ensure!(colors != 0);
    let source = pdf.get_prev_documents();
    let keyed = old.info().trns.is_some() || replacement.info().trns.is_some();
    let direct_key = if resized || keyed || old.info().color_type != replacement.info().color_type {
        ensure!(matches!(
            source.version.as_str(),
            "1.4" | "1.5" | "1.6" | "1.7" | "2.0"
        ));
        let info = source.trailer.get(b"Info")?.as_reference()?;
        let producer = source.get_dictionary(info)?.get(b"Producer")?.as_str()?;
        let xdv = producer.starts_with(b"xdvipdfmx ");
        ensure!(xdv || producer.starts_with(b"pdfTeX-") || producer.starts_with(b"LuaTeX-"));
        xdv
    } else {
        false
    };
    ensure!(repaged || !resized || same_print_size(old.info(), replacement.info(), direct_key));
    let (original, opacity) = split_png(old, colors, direct_key)?;
    let mut dict = locate(source, id, w, h, |image| {
        let alpha = matches!(opacity, Opacity::Soft(_));
        if image.dict.has(b"SMask") != alpha
            || image.dict.has(b"Mask") != matches!(opacity, Opacity::Key(_))
        {
            return Ok(false);
        }
        if !embedded(image, w, h, colors, &original)? {
            return Ok(false);
        }
        match &opacity {
            Opacity::Flat => Ok(true),
            Opacity::Key(key) => {
                let bounds = image.dict.get(b"Mask")?.as_array()?;
                Ok(bounds.len() == key.len() * 2
                    && bounds
                        .iter()
                        .enumerate()
                        .all(|(i, n)| n.as_i64().ok() == Some(i64::from(key[i / 2]))))
            }
            Opacity::Soft(mask) => {
                let stream = source
                    .get_object(image.dict.get(b"SMask")?.as_reference()?)?
                    .as_stream()?;
                ensure!(
                    dimensions(&stream.dict, w, h)
                        && !stream.dict.has(b"SMask")
                        && !stream.dict.has(b"Mask")
                );
                embedded(stream, w, h, 1, mask)
            }
        }
    })?;
    drop((original, opacity));
    let (w, h) = (replacement.info().width, replacement.info().height);
    if resized {
        dict.set("Width", w);
        dict.set("Height", h);
    }
    let (color, opacity) = split_png(replacement, colors, direct_key)?;
    dict.remove(b"Mask");
    dict.remove(b"SMask");
    match opacity {
        Opacity::Flat => {}
        Opacity::Key(key) => {
            let bounds: Vec<lopdf::Object> =
                key.into_iter().flat_map(|n| [n.into(), n.into()]).collect();
            dict.set("Mask", bounds);
        }
        Opacity::Soft(mask) => {
            // Do not overwrite a mask that other images might share.
            let plane = dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => w,
                "Height" => h, "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray",
            };
            let id = pdf.new_document.add_object(Stream::new(plane, mask));
            dict.set("SMask", id);
        }
    }
    pdf.new_document.set_object(id, raw(dict, color));
    Ok(())
}

// Only one baseline JFIF scan. Require byte-identical tables, density,
// sampling and dimensions. Decline EXIF, colour profiles and progressive scans.
fn header(bytes: &[u8]) -> Result<(&[u8], u32, u32)> {
    ensure!(bytes.starts_with(b"\xff\xd8\xff\xe0\0\x10JFIF\0") && bytes.ends_with(b"\xff\xd9"));
    let mut rest = bytes.get(20..).context("JFIF")?;
    let mut frame = None;
    loop {
        let &[0xff, tag, hi, lo, ..] = rest else {
            anyhow::bail!("JPEG marker")
        };
        let end = 2 + usize::from(u16::from_be_bytes([hi, lo]));
        ensure!(4 <= end && end <= rest.len());
        match tag {
            0xc0 => {
                ensure!(frame.is_none() && end == 19 && rest[4] == 8 && rest[9] == 3);
                let size = |i: usize| u32::from(u16::from_be_bytes([rest[i], rest[i + 1]]));
                frame = Some((size(7), size(5)));
            }
            0xdb | 0xc4 => {}
            0xda => {
                let (w, h) = frame.context("JPEG dimensions")?;
                ensure!(end == 14 && rest[4] == 3 && w > 0 && h > 0);
                let scan = rest.get(end..rest.len() - 2).context("JPEG data")?;
                ensure!(
                    !scan.is_empty()
                        && scan.last() != Some(&255)
                        && !scan.windows(2).any(|p| p[0] == 255 && p[1] != 0)
                );
                return Ok((&bytes[..bytes.len() - rest.len() + end], w, h));
            }
            _ => anyhow::bail!("JPEG marker"),
        }
        rest = &rest[end..];
    }
}

fn update_jpeg(
    pdf: &mut IncrementalDocument,
    repaged: bool,
    before: &[u8],
    after: &[u8],
    id: lopdf::ObjectId,
) -> Result<()> {
    let (a, w, h) = header(before)?;
    let (b, nw, nh) = header(after)?;
    // Quality and sampling tables may change. If the dimensions change,
    // require explicit dpi in both files and the same physical rectangle.
    if repaged {
        ensure!(a[..13] == b[..13]);
    } else if (w, h) != (nw, nh) {
        ensure!(
            a[13] == 1
                && b[13] == 1
                && u64::from(w) * u64::from(nh) == u64::from(h) * u64::from(nw)
        );
        for (p, q, i) in [(w, nw, 14), (h, nh, 16)] {
            let dpi = |s: &[u8]| u32::from(u16::from_be_bytes([s[i], s[i + 1]]));
            let (m, n) = (dpi(a), dpi(b));
            ensure!(
                m > 1
                    && n > 1
                    && u64::from(p) * u64::from(n) == u64::from(q) * u64::from(m)
                    && f64::from(p) * 72.27 / f64::from(m) == f64::from(q) * 72.27 / f64::from(n)
            );
        }
    } else {
        ensure!(a[..20] == b[..20]);
    }
    let mut dict = locate(pdf.get_prev_documents(), id, w, h, |image| {
        Ok(image.content == before)
    })?;
    ensure!(
        dict.get(b"Filter")?.as_name()? == b"DCTDecode"
            && dict.get(b"ColorSpace")?.as_name()? == b"DeviceRGB"
            && dict.get(b"BitsPerComponent")?.as_i64()? == 8
            && !dict.has(b"Mask")
            && !dict.has(b"SMask")
            && !dict.has(b"Decode")
            && !dict.has(b"DecodeParms")
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(after), image::ImageFormat::Jpeg);
    reader.limits(crate::platform::image_limits());
    let decoded = reader.decode()?;
    ensure!(decoded.width() == nw && decoded.height() == nh);
    if (w, h) != (nw, nh) {
        dict.set("Width", nw);
        dict.set("Height", nh);
    }
    pdf.new_document
        .set_object(id, Stream::new(dict, after.to_vec()));
    Ok(())
}

fn bounded(path: &Path) -> Option<Vec<u8>> {
    Edition::check_pdf_memory(path).ok()?;
    let file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut data = Vec::new();
    data.try_reserve_exact(usize::try_from(len).ok()?).ok()?;
    file.take(len.checked_add(1)?).read_to_end(&mut data).ok()?;
    (data.len() as u64 == len).then_some(data)
}
// The new page stream is emitted by the same native engine, with one
// newly named graphic. Keep the old PDF and resources immutable.
pub(crate) struct Placement {
    pub(super) view: Option<super::edition::View>,
    pub(super) stream: lopdf::ObjectId,
    pub(super) data: Vec<u8>,
}

impl Replacement {
    pub(super) fn read(
        base: Arc<Inputs>,
        before: &Path,
        after: &Path,
        file: &Path,
        record: &Path,
    ) -> Option<Self> {
        let target = origin::Target::read(file, record, &base)?;
        // Read the mirror before the compiler receives the new version.
        let before = bounded(before)?;
        let after = bounded(after)?;
        (before != after).then_some(Self {
            base,
            target: Arc::new(target),
            before: Arc::new(before),
            after: Arc::new(after),
        })
    }

    // An interrupted pass no longer has the accepted image in its
    // mirror. Keep the verified object binding and the original bytes.
    pub(super) fn update(mut self, root: &Path, from: &Inputs, to: &Inputs) -> Option<Self> {
        let file = to.replaced_picture(&self.base)?;
        if from.replaced_picture(&self.base) != Some(file) {
            return None;
        }
        self.after = Arc::new(bounded(&root.join(file))?);
        (self.before != self.after).then_some(self)
    }

    // The user may export another chart while Poppler renders this one.
    // Coalesce one intervening write against the original PDF. A continuous
    // stream of changes goes through the normal revision checks instead.
    pub fn current(
        mut self,
        doc: &Edition,
        page: usize,
        proof: &ColorImage,
        (root, main): (&Path, &Path),
        inputs: Arc<Inputs>,
        mut layout: Option<impl FnMut(&Self) -> Option<Placement>>,
    ) -> Result<(Arc<Inputs>, ColorImage)> {
        let mut draw = |chart: &Self| -> Result<ColorImage> {
            match chart.raster(doc, page, proof, None) {
                Ok(image) => Ok(image),
                Err(e) => {
                    let Some(reshape) = layout.as_mut() else {
                        return Err(e);
                    };
                    ensure!(chart.resized().is_some());
                    let page_stream = reshape(chart).context("no layout")?;
                    chart.raster(doc, page, proof, Some(page_stream))
                }
            }
        };
        let image = draw(&self)?;
        let latest = Inputs::read(root, main)?;
        if latest == *inputs {
            return Ok((inputs, image));
        }
        self = self
            .update(root, &inputs, &latest)
            .context("changed project")?;
        let image = draw(&self)?;
        ensure!(Inputs::read(root, main)? == latest);
        Ok((Arc::new(latest), image))
    }

    // If physical geometry changed, the old crop is no longer sufficient.
    // Only the validated replacement enters the private article job.
    fn resized(&self) -> Option<()> {
        let different = if self.before.starts_with(b"\xff\xd8") {
            let (a, w, h) = header(&self.before).ok()?;
            let (b, x, y) = header(&self.after).ok()?;
            (w, h, &a[13..18]) != (x, y, &b[13..18])
        } else {
            let shape = |bytes: &[u8]| {
                let reader = png(bytes).ok()?;
                let info = reader.info();
                Some((
                    info.width,
                    info.height,
                    info.pixel_dims.map(|p| (p.xppu, p.yppu, p.unit as u8)),
                ))
            };
            shape(&self.before)? != shape(&self.after)?
        };
        different.then_some(())
    }

    fn raster(
        &self,
        doc: &Edition,
        page: usize,
        proof: &ColorImage,
        placement: Option<Placement>,
    ) -> Result<ColorImage> {
        ensure!(Arc::ptr_eq(&self.base, &doc.inputs));
        Edition::check_pdf_memory(&doc.pdf)?;
        let mut pdf = IncrementalDocument::load(&doc.pdf)?;
        let ids = self.target.images(pdf.get_prev_documents(), page)?;
        let repaged = placement.is_some();
        let mut ready = None;
        if let Some(chart) = placement {
            ensure!(ids.len() == 1);
            ready = chart.view;
            let original = pdf.get_prev_documents();
            let sheet = original.page_iter().nth(page).context("page")?;
            ensure!(original.get_page_contents(sheet).last() == Some(&chart.stream));
            pdf.new_document.set_object(
                chart.stream,
                Stream::new(lopdf::Dictionary::new(), chart.data),
            );
        }
        for id in ids {
            if self.before.starts_with(b"\xff\xd8") {
                update_jpeg(&mut pdf, repaged, &self.before, &self.after, id)?;
            } else {
                update_png(&mut pdf, repaged, &self.before, &self.after, id)?;
            }
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("preview.pdf");
        if let Some(view) = ready {
            let mut bytes = Vec::new();
            pdf.save_to(&mut bytes)?;
            if let Ok(image) = view.draw(&bytes) {
                return Ok(image);
            }
            fs::write(&path, bytes)?;
        } else {
            pdf.save(&path)?;
        }
        let p = &doc.pages[page];
        let area = p
            .paint
            .get()
            .filter(|_| !repaged)
            .and_then(|paint| paint.picture_region(p.size, proof.size));
        let image = Edition::raster_area(&path, page, &AtomicBool::new(false), area)?;
        let Some([x, y, w, h]) = area else {
            return Ok(image);
        };
        ensure!(image.size == [w, h]);
        let mut next = proof.clone();
        for (i, row) in image.pixels.chunks_exact(w).enumerate() {
            let start = (i + y) * proof.width() + x;
            next.pixels[start..start + w].copy_from_slice(row);
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_size_png_and_jpeg_headers_are_eligible() -> Result<()> {
        let mut bytes = Vec::new();
        let (w, h) = (4096, 2304);
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let len = (w * h * 3) as usize;
        encoder.write_header()?.write_image_data(&vec![0; len])?;
        assert_eq!(pixels(png(&bytes)?)?.len(), len);
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode(
            &[0; 36],
            4,
            3,
            image::ExtendedColorType::Rgb8,
        )?;
        let i = jpeg.windows(2).position(|p| p == [255, 192]).unwrap();
        jpeg[i + 5..i + 7].copy_from_slice(&(h as u16).to_be_bytes());
        jpeg[i + 7..i + 9].copy_from_slice(&(w as u16).to_be_bytes());
        let (_, x, y) = header(&jpeg)?;
        assert_eq!((x, y), (w, h));
        Ok(())
    }

    #[test]
    fn keep_alpha_separate_and_require_complete_jfif() -> Result<()> {
        let data = vec![1, 2, 3, 0, 4, 5, 6, 128, 7, 8, 9, 255];
        assert_eq!(
            planes(data, 3, true),
            (vec![1, 2, 3, 4, 5, 6, 7, 8, 9], Some(vec![0, 128, 255]))
        );
        assert_eq!(
            planes(vec![1, 2, 3, 4], 1, true),
            (vec![1, 3], Some(vec![2, 4]))
        );
        let mut file = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut file).encode(
            &[42; 36],
            4,
            3,
            image::ExtendedColorType::Rgb8,
        )?;
        let (prefix, w, h) = header(&file)?;
        assert_eq!((w, h), (4, 3));
        let mut changed = file.clone();
        changed[15] ^= 1;
        assert_ne!(prefix, header(&changed)?.0);
        for n in 0..file.len() {
            assert!(header(&file[..n]).is_err());
        }
        changed[21] = 0xe1;
        assert!(header(&changed).is_err());
        Ok(())
    }
}
