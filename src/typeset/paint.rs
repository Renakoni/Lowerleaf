//! Which parts of the last PDF can be erased and repainted as black text on white?
//! The raster can include glyphs, rules and protected regions. Inspect
//! remaining pages via Poppler's SVG.
//! Unknown paint leaves the authoritative page visible while TeX rebuilds it.
use crate::platform::command;
use roxmltree::Node;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    path::Path,
    process::Stdio,
};

pub type Rect = [f32; 4];

mod matte;
pub(super) use matte::Paper;
pub struct Paint {
    image: Option<std::sync::Arc<Paper>>,
    blocked: Option<Vec<Rect>>,
    glyphs: Vec<[f32; 2]>,
    rules: Vec<Rect>,
    pub(super) lines: super::xdv::Lines,
}

// For a page with a caption, protect the whole figure, even transparent
// regions. Keep every invocation and its transform.
// This private copy only feeds SVG inspection. It is never displayed.
fn footprints(pdf: &Path, page: usize) -> Option<tempfile::NamedTempFile> {
    use lopdf::{IncrementalDocument, Stream, dictionary};
    super::Edition::check_pdf_memory(pdf).ok()?;
    let mut copy = IncrementalDocument::load(pdf).ok()?;
    let doc = copy.get_prev_documents();
    let sheet = doc.get_dictionary(doc.page_iter().nth(page)?).ok()?;
    let res = doc.get_dict_in_dict(sheet, b"Resources").ok()?;
    let objects = doc.get_dict_in_dict(res, b"XObject").ok()?;
    let mut outlines = Vec::new();
    for (key, reference) in objects.iter() {
        let id = reference.as_reference().ok()?;
        let form = &doc.get_object(id).ok()?.as_stream().ok()?.dict;
        let kind = form.get(b"Subtype").ok()?.as_name().ok()?;
        if kind == b"Image" && form.has(b"SMask") {
            // An image always paints a unit square. Avoid making Cairo
            // decode and encode two large planes just to measure it.
            let square = dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8
            };
            outlines.push((id, Stream::new(square, vec![191; 4])));
            continue;
        }
        if kind != b"Form" || !(form.has(b"PTEX.PageNumber") || key.starts_with(b"Fm")) {
            continue;
        }
        let [x, y, r, b] = form.get(b"BBox").ok()?.as_array().ok()?.as_slice() else {
            return None;
        };
        let (x, y, r, b) = (
            x.as_float().ok()?,
            y.as_float().ok()?,
            r.as_float().ok()?,
            b.as_float().ok()?,
        );
        if !(r > x && b > y) || [x, y, r, b].iter().any(|v| v.abs() > 100_000.) {
            return None;
        }
        let mut dict = form.clone();
        for k in ["Group", "Filter", "DecodeParms"] {
            dict.remove(k.as_bytes());
        }
        let fill = format!("0.75 g {x} {y} {} {} re f\n", r - x, b - y);
        outlines.push((id, Stream::new(dict, fill.into_bytes())));
    }
    if outlines.is_empty() {
        return None;
    }
    for (id, stream) in outlines {
        copy.new_document.set_object(id, stream);
    }
    let mut tmp = tempfile::NamedTempFile::new().ok()?;
    copy.save_to(tmp.as_file_mut()).ok()?;
    Some(tmp)
}

impl Paint {
    #[cfg(any(windows, test))]
    pub(super) fn streamed(glyphs: Vec<[f32; 2]>, rules: Vec<Rect>, blocked: Vec<Rect>) -> Self {
        Self {
            image: None,
            blocked: Some(blocked),
            glyphs,
            rules,
            lines: Default::default(),
        }
    }

