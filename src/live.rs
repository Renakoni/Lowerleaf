//! Warm LuaLaTeX preview for ordinary text. The PDF and its SyncTeX index remain paired.
use crate::{
    project::Inputs,
    typeset::{self, Edition},
};
use ab_glyph::{Font, FontArc, FontVec, GlyphId, PxScale, point};
use eframe::egui::{self, Color32, ColorImage};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::mpsc,
    thread,
};

const BP: f32 = 1. / 65781.76;
const DENSITY: f32 = 2.5;
type Box2 = [f32; 4];
pub struct Target {
    page: usize,
    old: Box2,
    first: Box2,
    rows: usize,
    others: Vec<Box2>,
}
pub struct Frame {
    pub old: Box2,
    pub new: Box2,
    pub image: ColorImage,
}
fn overlaps(a: Box2, b: Box2) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}
fn union(a: Box2, b: Box2) -> Box2 {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

pub fn eligible(inputs: &Inputs, main: &Path) -> bool {
    typeset::engine(&inputs.texts[main]) == "-lualatex"
        && inputs
            .texts
            .iter()
            .filter(|(p, _)| crate::project::is_tex(p))
            .all(|(_, t)| {
                !t.contains("ctex")
                    && !t.contains("luatexja")
                    && !t.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c))
            })
}

