//! Omit expensive pixels in the disposable pass only. A surrogate has the
//! original geometry. Restore marked image planes or withhold the page.
use super::*;
use crate::typeset::picture::png_decoder;
use lopdf::{Document, ObjectId, Stream, dictionary};
use std::io::{BufReader, Read};

pub(super) mod reduced;

type Size = (u32, u32);

pub(super) struct Omitted {
    name: PathBuf,
    pub(super) size: Size,
    // The marker is the exact IDAT emitted by the private PNG encoder.
    original: Option<(Original, Vec<u8>)>,
}

enum Original {
    Printed(ObjectId),
    #[cfg(windows)]
    Linked {
        id: ObjectId,
        alpha: bool,
    },
    Input {
        path: tempfile::TempPath,
        keyed: bool,
    },
}

// Follow the page's own resources and nested forms. Track indirect objects
// once per page, even when many placements share the same form or font.
fn images(doc: &Document, page: usize) -> Result<Vec<(ObjectId, Size)>> {
    let id = doc.page_iter().nth(page).context("page")?;
    page_images(doc, id)
}

fn page_images(doc: &Document, id: ObjectId) -> Result<Vec<(ObjectId, Size)>> {
    use lopdf::Object;
    ensure!(!doc.is_encrypted() && !doc.trailer.has(b"Prev") && !doc.trailer.has(b"XRefStm"));
    let root = doc.get_dictionary(id)?;
    root.get_deref(b"Resources", doc)?.as_dict()?;
    // Hyperlinks can point back to the whole page tree. Do not cross those
    // edges, but reject annotations with their own appearance streams.
    if root.has(b"Annots") {
        for a in root.get_deref(b"Annots", doc)?.as_array()? {
            let d = doc.dereference(a)?.1.as_dict()?;
            ensure!(d.get(b"Subtype")?.as_name()? == b"Link" && !d.has(b"AP"));
        }
    }
    let mut pending: Vec<_> = root
        .iter()
        .filter_map(|(k, v)| (k != b"Parent" && k != b"Annots").then_some(v))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let mut sizes = Vec::new();
    while let Some(value) = pending.pop() {
        match value {
            Object::Array(items) => pending.extend(items),
            Object::Dictionary(dict) => pending.extend(dict.iter().map(|(_, v)| v)),
            Object::Stream(s) => pending.extend(s.dict.iter().map(|(_, v)| v)),
            Object::Reference(id) if seen.insert(*id) => {
                let object = doc.objects.get(id).context("missing page resource")?;
                if let Object::Stream(s) = object
                    && s.dict.has(b"Subtype")
                    && s.dict.get_deref(b"Subtype", doc)?.as_name()? == b"Image"
                {
                    let dim = |k: &[u8]| -> Result<u32> {
                        Ok(s.dict.get_deref(k, doc)?.as_i64()?.try_into()?)
                    };
                    sizes.push((*id, (dim(b"Width")?, dim(b"Height")?)));
                }
                pending.push(object);
            }
            _ => {}
        }
    }
    Ok(sizes)
}

impl Edition {
    pub(in crate::typeset::edition) fn index_pictures(&self, doc: &Document, pages: &[ObjectId]) {
        let _ = self.png_pages.set(PictureIndex {
            pages: pages
                .iter()
                .map(|&id| page_images(doc, id).unwrap_or_default())
                .collect(),
            masked: self
                .recorded_png
                .values()
                .flatten()
                .copied()
                .filter(|&id| {
                    doc.get_object(id)
                        .and_then(|o| o.as_stream())
                        .is_ok_and(|s| s.dict.has(b"SMask"))
                })
                .collect(),
        });
    }

    pub(super) fn page_pictures(&self, page: usize) -> &[(ObjectId, Size)] {
        if self.recorded_png.is_empty() {
            return &[];
        }
        if self.png_pages.get().is_none() {
            self.links();
        }
        self.png_pages
            .get()
            .and_then(|index| index.pages.get(page))
            .map_or(&[], Vec::as_slice)
    }
}