    // A replacement can have several occurrences on a page. Include every
    // image, vector and non-black mark identified in the proof. If SVG parsing
    // was incomplete we have no bound and must rasterize the full page.
    pub(super) fn picture_region(&self, size: [f32; 2], pixels: [usize; 2]) -> Option<[usize; 4]> {
        let [l, t, r, b] = self.blocked.as_ref()?.iter().copied().reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })?;
        let density = super::Edition::RASTER_EDGE as f32 / size[0].max(size[1]);
        let span = |lo: f32, hi: f32, extent: f32, edge: usize| {
            if (extent * density - edge as f32).abs() > 1. {
                return None;
            }
            // Round outwards and keep room for filtering near a rotated edge.
            let start = ((lo * density).floor() - 4.) as usize;
            let end = (((hi * density).ceil() + 4.) as usize).min(edge);
            (start < end).then(|| (start, end - start))
        };
        let (x, w) = span(l, r, size[0], pixels[0])?;
        let (y, h) = span(t, b, size[1], pixels[1])?;
        (w * h < pixels[0] * pixels[1] / 2).then_some([x, y, w, h])
    }

    pub(super) fn right_of_text(&self, ink: Rect, right: f32) -> Option<f32> {
        // Only the word box is erased. The renderer already expands
        // strokes and bitmaps, and rules_in includes a point on each side.
        let band = [ink[0] - 1., ink[1] - 1., ink[2] + 1., ink[3] + 1.];
        self.allows(band).then(|| {
            self.blocked
                .iter()
                .flatten()
                .chain(&self.rules)
                .filter(|b| b[0] >= band[2] && b[1] < band[3] && b[3] > band[1])
                .fold(right, |end, b| end.min(b[0] - 1.))
        })
    }

    pub fn allows(&self, r: Rect) -> bool {
        self.allows_verified(r, &[])
    }

    pub fn allows_verified(&self, r: Rect, verified: &[Rect]) -> bool {
        self.clear(r) && self.rules_in(r).all(|b| verified.contains(&b))
    }

    // Copying an intact line preserves its link border and stroked glyphs.
    // Marks crossing a cut, a column edge or the end of the old text cannot
    // be assigned to that line. The renderer expands their bounds by 1 bp.
    pub(super) fn movable(&self, r: Rect, cuts: &[usize], density: f32) -> bool {
        self.blocked.as_ref().is_some_and(|blocked| {
            blocked.iter().all(|b| {
                b[0] >= r[2]
                    || r[0] >= b[2]
                    || b[1] >= r[3]
                    || r[1] >= b[3]
                    || (b[0] >= r[0]
                        && b[2] <= r[2]
                        && cuts.windows(2).any(|w| {
                            (b[1] + 1.) * density >= w[0] as f32
                                && (b[3] - 1.) * density <= w[1] as f32
                        }))
            })
        })
    }

    fn clear(&self, r: Rect) -> bool {
        self.blocked.as_ref().is_some_and(|blocked| {
            blocked
                .iter()
                .all(|b| b[0] >= r[2] || r[0] >= b[2] || b[1] >= r[3] || r[1] >= b[3])
        })
    }

    pub(super) fn rules_in(&self, r: Rect) -> impl Iterator<Item = Rect> {
        self.rules.iter().copied().filter(move |b| {
            b[0] < r[2] + 1. && b[2] > r[0] - 1. && b[1] < r[3] + 1. && b[3] > r[1] - 1.
        })
    }

    pub(super) fn first(&self) -> Option<[f32; 2]> {
        self.glyphs.first().copied()
    }

    // The PDF uses rounded text matrices. Near a device pixel boundary
    // the original glyph can land one pixel away from the SyncTeX baseline.
    pub(super) fn baseline(&self, left: f32, right: f32, y: f32) -> f32 {
        self.glyphs
            .iter()
            .find(|&&[x, v]| left <= x && x <= right && (v - y).abs() < 0.01)
            .map_or(y, |p| p[1])
    }

    pub(crate) fn glyphs(&self, r: Rect) -> Option<Vec<[f32; 2]>> {
        self.clear(r).then(|| {
            self.glyphs
                .iter()
                .copied()
                .filter(|&[x, y]| x >= r[0] - 0.1 && x < r[2] && (r[1]..r[3]).contains(&y))
                .collect()
        })
    }

    pub fn read(pdf: &Path, page: usize, size: [f32; 2], caption: bool) -> Self {
        let outline = if caption { footprints(pdf, page) } else { None };
        let pdf = outline.as_ref().map(|f| f.path()).unwrap_or(pdf);
        let svg = || -> Option<String> {
            let n = (page + 1).to_string();
            let mut child = command("pdftocairo")
                .args(["-svg", "-f", &n, "-l", &n])
                .arg(pdf)
                .arg("-")
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let pipe = child.stdout.take()?;
            #[cfg(windows)]
            let _job = crate::platform::windows::job(&child).ok();
            std::thread::scope(|scope| {
                let (tx, rx) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    let _ = tx.send(geometry(pipe));
                });
                let xml = rx
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .ok()
                    .flatten();
                if xml.is_none() {
                    let _ = child.kill();
                }
                child.wait().ok()?.success().then_some(xml).flatten()
            })
        };
        let mut glyphs = Vec::new();
        let mut rules = Vec::new();
        let blocked = svg()
            .as_deref()
            .and_then(|xml| regions(xml, size, &mut glyphs, &mut rules));
        Self {
            image: if outline.is_none() {
                matte::read(pdf, page, size, blocked.as_deref(), &glyphs, &rules)
            } else {
                None
            },
            blocked,
            glyphs,
            rules,
            lines: Default::default(),
        }
    }
}