// Bind a live paragraph to the exact text of the last PDF. Never paint over neighbouring
// material if global pagination moved or if the page contains multiple identical blocks.
pub fn target(
    doc: &Edition,
    file: &Path,
    after: &str,
    page: usize,
    proof: &ColorImage,
) -> Option<Target> {
    let before = doc.inputs.texts.get(file)?;
    let (old_edit, new_edit) = crate::mapping::changed_bytes(before, after);
    if old_edit.is_empty() && new_edit.is_empty() {
        return None;
    }
    // Physical source lines commonly wrap in the middle of a TeX paragraph.
    // Match the contiguous literal text; blank lines and markup bound the search.
    let plain = |line: &str| {
        !line.trim().is_empty()
            && !line.contains(['\\', '{', '}', '$', '%', '&', '#', '_', '^', '~'])
    };
    let mut lo = before[..old_edit.start].rfind('\n').map_or(0, |n| n + 1);
    let mut hi = old_edit.start
        + before[old_edit.start..]
            .find('\n')
            .unwrap_or(before.len() - old_edit.start);
    if !plain(&before[lo..hi]) {
        return None;
    }
    while lo > 0 {
        let end = lo - 1;
        let start = before[..end].rfind('\n').map_or(0, |i| i + 1);
        if !plain(&before[start..end]) {
            break;
        }
        lo = start;
    }
    while hi < before.len() {
        let start = hi + 1;
        let end = start + before[start..].find('\n').unwrap_or(before.len() - start);
        if !plain(&before[start..end]) {
            break;
        }
        hi = end;
    }
    if old_edit.end > hi {
        return None;
    }
    let updated = &after[lo..hi - old_edit.len() + new_edit.len()];
    if updated.trim().is_empty()
        || updated.starts_with(['\r', '\n'])
        || !updated.split('\n').all(plain)
    {
        return None;
    }
    let needle = compact(&before[lo..hi]);
    let words = &doc.pages.get(page)?.words;
    let (matched, mut old) = crate::mapping::paragraph_words(words, &needle)?;
    let first = words[*matched.first()?].bounds;
    let last = words[*matched.last()?].bounds;
    let mut others = words
        .iter()
        .enumerate()
        .filter(|(i, _)| matched.binary_search(i).is_err())
        .map(|(_, w)| w.bounds)
        .collect::<Vec<_>>();
    // Poppler reports font boxes, which overlap on adjacent lines even when their ink
    // is separated. Cut at a white scanline in the overlap on the actual PDF page.
    // Scan the target column, including the full width of neighbours whose
    // exclusion box we trim. Ink in a different column cannot be erased here.
    let mut column = [0., doc.pages[page].size[0]];
    for b in &others {
        if (old[1]..old[3]).contains(&((b[1] + b[3]) * 0.5)) {
            if b[2] <= old[0] {
                column[0] = column[0].max((b[2] + old[0]) * 0.5);
            } else if old[2] <= b[0] {
                column[1] = column[1].min((old[2] + b[0]) * 0.5);
            }
        }
    }
    let sx = proof.width() as f32 / doc.pages[page].size[0];
    let left = (column[0] * sx).floor().max(0.) as usize;
    let right = ((column[1] * sx).ceil() as usize).min(proof.width());
    if left >= right {
        return None;
    }
    let sy = proof.height() as f32 / doc.pages[page].size[1];
    let white_cut = |lo: f32, hi: f32, below: bool| {
        // Include every pixel whose centre lies inside the overlap. A one-row
        // gutter can otherwise be discarded by rounding both edges inwards.
        let first = (lo * sy - 0.5).ceil().max(0.) as usize;
        let last = (hi * sy - 0.5).floor() as usize;
        let mut rows = (first..=last.min(proof.height() - 1)).filter(|&y| {
            proof.pixels[y * proof.width() + left..y * proof.width() + right]
                .iter()
                .all(|&p| p == Color32::WHITE)
        });
        (if below { rows.next_back() } else { rows.next() }).map(|y| (y as f32 + 0.5) / sy)
    };
    let (top, bottom) = (old[1], old[3]);
    let above = others
        .iter()
        .filter(|&&b| overlaps(old, b) && b[1] < top)
        .map(|b| b[3])
        .reduce(f32::max);
    let below = others
        .iter()
        .filter(|&&b| overlaps(old, b) && b[3] > bottom)
        .map(|b| b[1])
        .reduce(f32::min);
    if let Some(hi) = above {
        if hi >= (first[3] + top) * 0.5 {
            return None;
        }
        old[1] = white_cut(top, hi, false)?;
        for b in others
            .iter_mut()
            .filter(|b| b[0] >= column[0] && b[2] <= column[1] && b[1] < top && b[3] <= hi)
        {
            b[3] = b[3].min(old[1]);
        }
    } else {
        // A font's extraction box can miss the tips of its ascenders. Erase to
        // the nearest white row so a replaced character leaves no old pixels.
        old[1] = old[1].min(white_cut(
            top - (first[3] - first[1]) * 0.5,
            top + 0.5 / sy,
            true,
        )?);
    }
    if let Some(lo) = below {
        if lo <= (last[1] + bottom) * 0.5 {
            return None;
        }
        old[3] = white_cut(lo, bottom, true)?;
        for b in others
            .iter_mut()
            .filter(|b| b[0] >= column[0] && b[2] <= column[1] && b[3] > bottom && b[1] >= lo)
        {
            b[1] = b[1].max(old[3]);
        }
    } else {
        old[3] = old[3].max(white_cut(
            bottom - 0.5 / sy,
            bottom + (last[3] - last[1]) * 0.5,
            false,
        )?);
    }
    if others.iter().any(|&b| overlaps(old, b)) {
        return None;
    }
    Some(Target {
        page,
        old,
        first,
        rows: matched
            .chunk_by(|a, b| words[*a].row == words[*b].row)
            .count(),
        others,
    })
}

