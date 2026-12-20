//! Reuse the color and opacity samples, never the composited rectangle.
//! Text and other marks can still change underneath a transparent plot.
use super::*;

#[derive(Default)]
pub(in super::super) struct Cache(Mutex<Option<Job>>);

struct Job {
    page: usize,
    stop: Arc<AtomicBool>,
    result: Arc<OnceLock<Option<Plot>>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

struct Plot {
    id: ObjectId,
    size: Size,
    placement: Placement,
    rgb: Stream,
    mask: Stream,
}

impl Warm {
    // One page of one edition. Never wait for the reduction on the UI or
    // the proof thread. The original full-size planes remain available.
    pub(crate) fn prepare_image(&self, page: usize, base: &Arc<ColorImage>) {
        // The private renderer retains both planes as it paints the page.
        #[cfg(windows)]
        if crate::typeset::texlive::rasterizer().is_some() {
            return;
        }
        let Some(doc) = self.doc.upgrade() else {
            return;
        };
        if !doc.recorded_png.values().any(Option::is_some) {
            return;
        }
        let mut slot = self.scaled.0.lock().unwrap();
        if slot.as_ref().is_some_and(|job| job.page == page) {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let result = Arc::new(OnceLock::new());
        *slot = Some(Job {
            page,
            stop: stop.clone(),
            result: result.clone(),
        });
        let base = base.clone();
        thread::spawn(move || {
            let plot = prepare(&doc, page, &base, &stop);
            #[cfg(test)]
            if let Err(e) = &plot {
                eprintln!("image reduction: {e:#}");
            }
            let _ = result.set(plot.ok());
        });
    }

    #[cfg(test)]
    pub(in crate::typeset::edition::standby) fn wait_for_image(&self) {
        let result = self
            .scaled
            .0
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .result
            .clone();
        assert!(result.wait().is_some());
    }
}

impl Cache {
    pub(super) fn lookup(
        &self,
        draft: &Document,
        page: usize,
        id: ObjectId,
        old: ObjectId,
        size: Size,
    ) -> Option<(Stream, Stream)> {
        let result = self
            .0
            .lock()
            .ok()?
            .as_ref()
            .filter(|job| job.page == page)?
            .result
            .clone();
        let plot = result.get()?.as_ref()?;
        if (plot.id, plot.size) != (old, size) || placement(draft, page, id).ok()? != plot.placement
        {
            return None;
        }
        #[cfg(test)]
        eprintln!("standby: reused image samples on page {}", page + 1);
        Some((plot.rgb.clone(), plot.mask.clone()))
    }
}

#[derive(PartialEq)]
struct Placement {
    paper: [f32; 2],
    name: Vec<u8>,
    prefix: Vec<u8>,
    pixels: [usize; 2],
}

// Estimate the device extent for a directly placed, axis-aligned image.
// For reuse require the same resource name and original instructions up
// to the last draw. Rounded matrix coordinates alone are not a key.
fn placement(doc: &Document, page: usize, id: ObjectId) -> Result<Placement> {
    let key = doc.page_iter().nth(page).context("page")?;
    let sheet = doc.get_dictionary(key)?;
    let mut node = sheet;
    let mut parents = std::collections::HashSet::new();
    loop {
        ensure!(!node.has(b"Rotate") && !node.has(b"UserUnit"));
        let Ok(parent) = node.get(b"Parent") else {
            break;
        };
        let parent = parent.as_reference()?;
        ensure!(parents.insert(parent));
        node = doc.get_dictionary(parent)?;
    }
    let [x, y, w, h] = sheet.get(b"MediaBox")?.as_array()?.as_slice() else {
        anyhow::bail!("page box")
    };
    ensure!(x.as_float()? == 0. && y.as_float()? == 0.);
    let paper = [w.as_float()?, h.as_float()?];
    let top = f64::from(paper[1]);
    let scale = Edition::RASTER_EDGE as f64 / f64::from(paper[0].max(paper[1]));
    let res = doc.get_dict_in_dict(sheet, b"Resources")?;
    let objects = doc.get_dict_in_dict(res, b"XObject")?;
    let mut name = None;
    for (k, v) in objects.iter() {
        let target = v.as_reference()?;
        ensure!(
            doc.get_object(target)?
                .as_stream()?
                .dict
                .get(b"Subtype")?
                .as_name()?
                == b"Image"
        );
        if target == id {
            ensure!(name.replace(k.clone()).is_none());
        }
    }
    let name = name.context("indirect image")?;
    let mut prefix = doc.get_page_content(key)?;
    let mut stack = Vec::new();
    let mut matrix = Some((1., 1., 0., 0.));
    let mut pixels = None;
    for op in lopdf::content::Content::decode_strict(&prefix)?.operations {
        match op.operator.as_str() {
            "q" => stack.push(matrix),
            "Q" => matrix = stack.pop().context("graphics stack")?,
            "cm" => {
                let [a, b, c, d, e, f] = op.operands.as_slice() else {
                    anyhow::bail!("matrix")
                };
                let val = |n: &lopdf::Object| n.as_float().map(f64::from);
                matrix = if let Some((x, y, tx, ty)) = matrix
                    && val(b)? == 0.
                    && val(c)? == 0.
                {
                    Some((x * val(a)?, y * val(d)?, tx + x * val(e)?, ty + y * val(f)?))
                } else {
                    None
                };
            }
            "Do" if op.operands.first().context("image")?.as_name()? == name => {
                let (w, h, x, y) = matrix.context("rotation")?;
                ensure!(w > 0. && h > 0.);
                let span =
                    |a: f64, b: f64| ((b * scale).floor() + 1. - (a * scale).floor()) as usize;
                let size = [span(x, x + w), span(top - y - h, top - y)];
                ensure!(size.iter().all(|&n| n > 0 && n <= Edition::RASTER_EDGE + 1));
                ensure!(pixels.replace(size).is_none_or(|old| old == size));
            }
            _ => {}
        }
    }
    prefix.truncate(
        prefix
            .windows(2)
            .rposition(|s| s == b"Do")
            .context("no draw")?
            + 2,
    );
    Ok(Placement {
        paper,
        name,
        prefix,
        pixels: pixels.context("unused image")?,
    })
}

fn prepare(doc: &Edition, page: usize, base: &ColorImage, stop: &AtomicBool) -> Result<Plot> {
    ensure!(!stop.load(Ordering::Relaxed));
    let pictures = doc.page_pictures(page);
    let masked = &doc.png_pages.get().context("missing image index")?.masked;
    let (id, size) = pictures
        .iter()
        .copied()
        .filter(|(id, _)| masked.contains(id))
        .max_by_key(|(_, (w, h))| u64::from(*w) * u64::from(*h))
        .context("no bound image")?;
    ensure!(!stop.load(Ordering::Relaxed));
    Edition::check_pdf_memory(&doc.pdf)?;
    let mut job = lopdf::IncrementalDocument::load(&doc.pdf)?;
    let old = job.get_prev_documents();
    let placement = placement(old, page, id)?;
    let [w, h] = placement.pixels;
    ensure!(w < size.0 as usize && h < size.1 as usize);
    let (rgb, mask) = planes(old, id, size)?;
    let rgb = reduce::<3>(rgb, size, placement.pixels, stop)?;
    let mask = reduce::<1>(mask, size, placement.pixels, stop)?;
    // Calibrate against the installed renderer and the actual whole page.
    let mut image = rgb.clone();
    image
        .dict
        .set("SMask", job.new_document.add_object(mask.clone()));
    job.new_document.set_object(id, image);
    let dir = tempdir()?;
    let test = dir.path().join("page.pdf");
    job.save(&test)?;
    ensure!(
        Edition::raster_pdf(&test, page, stop)? == *base,
        "different pixels"
    );
    Ok(Plot {
        id,
        size,
        placement,
        rgb,
        mask,
    })
}

// Integer box boundaries and a 23-bit reciprocal reproduce the rounding
// of Splash's downsampling filter. Accumulate one row of column sums.
fn reduce<const C: usize>(
    mut plane: Stream,
    size: Size,
    [w, h]: [usize; 2],
    stop: &AtomicBool,
) -> Result<Stream> {
    let (a, b) = (size.0 as usize, size.1 as usize);
    let unit = 1usize << 23;
    let mut data = flate2::read::ZlibDecoder::new(plane.content.as_slice());
    let mut out = Vec::with_capacity(w * h * C);
    let columns = a.checked_mul(C).context("row width")?;
    let mut line = Vec::new();
    let mut sums = Vec::new();
    line.try_reserve_exact(columns)?;
    sums.try_reserve_exact(columns)?;
    line.resize(columns, 0u8);
    sums.resize(columns, 0u32);
    let mut top = 0;
    for y in 1..=h {
        sums.fill(0);
        let bottom = y * b / h;
        for _ in top..bottom {
            ensure!(!stop.load(Ordering::Relaxed));
            data.read_exact(&mut line)?;
            for (sum, &byte) in sums.iter_mut().zip(&line) {
                // A sum can overflow only where Splash's integer reciprocal
                // has already rounded to zero.
                *sum = sum.wrapping_add(u32::from(byte));
            }
        }
        let mut left = 0;
        for x in 1..=w {
            let right = x * a / w;
            let weight = (unit / ((bottom - top) * (right - left))) as u32;
            let mut total = [0u32; C];
            for px in sums[left * C..right * C].as_chunks::<C>().0 {
                for k in 0..C {
                    total[k] = total[k].wrapping_add(px[k]);
                }
            }
            out.extend(total.map(|s| ((s * weight) >> 23) as u8));
            left = right;
        }
        top = bottom;
    }
    ensure!(data.read(&mut [0])? == 0);
    plane.dict.remove(b"Filter");
    plane.dict.remove(b"SMask");
    plane.dict.set("Width", w as i64);
    plane.dict.set("Height", h as i64);
    plane.set_content(out);
    Ok(plane)
}