// Rasterization still reads the immutable file. Retain only the graph of
// dictionaries and references needed for subsequent page checks.
fn index(pdf: &Path) -> Result<Document> {
    Edition::check_pdf_memory(pdf)?;
    let mut doc = Document::load(pdf)?;
    for object in doc.objects.values_mut() {
        if let Ok(s) = object.as_stream_mut() {
            s.content = Vec::new();
        }
    }
    Ok(doc)
}

pub(super) fn suitable(text: &str) -> bool {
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

pub(super) fn header(file: &Path) -> Option<png::Info<'static>> {
    let mut decoder = png_decoder(BufReader::new(fs::File::open(file).ok()?));
    decoder.set_ignore_iccp_chunk(true);
    let data = decoder.read_info().ok()?;
    let info = data.info();
    info.animation_control.is_none().then(|| info.clone())
}

// The temporary 1-bit image consists entirely of zero filter and sample
// bytes. A sync flush gives an independent byte-aligned DEFLATE block.
// Encode one block per proof, even if the original images span gigapixels.
fn blank_stream(bytes: u64, marked: bool, block: &mut Vec<u8>) -> Result<Vec<u8>> {
    use flate2::{Compression, write::DeflateEncoder};
    static ZERO: [u8; 65536] = [0; 65536];
    let mut out = vec![0x78, 0x01];
    if marked {
        // RFC 1951 §3.2.4. Store the identifier in ignored padding bits
        // of empty stored blocks. Even a single-pixel image stays blank.
        for byte in uuid::Uuid::new_v4().into_bytes() {
            for bits in [byte & 0xf0, byte << 4] {
                out.extend_from_slice(&[bits, 0, 0, 255, 255]);
            }
        }
    }
    let repeats = usize::try_from(bytes / ZERO.len() as u64)?;
    if repeats != 0 {
        if block.is_empty() {
            let mut z = DeflateEncoder::new(Vec::new(), Compression::best());
            z.write_all(&ZERO)?;
            z.flush()?;
            block.extend_from_slice(z.get_ref());
        }
        out.try_reserve(repeats.checked_mul(block.len()).context("PNG dimensions")?)?;
        for _ in 0..repeats {
            out.extend_from_slice(block);
        }
    }
    let mut z = DeflateEncoder::new(out, Compression::fast());
    z.write_all(&ZERO[..(bytes % ZERO.len() as u64) as usize])?;
    let mut out = z.finish()?;
    // Adler-32 of n zero bytes has sums 1 and n modulo 65521.
    out.extend_from_slice(&(((bytes % 65521) as u32) << 16 | 1).to_be_bytes());
    Ok(out)
}

// Only the physical geometry is needed until we render a real page.
fn blank_png(
    writer: impl Write,
    info: &png::Info<'_>,
    marked: bool,
    block: &mut Vec<u8>,
) -> Result<Vec<u8>> {
    let (w, h) = info.size();
    let bytes = (u64::from(w).div_ceil(8) + 1) * u64::from(h);
    let marker = blank_stream(bytes, marked, block)?;
    // Keep density and orientation, without attaching colour profiles to gray.
    let mut blank = png::Info::with_size(w, h);
    blank.bit_depth = png::BitDepth::One;
    blank.pixel_dims = info.pixel_dims;
    blank.exif_metadata = info.exif_metadata.as_deref().map(Into::into);
    let mut out = png::Encoder::with_info(writer, blank)?.write_header()?;
    out.write_chunk(png::chunk::IDAT, &marker)?;
    out.finish()?;
    Ok(marker)
}

