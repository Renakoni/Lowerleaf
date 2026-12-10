//! Which parts of the last PDF can be erased and repainted as black text on white?
//! Read Poppler's SVG for the displayed page only. An unfamiliar paint operation
//! leaves the authoritative page visible while TeX rebuilds it.
use crate::typeset::command;
use roxmltree::Node;
use std::{collections::HashMap, io::Read, path::Path, process::Stdio};

pub type Rect = [f32; 4];

pub struct Paint(Option<Vec<Rect>>);

impl Paint {
    fn right_of_text(&self, ink: Rect, right: f32) -> Option<f32> {
        let band = [ink[0] - 2., ink[1] - 2., ink[2] + 2., ink[3] + 2.];
        self.allows(band).then(|| {
            self.0
                .iter()
                .flatten()
                .filter(|b| b[0] >= band[2] && b[1] < band[3] && b[3] > band[1])
                .fold(right, |end, b| end.min(b[0] - 1.))
        })
    }

    pub fn allows(&self, r: Rect) -> bool {
        self.0.as_ref().is_some_and(|blocked| {
            blocked
                .iter()
                .all(|b| b[0] >= r[2] || r[0] >= b[2] || b[1] >= r[3] || r[1] >= b[3])
        })
    }

    pub fn read(pdf: &Path, page: usize, size: [f32; 2]) -> Self {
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
            // Image-heavy pages can embed megabytes of base64. Stop at the limit.
            const LIMIT: u64 = 2 * 1024 * 1024;
            let pipe = child.stdout.take()?;
            #[cfg(windows)]
            let _job = crate::windows::job(&child).ok();
            std::thread::scope(|scope| {
                let (tx, rx) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    let mut xml = String::new();
                    let bytes = pipe.take(LIMIT + 1).read_to_string(&mut xml);
                    let _ = tx.send(bytes.ok().filter(|&n| n as u64 <= LIMIT).map(|_| xml));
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
        Self(svg().as_deref().and_then(|xml| regions(xml, size)))
    }
}

impl crate::mapping::Page {
    pub fn allows_block(&self, anchor: [f32; 3]) -> bool {
        self.paint
            .get()
            .is_some_and(|p| p.allows([0., anchor[1] - 4., self.size[0], self.size[1]]))
    }

    /// PDF-space limit of an inline field, stopping before its neighbouring column or artwork.
    pub fn input_right(&self, words: std::ops::Range<usize>) -> Option<f32> {
        let ink = self
            .words
            .get(words)?
            .iter()
            .map(|w| w.bounds)
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })?;
        let right = self
            .words
            .iter()
            .map(|w| w.bounds)
            .filter(|r| r[0] >= ink[2] && r[1] < ink[3] && r[3] > ink[1])
            .fold(self.size[0], |end, r| end.min(r[0]));
        self.paint.get()?.right_of_text(ink, right)
    }
}

// Cairo emits absolute path commands separated by spaces. Control points bound
// a Bezier curve. Unsupported syntax and strokes require the full PDF renderer.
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

fn regions(xml: &str, size: [f32; 2]) -> Option<Vec<Rect>> {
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
    for top in root.children().filter(Node::is_element) {
        if top.has_tag_name("defs") {
            for image in top.children().filter(|n| n.has_tag_name("image")) {
                if attributes(image, &["id", "href", "width", "height"]) {
                    let w: f32 = image.attribute("width")?.parse().ok()?;
                    let h: f32 = image.attribute("height")?.parse().ok()?;
                    images.insert(image.attribute("id")?, [0., 0., w, h]);
                }
            }
            for sym in top.descendants().filter(|n| n.has_tag_name("symbol")) {
                let mut paths = sym.children().filter(Node::is_element);
                let path = paths.next()?;
                if sym.attribute("id")?.starts_with("glyph")
                    && paths.next().is_none()
                    && path.has_tag_name("path")
                    && attributes(path, &["style", "d"])
                    && path.attribute("style") == Some("stroke:none;")
                    && attributes(sym, &["overflow", "id"])
                {
                    shapes.insert(sym.attribute("id")?, path.attribute("d")?);
                }
            }
            continue;
        }
        if !top.has_tag_name("g") || !attributes(top, &["id"]) {
            return None;
        }
        for group in top.children().filter(Node::is_element) {
            if group.has_tag_name("use") && attributes(group, &["href", "transform"]) {
                let id = group
                    .attribute(("http://www.w3.org/1999/xlink", "href"))?
                    .strip_prefix('#')?;
                blocked.push(placed(*images.get(id)?, group)?);
                continue;
            }
            if group.has_tag_name("path") && attributes(group, &["style", "d", "transform"]) {
                let d = group.attribute("d")?;
                let style = group.attribute("style")?;
                let mut bounds = path_bounds(d)?;
                if !style.split(';').any(|field| field == "stroke:none") {
                    // A single straight rule has no miter joins to account for.
                    if d.split_whitespace().count() != 6
                        || !d.starts_with("M ")
                        || !d.contains(" L ")
                    {
                        return None;
                    }
                    let width: f32 = style
                        .split(';')
                        .find_map(|p| p.strip_prefix("stroke-width:"))?
                        .parse()
                        .ok()?;
                    bounds = [
                        bounds[0] - width,
                        bounds[1] - width,
                        bounds[2] + width,
                        bounds[3] + width,
                    ];
                }
                blocked.push(placed(bounds, group)?);
                continue;
            }
            if !group.has_tag_name("g") || !attributes(group, &["style"]) {
                return None;
            }
            let black = group.attribute("style") == Some("fill:rgb(0%,0%,0%);fill-opacity:1;");
            for glyph in group.children().filter(Node::is_element) {
                if !glyph.has_tag_name("use") || !attributes(glyph, &["href", "x", "y"]) {
                    return None;
                }
                let id = glyph
                    .attribute(("http://www.w3.org/1999/xlink", "href"))?
                    .strip_prefix('#')?;
                let d = *shapes.get(id)?;
                if !black && !d.is_empty() {
                    let [l, t, r, b] = path_bounds(d)?;
                    let x: f32 = glyph.attribute("x")?.parse().ok()?;
                    let y: f32 = glyph.attribute("y")?.parse().ok()?;
                    blocked.push([l + x, t + y, r + x, b + y]);
                }
            }
        }
    }
    // Include antialiased edges and the coordinate rounding between Poppler devices.
    for b in &mut blocked {
        *b = [b[0] - 1., b[1] - 1., b[2] + 1., b[3] + 1.];
    }
    Some(blocked)
}