struct Request {
    serial: u64,
    file: PathBuf,
    text: String,
    target: Option<Target>,
}
enum Input {
    Edit(Request),
    Message(Value),
    End,
}
pub struct Live {
    input: mpsc::Sender<Input>,
    pub frames: mpsc::Receiver<(u64, Frame)>,
    child: Child,
    _cache: tempfile::TempDir,
    pub serial: u64,
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
}
impl Live {
    pub fn start(root: &Path, main: &Path, ctx: egui::Context) -> Option<Self> {
        let bundle = std::env::current_exe()
            .ok()?
            .parent()?
            .join("engine/bin")
            .join(if cfg!(windows) { "rtex.exe" } else { "rtex" });
        let exe = std::env::var_os("LOWERLEAF_RTEX")
            .or_else(|| std::env::var_os("FOLIO_RTEX"))
            .map(PathBuf::from)
            .unwrap_or(bundle);
        let cache = tempfile::tempdir().ok()?;
        let mut cmd = typeset::command(exe.to_str()?);
        let mut child = cmd
            .args(["serve", "--project"])
            .arg(root)
            .arg("--main")
            .arg(main)
            .arg("--build")
            .arg(cache.path())
            .args(["--compile-timeout-ms", "1800", "--pass-timeout-ms", "45000"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        #[cfg(windows)]
        let job = match crate::windows::job(&child) {
            Ok(job) => job,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        };
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let (input, rx) = mpsc::channel();
        let (tx, frames) = mpsc::channel();
        let reader = input.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                // LayoutUpdate also arrives here: its page display lists aren't needed for
                // drawing the authoritative PDF, so keep only events relevant to live edits.
                if (line.contains("\"ParagraphUpdate\"") || line.contains("\"reply\":"))
                    && let Ok(v) = serde_json::from_str(&line)
                    && reader.send(Input::Message(v)).is_err()
                {
                    break;
                }
            }
            let _ = reader.send(Input::End);
        });
        thread::spawn(move || {
            let mut pending: VecDeque<Request> = VecDeque::new();
            let mut flight: Option<Request> = None;
            let mut confirmed: HashMap<PathBuf, String> = HashMap::new();
            let mut last = 0;
            let mut target = None;
            let mut ack = None;
            let mut early: Option<Value> = None;
            let mut fonts = HashMap::new();
            while let Ok(event) = rx.recv() {
                let update = match event {
                    Input::End => break,
                    Input::Edit(request) => {
                        last = request.serial;
                        target = None;
                        ack = None;
                        early = None;
                        pending.retain(|q| q.file != request.file);
                        pending.push_back(request);
                        None
                    }
                    Input::Message(v) if v.get("reply").is_some() => {
                        let Some(request) = flight.take() else {
                            continue;
                        };
                        if v["reply"] == "error" {
                            // A rejected byte edit loses its base. Resend the newest whole
                            // buffer once; never place further patches on an unconfirmed base.
                            if confirmed.remove(&request.file).is_some()
                                && !pending.iter().any(|q| q.file == request.file)
                            {
                                pending.push_front(request);
                            }
                            None
                        } else {
                            confirmed.insert(request.file, request.text);
                            if request.serial == last && v["result"]["routed"] == "fast" {
                                target = request.target;
                                ack = v["result"]["edit_id"]
                                    .as_u64()
                                    .zip(v["result"]["source_revision"].as_u64());
                                early.take()
                            } else {
                                None
                            }
                        }
                    }
                    Input::Message(v) if flight.is_some() => {
                        if early
                            .as_ref()
                            .is_none_or(|old| old["edit_id"].as_u64() <= v["edit_id"].as_u64())
                        {
                            early = Some(v);
                        }
                        None
                    }
                    Input::Message(v) => Some(v),
                };
                if let Some(v) = update
                    && ack.is_some()
                    && v["edit_id"]
                        .as_u64()
                        .zip(v["versions"]["source_revision"].as_u64())
                        == ack
                    && v["status"] == "ok"
                    && v["context_stale"] == false
                    && v["pagination_stale"] == false
                    && let Some(t) = target.take()
                    && let Some(frame) = raster(&v, &t, &mut fonts)
                {
                    let _ = tx.send((last, frame));
                    ctx.request_repaint();
                }
                if flight.is_none()
                    && let Some(request) = pending.pop_front()
                {
                    // Session startup reads from disk asynchronously. Establish the base
                    // explicitly the first time each file is used, then ship only changed bytes.
                    let line = if let Some(before) = confirmed.get(&request.file) {
                        let (old, new) = crate::mapping::changed_bytes(before, &request.text);
                        json!({"cmd":"edit","path":request.file,"start":old.start,"end":old.end,"text":&request.text[new]})
                    } else {
                        json!({"cmd":"set_document","path":request.file,"text":request.text})
                    };
                    if writeln!(stdin, "{line}")
                        .and_then(|_| stdin.flush())
                        .is_err()
                    {
                        break;
                    }
                    early = None;
                    flight = Some(request);
                }
            }
        });
        Some(Self {
            input,
            frames,
            child,
            _cache: cache,
            serial: 0,
            #[cfg(windows)]
            _job: job,
        })
    }
    pub fn edit(&mut self, file: &Path, text: &str, target: Option<Target>) {
        self.serial += 1;
        let _ = self.input.send(Input::Edit(Request {
            serial: self.serial,
            file: file.into(),
            text: text.into(),
            target,
        }));
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.input.send(Input::End);
        #[cfg(windows)]
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = typeset::command("taskkill")
                .args(["/T", "/F", "/PID", &self.child.id().to_string()])
                .output();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn num(v: &Value) -> Option<f32> {
    v.as_f64().map(|n| n as f32)
}
fn raster(v: &Value, t: &Target, fonts: &mut HashMap<(String, u32), FontArc>) -> Option<Frame> {
    let dl = &v["dl"];
    let mut outlines = Vec::new();
    let mut ink = None;
    let frags = v["fragments"].as_array()?;
    if frags.len() != 1 {
        return None;
    }
    let frag = &frags[0];
    if frag["page"].as_u64()? as usize != t.page + 1 || frag["approximate"] == true {
        return None;
    }
    let baselines = frag["baselines"].as_array()?;
    let rows = dl["lines"].as_array()?;
    // rtex may already have rebuilt its own layout. Check the page actually
    // displayed too: shrinking a paragraph moves the following text upwards.
    if baselines.len() != rows.len() || rows.len() != t.rows || frag["first_line"] != 1 {
        return None;
    }
    let baseline = num(baselines.first()?)? * BP;
    if baseline < t.first[1] - 1. || baseline > t.first[3] + 1. {
        return None;
    }
    for (i, row) in rows.iter().enumerate() {
        let x = num(&frag["xs"][i])? - num(&row["x"])?;
        let y = num(&baselines[i])? - num(&row["y"])?;
        for item in row["items"].as_array()? {
            if item[0] != "g" {
                return None;
            }
            let desc = &dl["fonts"][item[1].as_i64()?.to_string()];
            if num(&desc["slant"]).unwrap_or(0.) != 0. {
                return None;
            }
            let file = desc["filename"].as_str()?;
            let index = desc["subfont"].as_u64().unwrap_or(1).saturating_sub(1) as u32;
            let key = (file.to_owned(), index);
            if !fonts.contains_key(&key) {
                fonts.insert(
                    key.clone(),
                    FontArc::new(
                        FontVec::try_from_vec_and_index(fs::read(file).ok()?, index).ok()?,
                    ),
                );
            }
            let font = fonts.get(&key)?;
            let px = num(&desc["size"])? * BP * DENSITY * font.height_unscaled()
                / font.units_per_em()?;
            let extend = num(&desc["extend"]).filter(|x| *x != 0.).unwrap_or(1000.) / 1000.;
            let scale = PxScale {
                x: px * extend * (1. + num(&item[7]).unwrap_or(0.) / 1e6),
                y: px,
            };
            let pos = point(
                (x + num(&item[4])?) * BP * DENSITY,
                // Splash/FreeType places the glyph at floor(device_y) and drops
                // the vertical fraction. Snap each glyph, including raised text.
                ((y + num(&item[5])?) * BP * DENSITY).floor(),
            );
            let glyph =
                GlyphId(u16::try_from(item[3].as_u64()?).ok()?).with_scale_and_position(scale, pos);
            if let Some(outline) = font.outline_glyph(glyph) {
                let b = outline.px_bounds();
                let rect = [b.min.x, b.min.y, b.max.x, b.max.y];
                ink = Some(ink.map_or(rect, |a| union(a, rect)));
                outlines.push(outline);
            }
        }
    }
    let b = ink?;
    let new = b.map(|x| x / DENSITY);
    if (new[0] - t.old[0]).abs() > 5. || t.others.iter().any(|&w| overlaps(w, new)) {
        return None;
    }
    let (w, h) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    if w == 0 || h == 0 || w.checked_mul(h)? > 4_000_000 {
        return None;
    }
    let mut image = ColorImage::new([w, h], Color32::TRANSPARENT);
    for g in outlines {
        let pos = g.px_bounds().min;
        let left = (pos.x - b[0]) as usize;
        let top = (pos.y - b[1]) as usize;
        g.draw(|x, y, coverage| {
            let p = &mut image[(left + x as usize, top + y as usize)];
            let a = p.a() as f32 + (255. - p.a() as f32) * coverage.clamp(0., 1.);
            *p = Color32::from_black_alpha(a as u8);
        });
    }
    Some(Frame {
        old: t.old,
        new,
        image,
    })
}