// These files belong only to the literal article's placement pass. Its page
// commands reference the real image in the temporary PDF increment.
pub(in crate::typeset) fn write_layout(mut file: impl Write, bytes: &[u8]) -> Result<()> {
    if bytes.starts_with(b"\xff\xd8") {
        file.write_all(bytes)?;
    } else {
        let reader = png_decoder(std::io::Cursor::new(bytes)).read_info()?;
        blank_png(file, reader.info(), false, &mut Vec::new())?;
    }
    Ok(())
}

// A spare preamble can be consumed or retired on every keystroke. Write
// the lightweight image directly, without first copying the full raster.
pub(super) fn mirror(
    inputs: &Inputs,
    names: &Recorded,
    root: &Path,
    work: &Path,
    opening: bool,
    stop: &AtomicBool,
) -> Result<Vec<Omitted>> {
    let mut changed = Vec::new();
    let omit = !names.is_empty() && inputs.texts.values().all(|v| suitable(v));
    #[cfg(windows)]
    let linked = omit && !opening && crate::typeset::texlive::rasterizer().is_some();
    let mut block = Vec::new();
    inputs.mirror_while(
        root,
        work,
        None,
        || !stop.load(Ordering::Relaxed),
        |name, source, target| {
            let Some(object) = names.get(name).filter(|_| omit) else {
                return Inputs::copy_asset(source, target);
            };
            let Some(info) = header(source) else {
                return Inputs::copy_asset(source, target);
            };
            let mark = info.bit_depth != png::BitDepth::Sixteen;
            let original = if opening && mark {
                // The cover outlives its mirror and must keep its own snapshot.
                let stored = tempfile::NamedTempFile::new()?.into_temp_path();
                Inputs::copy_asset(source, &stored)?;
                Some(Original::Input {
                    path: stored,
                    keyed: info.trns.is_some(),
                })
            } else {
                match info.color_type {
                    #[cfg(windows)]
                    png::ColorType::Rgba if linked && mark => {
                        object.map(|id| Original::Linked { id, alpha: true })
                    }
                    png::ColorType::Rgba if mark => object.map(Original::Printed),
                    #[cfg(windows)]
                    png::ColorType::Rgb | png::ColorType::Grayscale
                        if linked
                            && info.bit_depth == png::BitDepth::Eight
                            && info.trns.is_none() =>
                    {
                        object.map(|id| Original::Linked { id, alpha: false })
                    }
                    _ => None,
                }
            };
            let marker = blank_png(
                &mut fs::File::create_new(target)?,
                &info,
                original.is_some(),
                &mut block,
            )?;
            changed.push(Omitted {
                name: name.to_owned(),
                size: info.size(),
                original: original.map(|id| (id, marker)),
            });
            Ok(())
        },
    )?;
    for name in names.keys() {
        ensure!(!stop.load(Ordering::Relaxed));
        ensure!(inputs.asset_current(name, root)?, "figure changed");
    }
    Ok(changed)
}

// When the target page becomes known, put back any image we cannot
// restore by identity. The new PDF still decides what can be displayed.
pub(super) fn restore(
    changed: &mut Vec<Omitted>,
    inputs: &Inputs,
    root: &Path,
    work: &Path,
    visible: Option<&[(ObjectId, Size)]>,
    stop: &AtomicBool,
) -> Result<()> {
    // A real image can have the dimensions of a placeholder. Restore the
    // whole size group when any member cannot be identified by its marker.
    let unbound: std::collections::HashSet<_> = changed
        .iter()
        .filter(|image| image.original.is_none())
        .map(|image| image.size)
        .collect();
    for image in std::mem::take(changed) {
        ensure!(!stop.load(Ordering::Relaxed));
        if let Some(visible) = visible
            && (!unbound.contains(&image.size)
                || !visible.iter().any(|(_, dim)| *dim == image.size))
        {
            changed.push(image);
        } else {
            Inputs::copy_asset(&root.join(&image.name), &work.join(&image.name))?;
            ensure!(inputs.asset_current(&image.name, root)?, "figure changed");
        }
    }
    #[cfg(test)]
    if !changed.is_empty() {
        eprintln!("off-page images: {}", changed.len());
    }
    Ok(())
}

