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
    let pos = before
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    if before == after {
        return None;
    }
    let head = before.floor_char_boundary(pos);
    let lo = before[..head].rfind('\n').map_or(0, |n| n + 1);
    let hi = head + before[head..].find('\n').unwrap_or(before.len() - head);
    let line = before[lo..hi].trim();
    if line.is_empty() || line.contains(['\\', '{', '}', '$', '%']) {
        return None;
    }
    let needle = compact(line);
    let words = &doc.pages.get(page)?.words;
    let mut range = None;
    for (i, w) in words
        .iter()
        .enumerate()
        .filter(|(_, w)| needle.starts_with(&w.text))
    {
        let mut printed = String::new();
        for (j, next) in words
            .iter()
            .enumerate()
            .skip(i)
            .take_while(|(_, next)| next.block == w.block)
        {
            printed.push_str(&next.text);
            if printed == needle {
                if range.is_some() {
                    return None;
                }
                range = Some(i..j + 1);
                break;
            }
            if !needle.starts_with(&printed) {
                break;
            }
        }
    }
    let range = range?;
    let mut old = words[range.clone()]
        .iter()
        .map(|w| w.bounds)
        .reduce(union)?;
    let mut others = words
        .iter()
        .enumerate()
        .filter(|(i, _)| !range.contains(i))
        .map(|(_, w)| w.bounds)
        .collect::<Vec<_>>();
    // Poppler reports font boxes, which overlap on adjacent lines even when their ink
    // is separated. Cut at a white scanline in the overlap on the actual PDF page.
    let sy = proof.height() as f32 / doc.pages[page].size[1];
    let white_cut = |lo: f32, hi: f32, below: bool| {
        let mut rows = ((lo * sy).ceil() as usize..(hi * sy).floor() as usize).filter(|&y| {
            y < proof.height()
                && proof.pixels[y * proof.width()..(y + 1) * proof.width()]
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
        if hi >= (words[range.start].bounds[3] + top) * 0.5 {
            return None;
        }
        old[1] = white_cut(top, hi, false)?;
        for b in others.iter_mut().filter(|b| b[1] < top && b[3] <= hi) {
            b[3] = b[3].min(old[1]);
        }
    }
    if let Some(lo) = below {
        if lo <= (words[range.end - 1].bounds[1] + bottom) * 0.5 {
            return None;
        }
        old[3] = white_cut(lo, bottom, true)?;
        for b in others.iter_mut().filter(|b| b[3] > bottom && b[1] >= lo) {
            b[1] = b[1].max(old[3]);
        }
    }
    if others.iter().any(|&b| overlaps(old, b)) {
        return None;
    }
    Some(Target {
        page,
        old,
        first: words[range.start].bounds,
        others,
    })
}

enum Input {
    Edit(u64, PathBuf, String, Option<Target>),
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
                if (line.contains("\"ParagraphUpdate\"")
                    || line.contains("\"reply\":\"set_document\""))
                    && let Ok(v) = serde_json::from_str(&line)
                    && reader.send(Input::Message(v)).is_err()
                {
                    break;
                }
            }
            let _ = reader.send(Input::End);
        });
        thread::spawn(move || {
            let mut requests = VecDeque::new();
            let mut last = 0;
            let mut target = None;
            let mut ack = None;
            let mut early = None;
            let mut fonts = HashMap::new();
            while let Ok(event) = rx.recv() {
                let update = match event {
                    Input::End => break,
                    Input::Edit(serial, file, text, geometry) => {
                        last = serial;
                        ack = None;
                        early = None;
                        target = geometry;
                        let line = json!({"cmd":"set_document","path":file,"text":text});
                        if writeln!(stdin, "{line}")
                            .and_then(|_| stdin.flush())
                            .is_err()
                        {
                            break;
                        }
                        requests.push_back(serial);
                        continue;
                    }
                    Input::Message(v) if v["reply"] == "set_document" => {
                        if requests.pop_front() != Some(last) {
                            continue;
                        }
                        if v["result"]["routed"] != "fast" {
                            target = None;
                            continue;
                        }
                        ack = v["result"]["edit_id"].as_u64();
                        let Some(frame) = early.take() else { continue };
                        frame
                    }
                    Input::Message(v) => {
                        if target.is_none() {
                            continue;
                        }
                        if ack.is_none() {
                            early = Some(v);
                            continue;
                        }
                        v
                    }
                };
                if update["edit_id"].as_u64() != ack
                    || update["status"] != "ok"
                    || update["context_stale"] == true
                {
                    continue;
                }
                if let Some(t) = target.take()
                    && let Some(frame) = raster(&update, &t, &mut fonts)
                {
                    let _ = tx.send((last, frame));
                    ctx.request_repaint();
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
        let _ = self
            .input
            .send(Input::Edit(self.serial, file.into(), text.into(), target));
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
    if baselines.len() != rows.len() || frag["first_line"] != 1 {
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
                (y + num(&item[5])?) * BP * DENSITY,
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