// Retain image bounds and transforms, never decode the embedded PNG or JPEG.
// Image payloads are streamed past. Budget only the retained SVG and
// leave room for its parsed tree, the rasterizer and the TeX process.
fn geometry(pipe: impl Read) -> Option<String> {
    let budget = crate::platform::available_memory().map(|free| free / 32);
    let limit = budget.unwrap_or(u64::MAX);
    let mut input = BufReader::new(pipe);
    let mut xml = Vec::new();
    loop {
        let left = limit.checked_sub(xml.len() as u64)?;
        if input
            .by_ref()
            .take(left.saturating_add(1))
            .read_until(b',', &mut xml)
            .ok()?
            == 0
        {
            return String::from_utf8(xml).ok();
        }
        if xml.ends_with(br#"xlink:href="data:image/png;base64,"#)
            || xml.ends_with(br#"xlink:href="data:image/jpeg;base64,"#)
        {
            input.skip_until(b'"').ok()?;
            xml.push(b'"');
        }
    }
}

// Cairo emits absolute path commands separated by spaces. Control points bound
// a Bezier curve. Unknown syntax requires the full PDF renderer.
fn path_bounds(d: &str) -> Option<Rect> {
    let mut t = d.split_ascii_whitespace();
    let mut b = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    while let Some(op) = t.next() {
        let count = match op {
            "M" | "L" => 1,
            "C" => 3,
            "Z" | "z" => 0,
            _ => return None,
        };
        for _ in 0..count {
            let x: f32 = t.next()?.parse().ok()?;
            let y: f32 = t.next()?.parse().ok()?;
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
        }
    }
    (b[0] <= b[2]).then_some(b)
}

// Cairo uses this affine transform for images and rules. Include every corner,
// even for rotations and reflections.
fn placed(b: Rect, node: Node<'_, '_>) -> Option<Rect> {
    let Some(matrix) = node.attribute("transform") else {
        return Some(b);
    };
    let values: Vec<f32> = matrix
        .strip_prefix("matrix(")?
        .strip_suffix(')')?
        .split(',')
        .map(|s| s.trim().parse())
        .collect::<Result<_, _>>()
        .ok()?;
    let [a, cx, bx, d, e, f]: [f32; 6] = values.try_into().ok()?;
    if ![a, cx, bx, d, e, f].iter().all(|n| n.is_finite()) {
        return None;
    }
    let mut r = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for x in [b[0], b[2]] {
        for y in [b[1], b[3]] {
            let (u, v) = (a * x + bx * y + e, cx * x + d * y + f);
            r = [r[0].min(u), r[1].min(v), r[2].max(u), r[3].max(v)];
        }
    }
    Some(r)
}

fn attributes(node: Node<'_, '_>, allowed: &[&str]) -> bool {
    node.attributes().all(|a| allowed.contains(&a.name()))
}

// Cairo 1.18 emits SVG presentation attributes in place of inline CSS.
// Accept only the paint properties we can bound, and never mix both forms.
fn path_style<'a>(node: Node<'a, '_>) -> Option<std::borrow::Cow<'a, str>> {
    if let Some(style) = node.attribute("style") {
        return attributes(node, &["style", "d", "transform"]).then(|| style.into());
    }
    let mut style = String::new();
    for attr in node.attributes() {
        match attr.name() {
            "d" | "transform" => continue,
            "fill" | "fill-rule" | "fill-opacity" | "stroke" | "stroke-width"
            | "stroke-linecap" | "stroke-linejoin" | "stroke-opacity" | "stroke-miterlimit" => {}
            _ => return None,
        }
        style.push_str(attr.name());
        style.push(':');
        style.push_str(&attr.value().replace(", ", ","));
        style.push(';');
    }
    if !node.has_attribute("stroke") {
        style.push_str("stroke:none;");
    }
    Some(style.into())
}

fn path_region(node: Node<'_, '_>) -> Option<Rect> {
    if !node.has_tag_name("path") {
        return None;
    }
    let d = node.attribute("d")?;
    let style = path_style(node)?;
    let style = style.trim_start_matches(' ');
    let mut bounds = path_bounds(d)?;
    if !style.split(';').any(|field| field == "stroke:none") {
        let number = |name: &str| {
            let n = style
                .split(';')
                .find_map(|p| p.strip_prefix(name))?
                .parse::<f32>()
                .ok()?;
            (n.is_finite() && n >= 0.).then_some(n)
        };
        let width = number("stroke-width:")?;
        // A single rule has no joins. For arbitrary paths expand the control
        // hull by the full miter bound before applying any affine transform.
        let pad = if d.split_whitespace().count() == 6 && d.starts_with("M ") && d.contains(" L ") {
            width
        } else {
            width * number("stroke-miterlimit:")?.max(1.)
        };
        bounds = [
            bounds[0] - pad,
            bounds[1] - pad,
            bounds[2] + pad,
            bounds[3] + pad,
        ];
    }
    placed(bounds, node)
}

// A plain horizontal black stroke may be a fraction bar or a radical.
// It remains protected until an independent shipout reproduces it.
fn horizontal_rule(node: Node<'_, '_>) -> Option<Rect> {
    // A fractional page size gives Cairo a uniform scale here, e.g. on A4.
    let matrix = node.attribute("transform")?.replace(", ", ",");
    let (sx, rest) = matrix.strip_prefix("matrix(")?.split_once(",0,0,-")?;
    if sx != rest.split_once(',')?.0 {
        return None;
    }
    let style = path_style(node)?;
    let style = style.strip_prefix("fill:none;stroke-width:")?;
    let width:f32 = style.strip_suffix(";stroke-linecap:butt;stroke-linejoin:miter;stroke:rgb(0%,0%,0%);stroke-opacity:1;stroke-miterlimit:10;")?.parse().ok()?;
    let d = node.attribute("d")?;
    let [l, t, r, b] = path_bounds(d)?;
    if d.split_whitespace().count() != 6
        || !d.contains(" L ")
        || t != b
        || !(0.05..=2.).contains(&width)
    {
        return None;
    }
    placed([l, t - width / 2., r, b + width / 2.], node)
}

fn regions(
    xml: &str,
    size: [f32; 2],
    glyphs: &mut Vec<[f32; 2]>,
    rules: &mut Vec<Rect>,
) -> Option<Vec<Rect>> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    let view = root
        .attribute("viewBox")?
        .split_ascii_whitespace()
        .map(str::parse::<f32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if view.len() != 4
        || view[..2] != [0., 0.]
        || (view[2] - size[0]).abs() > 0.02
        || (view[3] - size[1]).abs() > 0.02
    {
        return None;
    }
    let mut shapes = HashMap::new();
    let mut images = HashMap::new();
    let mut blocked = Vec::new();
    // Cairo fits its integer surface into the fractional SVG viewBox.
    let scale = (size[0].ceil() / size[0]).max(size[1].ceil() / size[1]);
    let [dx, dy] = size.map(|n| (n.ceil() - n * scale) * 0.5);
    for top in root.children().filter(Node::is_element) {
        if top.has_tag_name("defs") {
            for image in top.children().filter(|n| n.has_tag_name("image")) {
                if attributes(image, &["id", "href", "width", "height", "x", "y"])
                    && ["x", "y"]
                        .iter()
                        .all(|&key| image.attribute(key).unwrap_or("0") == "0")
                {
                    let w: f32 = image.attribute("width")?.parse().ok()?;
                    let h: f32 = image.attribute("height")?.parse().ok()?;
                    if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
                        return None;
                    }
                    images.insert(image.attribute("id")?, [0., 0., w, h]);
                }
            }
            for sym in top.descendants().filter(|n| {
                (n.has_tag_name("symbol") || n.has_tag_name("g"))
                    && n.attribute("id").is_some_and(|id| id.starts_with("glyph"))
            }) {
                let mut paths = sym.children().filter(Node::is_element);
                let path = paths.next()?;
                if paths.next().is_none()
                    && path.has_tag_name("path")
                    && attributes(path, &["style", "d"])
                    && matches!(path.attribute("style"), None | Some("stroke:none;"))
                    && attributes(sym, &["overflow", "id"])
                {
                    shapes.insert(sym.attribute("id")?, path.attribute("d")?);
                }
            }
            continue;
        }
        // Cairo 1.18 draws directly under the SVG root. Older releases
        // wrap the same drawing commands in a surface group.
        let surface = top.has_tag_name("g") && attributes(top, &["id"]);
        let commands = top
            .children()
            .take_while(|_| surface)
            .chain((!surface).then_some(top));
        for group in commands.filter(Node::is_element) {
            if group.has_tag_name("use") && attributes(group, &["href", "transform"]) {
                let id = group
                    .attribute(("http://www.w3.org/1999/xlink", "href"))?
                    .strip_prefix('#')?;
                blocked.push(placed(*images.get(id)?, group)?);
                continue;
            }
            if group.has_tag_name("path") {
                if let Some([l, t, r, b]) = horizontal_rule(group) {
                    rules.push([
                        l * scale + dx,
                        t * scale + dy,
                        r * scale + dx,
                        b * scale + dy,
                    ]);
                } else {
                    blocked.push(path_region(group)?);
                }
                continue;
            }
            if group.has_tag_name("g")
                && group.has_attribute("clip-path")
                && attributes(group, &["clip-path", "clip-rule"])
            {
                // A clip can only shrink the path. Keep the entire stroke as
                // an obstacle, including the part outside a plot's axes.
                for path in group.children().filter(Node::is_element) {
                    blocked.push(path_region(path)?);
                }
                continue;
            }
            if !group.has_tag_name("g") || !attributes(group, &["style", "fill", "fill-opacity"]) {
                return None;
            }
            let black = match group.attribute("style") {
                Some(style) => style == "fill:rgb(0%,0%,0%);fill-opacity:1;",
                None => {
                    group.attribute("fill") == Some("rgb(0%, 0%, 0%)")
                        && group.attribute("fill-opacity") == Some("1")
                }
            };
            for glyph in group.children().filter(Node::is_element) {
                if !glyph.has_tag_name("use") || !attributes(glyph, &["href", "x", "y"]) {
                    return None;
                }
                let id = glyph
                    .attribute(("http://www.w3.org/1999/xlink", "href"))?
                    .strip_prefix('#')?;
                let d = *shapes.get(id)?;
                if !d.is_empty() {
                    let x: f32 = glyph.attribute("x")?.parse().ok()?;
                    let y: f32 = glyph.attribute("y")?.parse().ok()?;
                    if black {
                        glyphs.push([x * scale + dx, y * scale + dy]);
                    } else {
                        let [l, t, r, b] = path_bounds(d)?;
                        blocked.push([l + x, t + y, r + x, b + y]);
                    }
                }
            }
        }
    }
    // Include antialiased edges and the coordinate rounding between Poppler devices.
    for b in &mut blocked {
        *b = [
            b[0] * scale + dx - 1.,
            b[1] * scale + dy - 1.,
            b[2] * scale + dx + 1.,
            b[3] * scale + dy + 1.,
        ];
    }
    Some(blocked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protect_every_placement_of_a_transparent_image() -> anyhow::Result<()> {
        use lopdf::{Document, Stream, dictionary};
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let mut image = dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "BitsPerComponent" => 8, "ColorSpace" => "DeviceGray"
        };
        let mask = doc.add_object(Stream::new(image.clone(), vec![0, 128, 0, 255]));
        image.set("SMask", mask);
        let plot = doc.add_object(Stream::new(image, vec![32; 4]));
        let content = b"q 30 0 0 20 10 60 cm /Plot Do Q\nq 0 20 -30 0 90 10 cm /Plot Do Q\n";
        let commands = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
        let sheet = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "Contents" => commands,
            "MediaBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Plot" => plot } }
        });
        doc.objects.insert(
            pages,
            dictionary! {
                "Type" => "Pages", "Count" => 1, "Kids" => vec![sheet.into()]
            }
            .into(),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", root);
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("plot.pdf");
        doc.save(&file)?;
        let original = std::fs::read(&file)?;
        assert!(footprints(&file, 0).is_some());
        let paint = Paint::read(&file, 0, [100., 100.], true);
        assert!(paint.allows([45., 45., 55., 55.]));
        for (x, y) in [(10., 20.), (60., 70.)] {
            for dx in [1., 28.] {
                for dy in [1., 18.] {
                    assert!(!paint.allows([x + dx, y + dy, x + dx + 1., y + dy + 1.]));
                }
            }
        }
        assert_eq!(std::fs::read(file)?, original);
        Ok(())
    }

    #[test]
    fn cairo_groups_glyphs_and_reuses_images_at_the_svg_root() {
        let svg = r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 100">
            <defs><g><g id="glyph-0-1"><path d="M 0 0 L 1 1"/></g></g>
            <image id="source-5" x="0" y="0" width="2" height="2"/></defs>
            <g fill="rgb(0%, 0%, 0%)" fill-opacity="1"><use xlink:href="#glyph-0-1" x="8" y="9"/></g>
            <use xlink:href="#source-5" transform="matrix(15, 0, 0, 10, 10, 20)"/>
            <use xlink:href="#source-5" transform="matrix(0, -10, 15, 0, 60, 90)"/></svg>"##;
        let mut glyphs = Vec::new();
        assert_eq!(
            regions(svg, [100., 100.], &mut glyphs, &mut Vec::new()).unwrap(),
            [[9., 19., 41., 41.], [59., 69., 91., 91.]]
        );
        assert_eq!(glyphs, [[8., 9.]]);
        assert!(
            regions(
                &svg.replace("x=\"0\"", "x=\"4\""),
                [100., 100.],
                &mut glyphs,
                &mut Vec::new()
            )
            .is_none()
        );
    }

    #[test]
    fn cairo_header_and_fraction_rules_leave_body_text_available() {
        let svg = r#"<svg viewBox="0 0 100 100">
          <path fill-rule="nonzero" fill="rgb(0%, 0%, 0%)" fill-opacity="1" d="M 10 8 L 90 8 L 90 10 L 10 10 Z"/>
          <path fill="none" stroke-width="1" stroke-linecap="butt" stroke-linejoin="miter" stroke="rgb(0%, 0%, 0%)" stroke-opacity="1" stroke-miterlimit="10" d="M 0 0 L 20 0 " transform="matrix(1, 0, 0, -1, 40, 70)"/>
        </svg>"#;
        let mut rules = Vec::new();
        let blocked = regions(svg, [100., 100.], &mut Vec::new(), &mut rules).unwrap();
        assert_eq!(blocked, [[9., 7., 91., 11.]]);
        assert_eq!(rules, [[40., 69.5, 60., 70.5]]);
        let unknown = svg.replace("fill-rule", "filter");
        assert!(regions(&unknown, [100., 100.], &mut Vec::new(), &mut rules).is_none());
    }

    #[test]
    fn ignores_image_bytes_but_protects_the_transformed_image() {
        let svg = r##"<svg xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 100">
            <defs><image id="image1" width="9" height="4" xlink:href="data:image/jpeg;base64,VGhpcyBpcyBhIHRlc3Q="/></defs>
            <g id="surface"><use xlink:href="#image1" transform="matrix(0,2,-3,0,50,10)"/></g></svg>"##;
        let text = geometry(svg.as_bytes()).unwrap();
        assert!(!text.contains("VGhpcy"));
        assert_eq!(
            regions(&text, [100., 100.], &mut Vec::new(), &mut Vec::new()).unwrap(),
            [[37., 9., 51., 29.]]
        );
        assert!(
            regions(
                &text.replace("matrix(", "translate("),
                [100., 100.],
                &mut Vec::new(),
                &mut Vec::new()
            )
            .is_none()
        );
    }

    #[test]
    fn protect_clipped_strokes_and_fail_closed_on_unknown_paint() {
        let svg = r#"<svg viewBox="0 0 100 100"><g><g clip-path="url(#c)">
          <path style="stroke-width:2;stroke-miterlimit:4;stroke:rgb(0%,0%,0%);" d="M 20 30 C 25 27 60 80 35 40"/>
        </g></g></svg>"#;
        let shapes = regions(svg, [100., 100.], &mut Vec::new(), &mut Vec::new()).unwrap();
        assert_eq!(shapes, [[11., 18., 69., 89.]]);
        let p = Paint {
            image: None,
            blocked: Some(shapes),
            glyphs: Vec::new(),
            rules: Vec::new(),
            lines: Default::default(),
        };
        assert!(p.allows([0., 0., 100., 17.]));
        assert!(!p.allows([50., 15., 70., 25.]));
        assert!(
            regions(
                &svg.replace(" C ", " q "),
                [100., 100.],
                &mut Vec::new(),
                &mut Vec::new()
            )
            .is_none()
        );
        assert!(
            regions(
                &svg.replace("stroke-miterlimit:4;", ""),
                [100., 100.],
                &mut Vec::new(),
                &mut Vec::new()
            )
            .is_none()
        );
    }
}