fn entering(doc: &Document, page: usize, changed: &[Omitted]) -> Result<Vec<(ObjectId, Size)>> {
    let mut found = images(doc, page)?;
    found.retain(|(_, size)| changed.iter().any(|f| f.size == *size));
    Ok(found)
}

#[cfg(any(windows, test))]
pub(super) fn checker(pdf: &Path) -> Result<impl Fn(usize, &[Omitted]) -> Result<()> + use<>> {
    let doc = index(pdf)?;
    Ok(move |page: usize, changed: &[Omitted]| {
        ensure!(
            entering(&doc, page, changed)?.is_empty(),
            "image entered page"
        );
        Ok(())
    })
}

// Only copy self-contained raw Flate planes. Never carry references to the
// old PDF into the new one. The opacity plane gets a fresh object number.
fn plane(doc: &Document, id: ObjectId, (w, h): Size, rgb: bool) -> Result<Stream> {
    let stream = doc.get_object(id)?.as_stream()?;
    let d = &stream.dict;
    let color: &[u8] = if rgb { b"DeviceRGB" } else { b"DeviceGray" };
    ensure!(
        d.len() == 8 + usize::from(rgb)
            && d.has_type(b"XObject")
            && d.get(b"Subtype")?.as_name()? == b"Image"
            && d.get(b"ColorSpace")?.as_name()? == color
            && d.get(b"Width")?.as_i64()? == i64::from(w)
            && d.get(b"Height")?.as_i64()? == i64::from(h)
            && d.get(b"BitsPerComponent")?.as_i64()? == 8
            && d.get(b"Filter")?.as_name()? == b"FlateDecode"
            && d.get(b"Length")?.as_i64()? == stream.content.len() as i64
            && d.has(b"SMask") == rgb,
        "unsupported image plane"
    );
    Ok(stream.clone())
}

fn planes(doc: &Document, id: ObjectId, size: Size) -> Result<(Stream, Stream)> {
    let image = plane(doc, id, size, true)?;
    let mask = plane(doc, image.dict.get(b"SMask")?.as_reference()?, size, false)?;
    Ok((image, mask))
}

fn input_planes(
    path: &Path,
    (w, h): Size,
    keyed: bool,
    stop: &AtomicBool,
) -> Result<(Stream, Option<Stream>)> {
    use lopdf::Object;
    use png::ColorType::*;
    #[cfg(test)]
    let start = Instant::now();
    let mut decoder = png_decoder(BufReader::new(fs::File::open(path)?));
    decoder.set_ignore_iccp_chunk(true);
    if keyed {
        // pdfTeX expands tRNS to samples and a separate opacity stream.
        decoder.set_transformations(png::Transformations::EXPAND);
    }
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let (color, depth) = reader.output_color_type();
    ensure!(info.size() == (w, h) && depth != png::BitDepth::Sixteen);
    let space = match color {
        Rgb | Rgba => Object::from("DeviceRGB"),
        Grayscale | GrayscaleAlpha => Object::from("DeviceGray"),
        Indexed => {
            let palette = info.palette.as_deref().context("palette")?;
            ensure!(!palette.is_empty() && palette.len() % 3 == 0 && palette.len() <= 768);
            Object::Array(vec![
                "Indexed".into(),
                "DeviceRGB".into(),
                (palette.len() as i64 / 3 - 1).into(),
                Object::String(palette.to_vec(), lopdf::StringFormat::Hexadecimal),
            ])
        }
    };
    let bytes = reader.output_buffer_size().context("image too large")?;
    // Poppler scans the complete raw stream even when displaying a tiny plot.
    // Deflate while decoding so a new turn can stop at the next row.
    let plane = || flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut rgb = plane();
    let mut alpha = matches!(color, Rgba | GrayscaleAlpha).then(plane);
    let (mut colors, mut opacity) = (Vec::new(), Vec::new());
    let mut encode = |row: &[u8]| -> Result<()> {
        ensure!(!stop.load(Ordering::Relaxed));
        if let Some(mask) = &mut alpha {
            colors.clear();
            opacity.clear();
            let stride = color.samples();
            for pixel in row.chunks_exact(stride) {
                colors.extend_from_slice(&pixel[..stride - 1]);
                opacity.push(pixel[stride - 1]);
            }
            rgb.write_all(&colors)?;
            mask.write_all(&opacity)?;
        } else {
            rgb.write_all(row)?;
        }
        Ok(())
    };
    if info.interlaced {
        let mut raw = Vec::new();
        raw.try_reserve_exact(bytes)?;
        raw.resize(bytes, 0);
        let frame = reader.next_frame(&mut raw)?;
        for row in raw.chunks_exact(frame.line_size) {
            encode(row)?;
        }
    } else {
        while let Some(row) = reader.next_row()? {
            encode(row.data())?;
        }
    }
    reader.finish()?;
    let stream = |space: Object, data| {
        Stream::new(
            dictionary! {
                "Type"=>"XObject","Subtype"=>"Image","ColorSpace"=>space,
                "Width"=>i64::from(w),"Height"=>i64::from(h),"BitsPerComponent"=>depth as i64,
                "Filter"=>"FlateDecode"
            },
            data,
        )
    };
    let rgb = rgb.finish()?;
    let alpha = alpha.map(|a| a.finish()).transpose()?;
    #[cfg(test)]
    eprintln!("recovered {w}x{h} in {:?}", start.elapsed());
    Ok((
        stream(space, rgb),
        alpha.map(|a| stream("DeviceGray".into(), a)),
    ))
}

// Only the sample data and its encoding belong to the stored planes.
// graphicx can change how the current page displays the same source file.
fn attributes(marker: &Stream) -> Result<lopdf::Dictionary> {
    let mut attrs = marker.dict.clone();
    ensure!(attrs.get(b"ColorSpace")?.as_name()? == b"DeviceGray");
    ensure!(attrs.get(b"BitsPerComponent")?.as_i64()? == 1);
    for key in [
        "Type",
        "Subtype",
        "Width",
        "Height",
        "BitsPerComponent",
        "ColorSpace",
        "Filter",
        "DecodeParms",
        "Length",
    ] {
        attrs.remove(key.as_bytes());
    }
    ensure!(!attrs.has(b"SMask") && !attrs.has(b"Mask") && !attrs.has(b"ImageMask"));
    Ok(attrs)
}

pub(super) fn resolve(
    pdf: &Path,
    previous: Option<(&Path, &reduced::Cache)>,
    page: usize,
    changed: &[Omitted],
    stop: &AtomicBool,
) -> Result<(PathBuf, Option<std::process::Command>)> {
    if changed.is_empty() {
        return Ok((pdf.to_owned(), None));
    }
    ensure!(!stop.load(Ordering::Relaxed));
    Edition::check_pdf_memory(pdf)?;
    let mut job = lopdf::IncrementalDocument::load(pdf)?;
    let draft = job.get_prev_documents();
    let found = entering(draft, page, changed)?;
    if found.is_empty() {
        return Ok((pdf.to_owned(), None));
    }
    ensure!(
        changed.iter().any(|f| f.original.is_some()),
        "image entered page"
    );
    ensure!(!stop.load(Ordering::Relaxed));
    #[cfg(windows)]
    if previous.is_none() {
        use crate::platform::windows::{available_memory, free_space};
        let mut size = pdf.metadata()?.len();
        for (_, (w, h)) in &found {
            let pixels = u64::from(*w) * u64::from(*h);
            size = size.saturating_add(pixels.saturating_mul(4));
        }
        ensure!(
            available_memory().is_none_or(|n| size <= n / 4),
            "PNG page memory"
        );
        ensure!(
            free_space(pdf.parent().context("folder")?).is_none_or(|n| size <= n / 2),
            "PNG page space"
        );
    }
    let key = draft.page_iter().nth(page).context("page")?;
    let original = draft.get_dictionary(key)?;
    let resources = draft.get_dict_in_dict(original, b"Resources")?;
    let objects = draft.get_dict_in_dict(resources, b"XObject")?;
    let mut pairs = Vec::new();
    #[cfg(windows)]
    let (mut linked, mut masks) = (String::new(), String::new());
    let mut prior = None;
    let mut color = false;
    let mut indexed = false;
    let mut transparent = false;
    for (id, size) in found {
        // Replacing the marked stream by ID also restores every clipped
        // placement in a form, without changing the form's matrix or clip.
        let on_page = objects
            .iter()
            .any(|(_, v)| v.as_reference().ok() == Some(id));
        let image = draft.get_object(id)?.as_stream()?;
        let (old, _) = changed
            .iter()
            .filter(|f| f.size == size)
            .filter_map(|f| f.original.as_ref())
            .find(|(_, marker)| *marker == image.content)
            .context("unidentified image")?;
        ensure!(!stop.load(Ordering::Relaxed));
        let attrs = attributes(image)?;
        let (mut rgb, mask) = match old {
            #[cfg(windows)]
            Original::Linked { id: old, alpha } => {
                use std::fmt::Write;
                ensure!(
                    attrs
                        .iter()
                        .all(|(key, _)| matches!(key.as_slice(), b"Interpolate" | b"Decode")),
                    "custom image attributes"
                );
                let refs = if *alpha { &mut masks } else { &mut linked };
                write!(refs, "{} {} {} {} ", id.0, id.1, old.0, old.1)?;
                if *alpha && on_page {
                    color = true;
                    transparent = true;
                }
                continue;
            }
            Original::Input { path, keyed } => {
                ensure!(draft.version.parse::<f32>()? >= 1.4);
                input_planes(path, size, *keyed, stop)?
            }
            Original::Printed(old) => {
                let (previous, scaled) = previous.context("missing PDF")?;
                let (rgb, mask) = if attrs.is_empty()
                    && let Some(pair) = scaled.lookup(draft, page, id, *old, size)
                {
                    pair
                } else {
                    let source = match &prior {
                        Some(doc) => doc,
                        None => {
                            Edition::check_pdf_memory(previous)?;
                            prior.insert(Document::load(previous)?)
                        }
                    };
                    planes(source, *old, size)?
                };
                (rgb, Some(mask))
            }
        };
        if on_page {
            let space = rgb.dict.get(b"ColorSpace")?;
            color |= space.as_name().ok() != Some(b"DeviceGray");
            indexed |= space.as_array().is_ok();
            // A colour key acquires its alpha after pdfTeX has chosen the page group.
            transparent |= mask.is_some() && !matches!(old, Original::Input { keyed: true, .. });
        }
        for (key, value) in attrs {
            rgb.dict.set(key, value);
        }
        pairs.push((id, (rgb, mask)));
    }
    #[cfg(windows)]
    let renderer = if !linked.is_empty() || !masks.is_empty() {
        let (previous, _) = previous.context("missing source PDF")?;
        let mut cmd = crate::typeset::texlive::rasterizer().context("missing renderer")?;
        cmd.arg("-lowerleaf-source")
            .arg(previous)
            .arg("-lowerleaf-samples")
            .arg(previous);
        if !linked.is_empty() {
            cmd.arg("-lowerleaf-images").arg(linked);
        }
        if !masks.is_empty() {
            cmd.arg("-lowerleaf-masks").arg(masks);
        }
        Some(cmd)
    } else {
        None
    };
    #[cfg(not(windows))]
    let renderer = None;
    if pairs.is_empty() && !transparent {
        return Ok((pdf.to_owned(), renderer));
    }
    // pdfTeX requests a page group for direct transparent RGB PNGs.
    // An image used only inside a form does not request one for this page.
    let mut paper = original.clone();
    if paper.has(b"Group") {
        let group = draft.get_dict_in_dict(&paper, b"Group")?;
        ensure!(
            group.get(b"S")?.as_name()? == b"Transparency"
                && group.get(b"CS")?.as_name()? == b"DeviceRGB"
                && group.get(b"I")?.as_bool()?
                && !group.has(b"K"),
            "different page group"
        );
    } else if transparent {
        paper.set(
            "Group",
            dictionary! {"Type"=>"Group","S"=>"Transparency","CS"=>"DeviceRGB","I"=>true},
        );
    }
    if color && resources.has(b"ProcSet") {
        let mut procs = resources.get_deref(b"ProcSet", draft)?.as_array()?.clone();
        for name in ["ImageC", "ImageI"] {
            if (name == "ImageC" || indexed)
                && !procs
                    .iter()
                    .any(|v| v.as_name().ok() == Some(name.as_bytes()))
            {
                procs.push(name.into());
            }
        }
        let mut local = resources.clone();
        local.set("ProcSet", procs);
        paper.set("Resources", local);
    }
    job.new_document.set_object(key, paper);
    for (id, (mut image, mask)) in pairs {
        if let Some(mask) = mask {
            image.dict.set("SMask", job.new_document.add_object(mask));
        }
        job.new_document.set_object(id, image);
    }
    let target = pdf.with_file_name("page.pdf");
    ensure!(!stop.load(Ordering::Relaxed));
    job.save(&target)?;
    #[cfg(test)]
    eprintln!("standby: restored pictures on page {}", page + 1);
    Ok((target, renderer))
}

#[test]
fn blank_png_blocks_keep_geometry_and_distinct_ids() -> Result<()> {
    let mut block = Vec::new();
    for n in [2, 65535, 65536, 65537, 80_000_001] {
        let marked = blank_stream(n, true, &mut block)?;
        assert_ne!(marked, blank_stream(n, true, &mut block)?);
        let mut decoder = flate2::read::ZlibDecoder::new(&marked[..]);
        let mut buf = [0; 16384];
        let mut read = 0;
        loop {
            let size = decoder.read(&mut buf)?;
            if size == 0 {
                break;
            }
            assert!(buf[..size].iter().all(|x| *x == 0));
            read += size as u64;
        }
        assert_eq!(read, n);
    }
    Ok(())
}

#[test]
fn recorded_pngs_can_mix_different_image_sizes() -> Result<()> {
    let project = tempdir()?;
    let root = project.path();
    let main = Path::new("main.tex");
    fs::write(
        root.join(main),
        r"\includegraphics{panel.png}\includegraphics{chart.png}\includegraphics{plot.png}",
    )?;
    let mut names = Recorded::new();
    for (name, w, h) in [("panel.png", 256, 256), ("chart.png", 10000, 9000)] {
        // A one-bit palette keeps the large fixture small even in debug builds.
        let mut png = png::Encoder::new(fs::File::create(root.join(name))?, w, h);
        png.set_color(png::ColorType::Indexed);
        png.set_depth(png::BitDepth::One);
        png.set_palette(vec![0, 0, 0, 255, 255, 255]);
        png.write_header()?
            .write_image_data(&vec![0; (w / 8 * h) as usize])?;
        names.insert(name.into(), None);
    }
    // Even an opaque RGB plot can go through pdfTeX's row encoder.
    let mut plot = png::Encoder::new(fs::File::create(root.join("plot.png"))?, 160, 64);
    plot.set_color(png::ColorType::Rgb);
    plot.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    plot.write_header()?.write_image_data(&[0; 160 * 64 * 3])?;
    names.insert("plot.png".into(), None);
    let inputs = Inputs::read(root, main)?;
    let work = tempdir()?;
    let stop = AtomicBool::new(false);
    let mut changed = mirror(&inputs, &names, root, work.path(), false, &stop)?;
    assert_eq!(changed.len(), 3);
    for name in names.keys() {
        let original = header(&root.join(name)).unwrap();
        let blank = png::Decoder::new(BufReader::new(fs::File::open(work.path().join(name))?))
            .read_info()?;
        assert_eq!(blank.info().size(), original.size());
        assert_eq!(blank.info().color_type, png::ColorType::Grayscale);
    }
    // A new source line may inspect its inputs before including them.
    restore(&mut changed, &inputs, root, work.path(), None, &stop)?;
    assert!(changed.is_empty());
    for name in names.keys() {
        assert_eq!(
            fs::read(root.join(name))?,
            fs::read(work.path().join(name))?
        );
    }
    Ok(())
}

#[test]
fn image_checks_follow_page_resources_even_in_large_pdfs() -> Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("paper.pdf");
    for (edge, extra) in [(6000u32, 0), (8, 8300)] {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let plot = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => edge, "Height" => edge,
                "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray"
            },
            vec![67; edge as usize * edge as usize],
        ));
        let form = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Plot" => plot } }
            },
            b"/Plot Do".to_vec(),
        ));
        let draw = doc.add_object(Stream::new(dictionary! {}, b"/Fig Do".to_vec()));
        let last = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => draw,
            "Resources" => dictionary! { "XObject" => dictionary! { "Fig" => form } }
        });
        let first = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Resources" => dictionary! {},
            "Annots" => vec![dictionary! {
                "Subtype" => "Link", "Rect" => vec![1.into(), 1.into(), 5.into(), 5.into()],
                "Dest" => vec![last.into(), "Fit".into()]
            }.into()]
        });
        doc.set_object(
            pages,
            dictionary! {
                "Type" => "Pages", "Count" => 2, "Kids" => vec![first.into(), last.into()],
                "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()]
            },
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        for n in 0..extra {
            doc.add_object(n);
        }
        doc.save(&file)?;
        drop(doc);
        assert!(extra > 8192 || file.metadata()?.len() > 32 * 1024 * 1024);
        let changed = vec![Omitted {
            name: "chart.png".into(),
            size: (edge, edge),
            original: None,
        }];
        let check = checker(&file)?;
        fs::remove_file(&file)?;
        check(0, &changed)?;
        assert_eq!(
            check(1, &changed).unwrap_err().to_string(),
            "image entered page"
        );
        assert!(check(2, &changed).is_err());
    }
    Ok(())
}

#[test]
fn an_oversized_previous_pdf_is_optional_but_the_new_page_must_be_checked() -> Result<()> {
    let project = tempdir()?;
    let root = project.path();
    let name = PathBuf::from("chart.png");
    let main = Path::new("main.tex");
    fs::write(root.join(main), r"\includegraphics{chart.png}")?;
    let mut png = png::Encoder::new(fs::File::create(root.join(&name))?, 1024, 1024);
    png.set_color(png::ColorType::Rgba);
    png.write_header()?
        .write_image_data(&vec![0; 4 * 1024 * 1024])?;
    let inputs = Inputs::read(root, main)?;
    let tmp = tempdir()?;
    let work = tmp.path();
    let prior = work.join("previous.pdf");
    fs::File::create(&prior)?.set_len(33 * 1024 * 1024)?;
    let stop = AtomicBool::new(false);
    let mut changed = mirror(
        &inputs,
        &Recorded::from([(name, None)]),
        root,
        work,
        false,
        &stop,
    )?;
    let visible = index(&prior)
        .and_then(|doc| images(&doc, 0))
        .unwrap_or_default();
    restore(&mut changed, &inputs, root, work, Some(&visible), &stop)?;
    assert_eq!(changed[0].size, (1024, 1024));
    assert!(checker(&prior).is_err());
    assert!(header(&root.join("chart.png")).is_some());
    Ok(())
}
