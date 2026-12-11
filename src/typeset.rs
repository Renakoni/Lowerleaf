use crate::{
    mapping::{self, Page},
    project::Inputs,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::{TempDir, tempdir};

pub fn command(name: &str) -> Command {
    let mut cmd = Command::new(name);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn check(cmd: Command, stop: &AtomicBool, timeout: u64) -> Result<()> {
    check_progress(cmd, stop, timeout, || {})
}

fn check_progress(
    mut cmd: Command,
    stop: &AtomicBool,
    timeout: u64,
    mut progress: impl FnMut(),
) -> Result<()> {
    let mut log = tempfile::tempfile()?;
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .spawn()
        .with_context(|| format!("无法启动 {name}，请检查 TeX Live 和 PATH"))?;
    #[cfg(windows)]
    let _job = crate::windows::job(&child).ok();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let tail = log.metadata()?.len().saturating_sub(16384);
            log.seek(SeekFrom::Start(tail))?;
            let mut bytes = Vec::new();
            log.read_to_end(&mut bytes)?;
            let log = String::from_utf8_lossy(&bytes);
            let reason = log
                .lines()
                .map(str::trim)
                .find(|line| {
                    line.starts_with('!')
                        || line.split_once(": ").is_some_and(|(location, _)| {
                            location
                                .rsplit_once(':')
                                .is_some_and(|(_, n)| n.parse::<usize>().is_ok())
                        })
                })
                .unwrap_or("详见编译日志");
            bail!("{name}：{reason}\n\n{}", log.trim());
        }
        if stop.load(Ordering::Relaxed) || start.elapsed().as_secs() >= timeout {
            #[cfg(windows)]
            {
                let _ = command("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .output();
            }
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} 已取消或超时");
        }
        progress();
        thread::sleep(Duration::from_millis(25));
    }
}

pub fn engine(source: &str) -> &'static str {
    for line in source.trim_start_matches('\u{feff}').lines().take(12) {
        let line = line.trim().to_ascii_lowercase();
        if let Some((key, value)) = line.split_once('=') {
            let key = key.replace([' ', '\t'], "");
            if matches!(
                key.as_str(),
                "%!texprogram" | "%!ts-program" | "%!texengine"
            ) {
                return match value.trim() {
                    "xelatex" => "-xelatex",
                    "pdflatex" => "-pdf",
                    _ => "-lualatex",
                };
            }
        }
    }
    "-lualatex"
}

pub struct Passage {
    pub page: usize,
    pub bounds: [f32; 4],
    pub emphasis: Vec<[f32; 4]>,
}

pub struct ReviewMark {
    pub change: crate::revisions::Change,
    pub line: usize,
    pub old: Vec<Passage>,
    pub new: Vec<Passage>,
}

pub struct Edition {
    pub review_marks: Vec<ReviewMark>,
    pub original: Option<Arc<Edition>>,
    review_textures: Mutex<HashMap<usize, Option<eframe::egui::TextureHandle>>>,
    pub inputs: Arc<Inputs>,
    pub pages: Vec<Page>,
    pub pdf: PathBuf,
    dir: TempDir,
    sync: SyncIndex,
}

impl Edition {
    /// Capture native typeset regions, including math, under the SyncTeX identity
    /// for this file. A uniquely matched literal paragraph also includes soft wraps.
    fn passages(&self, file: &Path, span: Range<usize>, changed: &[Range<usize>]) -> Vec<Passage> {
        let source = &self.inputs.texts[file];
        let text = source[span.clone()].trim_end();
        if let Some(body) = source.find(r"\begin{document}")
            && span.end <= body
        {
            return vec![];
        }
        let first = source[..span.start].matches('\n').count() + 1;
        let last = first + text.matches('\n').count();
        let Some((alias, _)) = self.sync.aliases.values().find(|(_, p)| p == file) else {
            return vec![];
        };
        let needle = crate::blocks::title(text)
            .unwrap_or(text)
            .split_whitespace()
            .collect::<String>();
        let mut areas = std::collections::BTreeMap::<usize, Vec<[f32; 4]>>::new();
        for line in first..=last {
            if !text.is_empty()
                && mapping::line_range(source, line).is_some_and(|r| source[r].trim().is_empty())
            {
                continue;
            }
            for (p, b) in self.forward_boxes(line, alias).unwrap_or_default() {
                if let Some(page) = self.pages.get(p)
                    && (span.is_empty()
                        || self.contains_source_line(p, file, line)
                        || self.contains_source_line(p, file, line + 1))
                    && b.iter().all(|v| v.is_finite())
                    && b[0] < b[2]
                    && b[1] < b[3]
                    && b[1] < page.size[1]
                    && b[3] > 0.
                {
                    areas.entry(p).or_default().push(b);
                }
            }
        }
        let mut result = Vec::new();
        for (p, boxes) in areas {
            let page = &self.pages[p];
            let touches = |a: [f32; 4], b: [f32; 4]| {
                a[0] <= b[2] + 1. && a[2] >= b[0] - 1. && a[1] <= b[3] + 1. && a[3] >= b[1] - 1.
            };
            let matched = (!needle.is_empty())
                .then(|| mapping::paragraph_words(&page.words, &needle))
                .flatten()
                .filter(|(_, r)| boxes.iter().any(|b| touches(*b, *r)));
            let mut rect = matched.map(|(_, b)| b).unwrap_or_else(|| {
                boxes
                    .into_iter()
                    .reduce(|a, b| {
                        [
                            a[0].min(b[0]),
                            a[1].min(b[1]),
                            a[2].max(b[2]),
                            a[3].max(b[3]),
                        ]
                    })
                    .unwrap()
            });
            rect = [
                (rect[0] - 1.).clamp(0., page.size[0]),
                (rect[1] - 1.).clamp(0., page.size[1]),
                (rect[2] + 1.).clamp(0., page.size[0]),
                (rect[3] + 1.).clamp(0., page.size[1]),
            ];
            if rect[0] >= rect[2] || rect[1] >= rect[3] {
                continue;
            }
            let mut emphasis = Vec::new();
            for (i, w) in page
                .words
                .iter()
                .enumerate()
                .filter(|(_, w)| touches(w.bounds, rect))
            {
                if (first..=last).any(|n| {
                    mapping::locate(source, n, page, i).is_some_and(|r| {
                        changed
                            .iter()
                            .any(|c| span.start + c.start < r.end && span.start + c.end > r.start)
                    })
                }) {
                    emphasis.push(w.bounds);
                }
            }
            result.push(Passage {
                page: p,
                bounds: rect,
                emphasis,
            });
        }
        result
    }
    fn mark_changes(
        &mut self,
        root: &Path,
        disk: &Inputs,
        original: Option<Arc<Edition>>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let set = crate::revisions::Revisions::load(root)?;
        for file in set.pending.iter().map(|c| &c.file).collect::<BTreeSet<_>>() {
            let (Some(proposed), Some(accepted)) =
                (self.inputs.texts.get(file), disk.texts.get(file))
            else {
                continue;
            };
            if set.project(file, accepted.clone()) != *proposed {
                continue;
            }
            let mut delta = 0isize;
            for (change, span) in set.spans(file, accepted) {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let old_start = span
                    .start
                    .checked_add_signed(-delta)
                    .context("原段位置已更新")?;
                delta += change.new.len() as isize - change.old.len() as isize;
                let old_range = old_start..old_start + change.old.len();
                let [removed, added] = crate::review::word_changes(&change.old, &change.new);
                let old = original
                    .as_ref()
                    .filter(|_| !old_range.is_empty())
                    .map_or_else(Vec::new, |doc| doc.passages(file, old_range, &removed));
                let new = self.passages(file, span.clone(), &added);
                self.review_marks.push(ReviewMark {
                    change: change.clone(),
                    line: proposed[..span.start].matches('\n').count() + 1,
                    old,
                    new,
                });
            }
        }
        self.original = original;
        Ok(())
    }
    pub fn original_texture(&self, page: usize) -> Option<eframe::egui::TextureHandle> {
        self.original
            .as_ref()?
            .review_textures
            .lock()
            .ok()?
            .get(&page)
            .cloned()
            .flatten()
    }
    pub fn excerpt_failed(&self, page: usize) -> bool {
        self.original
            .as_ref()
            .is_some_and(|d| matches!(d.review_textures.lock().unwrap().get(&page), Some(None)))
    }
    pub fn prepare_excerpts(&self, page: usize, ctx: &eframe::egui::Context) {
        let Some(original) = &self.original else {
            return;
        };
        for mark in &self.review_marks {
            if mark.new.first().is_some_and(|new| new.page == page) {
                for old in &mark.old {
                    if original
                        .review_textures
                        .lock()
                        .unwrap()
                        .contains_key(&old.page)
                    {
                        continue;
                    }
                    let tex = original
                        .raster_named(old.page, &AtomicBool::new(false), "original")
                        .ok()
                        .map(|image| {
                            ctx.load_texture(
                                "original-proof",
                                image,
                                eframe::egui::TextureOptions::LINEAR,
                            )
                        });
                    original
                        .review_textures
                        .lock()
                        .unwrap()
                        .insert(old.page, tex);
                }
            }
        }
    }
    pub fn inspect_paint(&self, page: usize) {
        let p = &self.pages[page];
        p.paint
            .get_or_init(|| crate::proof::Paint::read(&self.pdf, page, p.size));
    }

    pub fn contains_source_line(&self, page: usize, file: &Path, line: usize) -> bool {
        self.sync.page_lines.get(&(page + 1)).is_some_and(|lines| {
            self.sync
                .aliases
                .iter()
                .any(|(tag, (_, path))| path == file && lines.contains(&(*tag, line)))
        })
    }

    pub fn raster(&self, page: usize, stop: &AtomicBool) -> Result<eframe::egui::ColorImage> {
        self.raster_named(page, stop, "page")
    }
    pub fn raster_path(&self, page: usize, name: &str) -> PathBuf {
        self.dir.path().join(format!("{name}-{}.png", page + 1))
    }
    fn raster_named(
        &self,
        page: usize,
        stop: &AtomicBool,
        name: &str,
    ) -> Result<eframe::egui::ColorImage> {
        let png = self.raster_path(page, name);
        if !png.is_file() {
            let mut cmd = command("pdftoppm");
            cmd.args([
                "-f",
                &(page + 1).to_string(),
                "-l",
                &(page + 1).to_string(),
                "-scale-to",
                "1700",
                "-singlefile",
                "-png",
            ])
            .arg(&self.pdf)
            .arg(png.with_extension(""));
            check(cmd, stop, 40)?;
        }
        let img = image::open(png)?.into_rgba8();
        Ok(eframe::egui::ColorImage::from_rgba_unmultiplied(
            [img.width() as usize, img.height() as usize],
            &img,
        ))
    }

    pub fn hit(&self, page: usize, index: usize) -> Result<Hit> {
        let p = self.pages.get(page).context("页面已更新")?;
        let word = p.words.get(index).context("选区已更新")?;
        let [x, y, r, b] = word.bounds;
        let target = format!(
            "{}:{:.3}:{:.3}:proof.pdf",
            page + 1,
            (x + r) / 2.,
            (y + b) / 2.
        );
        let out = command("synctex")
            .args(["edit", "-o"])
            .arg(target)
            .current_dir(self.dir.path())
            .output()?;
        ensure!(out.status.success(), "SyncTeX 无法定位该位置");
        let mut input = None;
        let mut places = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(s) = line.strip_prefix("Input:") {
                input = Some(PathBuf::from(s.trim()));
            }
            if let Some(n) = line
                .strip_prefix("Line:")
                .and_then(|n| n.trim().parse::<usize>().ok())
                && let Some(file) = input.take()
                && let Some(alias) = file.file_name().and_then(|n| n.to_str())
                && let Some(tag) = alias
                    .trim_start_matches('F')
                    .trim_start_matches('_')
                    .parse::<usize>()
                    .ok()
                && let Some((expected_alias, rel)) = self.sync.aliases.get(&tag)
                && alias == expected_alias
                && let Some(text) = self.inputs.texts.get(rel)
            {
                // LuaTeX-ja can attribute a CJK line to the following blank line where TeX
                // ended the paragraph. Its preceding line still has to pass both checks.
                let n = if n > 1
                    && mapping::line_range(text, n).is_some_and(|r| text[r].trim().is_empty())
                {
                    n - 1
                } else {
                    n
                };
                let range = mapping::locate(text, n, p, index);
                if !places.iter().any(|h: &Hit| h.file == *rel && h.line == n) {
                    places.push(Hit {
                        file: rel.into(),
                        line: n,
                        range,
                        alias: alias.into(),
                    });
                }
            }
        }
        ensure!(!places.is_empty(), "此位置未绑定工程内的 UTF-8 源文件");
        let mut hit = places.remove(0);
        // SyncTeX often also returns a neighbouring physical line. Require the top hit's
        // forward box to contain the word and withhold edits if another viable line overlaps.
        if hit.range.is_some() {
            let center = [(x + r) / 2., (y + b) / 2.];
            if !self.forward_contains(&hit, page, center)? {
                hit.range = None;
            }
            for other in places.iter().filter(|other| other.range.is_some()) {
                if self.forward_contains(other, page, center)? {
                    hit.range = None;
                    break;
                }
            }
        }
        // Output routines can attribute a whole column to the end of the
        // document or a float. Recover only from these structural hits.
        else if matches!(
            mapping::line_range(&self.inputs.texts[&hit.file], hit.line)
                .map(|r| self.inputs.texts[&hit.file][r].trim()),
            Some(
                r"\end{document}"
                    | r"\end{table}"
                    | r"\end{figure}"
                    | r"\end{table*}"
                    | r"\end{figure*}"
                    | r"\clearpage"
                    | r"\newpage"
                    | r"\twocolumn"
                    | r"\onecolumn"
            )
        ) {
            let mut verified = None;
            for &(tag, line) in self.sync.page_lines.get(&(page + 1)).into_iter().flatten() {
                let Some((alias, file)) = self.sync.aliases.get(&tag) else {
                    continue;
                };
                let source = &self.inputs.texts[file];
                let Some(span) = mapping::line_range(source, line) else {
                    continue;
                };
                let literal = source[span].trim();
                if literal.contains(['\\', '{', '}', '$', '%', '~', '&', '#', '^', '_'])
                    || !literal.contains(&mapping::printed(&word.text))
                {
                    continue;
                }
                let needle: String = literal.split_whitespace().collect();
                if !mapping::paragraph_words(&p.words, &needle)
                    .is_some_and(|(indices, _)| indices.binary_search(&index).is_ok())
                {
                    continue;
                }
                let Some(range) = mapping::locate(source, line, p, index) else {
                    continue;
                };
                let candidate = Hit {
                    file: file.clone(),
                    line,
                    range: Some(range),
                    alias: alias.clone(),
                };
                if self.forward_contains(&candidate, page, [(x + r) / 2., (y + b) / 2.])? {
                    if verified.is_some() {
                        return Ok(hit);
                    }
                    verified = Some(candidate);
                }
            }
            if let Some(candidate) = verified {
                return Ok(candidate);
            }
        }
        Ok(hit)
    }

    pub fn forward(&self, file: &Path, line: usize) -> Result<(usize, [f32; 4])> {
        let alias = self
            .sync
            .aliases
            .values()
            .find_map(|(k, p)| (p == file).then_some(k))
            .context("当前文件没有参与排版")?;
        self.forward_boxes(line, alias)?
            .into_iter()
            .find(|(p, _)| *p < self.pages.len())
            .context("此行没有可定位的排版结果")
    }
    fn forward_boxes(&self, line: usize, alias: &str) -> Result<Vec<(usize, [f32; 4])>> {
        let out = command("synctex")
            .args([
                "view",
                "-i",
                &format!("{line}:0:{alias}"),
                "-o",
                "proof.pdf",
            ])
            .current_dir(self.dir.path())
            .output()?;
        let mut hits = Vec::new();
        let mut page = 0usize;
        let mut b = [f32::NAN; 4];
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            let Some((key, value)) = l.split_once(':') else {
                continue;
            };
            if key == "Page" {
                page = value.trim().parse().unwrap_or(0);
                b = [f32::NAN; 4];
            }
            if let Some(i) = ["h", "v", "W", "H"].iter().position(|k| *k == key) {
                b[i] = value.trim().parse().unwrap_or(f32::NAN);
                if page > 0 && b.iter().all(|v| v.is_finite()) {
                    hits.push((page - 1, [b[0], b[1] - b[3], b[0] + b[2], b[1]]));
                    b = [f32::NAN; 4];
                }
            }
        }
        Ok(hits)
    }
    fn forward_contains(&self, hit: &Hit, page: usize, point: [f32; 2]) -> Result<bool> {
        Ok(self
            .forward_boxes(hit.line, &hit.alias)?
            .iter()
            .any(|(p, [x, y, r, b])| {
                *p == page
                    && point[0] >= x - 1.
                    && point[0] <= r + 1.
                    && point[1] >= y - 1.
                    && point[1] <= b + 1.
            }))
    }
}

pub struct Hit {
    pub file: PathBuf,
    pub line: usize,
    pub range: Option<Range<usize>>,
    alias: String,
}

// Windows' SyncTeX CLI receives some argv paths in the system codepage while LuaTeX writes
// UTF-8 Input records. The private copy uses ASCII keys of exactly the original byte length:
// all numeric tags, anchor offsets and the author's files remain intact.
struct SyncIndex {
    aliases: HashMap<usize, (String, PathBuf)>,
    page_lines: HashMap<usize, BTreeSet<(usize, usize)>>,
}

fn sync_index(src: &Path, dest: &Path, mirror: &Path, inputs: &Inputs) -> Result<SyncIndex> {
    let mut data = Vec::new();
    flate2::read::GzDecoder::new(fs::File::open(src)?).read_to_end(&mut data)?;
    let mut aliases = HashMap::new();
    let mut page_lines: HashMap<_, BTreeSet<_>> = HashMap::new();
    let mut page = None;
    let decimal = |b: &[u8]| std::str::from_utf8(b).ok()?.trim().parse::<usize>().ok();
    for line in data.split_mut(|b| *b == b'\n') {
        if let Some(n) = line.strip_prefix(b"{") {
            page = decimal(n);
        } else if line.starts_with(b"}") {
            page = None;
        } else if let Some(page) = page
            && matches!(line.first(), Some(b'x' | b'g'))
            && let Some(comma) = line.iter().position(|&c| c == b',')
            && let Some(tag) = decimal(&line[1..comma])
            && aliases.contains_key(&tag)
            && let Some(end) = line[comma + 1..]
                .iter()
                .position(|&c| c == b':' || c == b',')
            && let Some(n) = decimal(&line[comma + 1..comma + 1 + end])
        {
            page_lines.entry(page).or_default().insert((tag, n));
        }
        if !line.starts_with(b"Input:") {
            continue;
        }
        let rest = &mut line[6..];
        let Some(colon) = rest.iter().position(|b| *b == b':') else {
            continue;
        };
        let (tag, tail) = rest.split_at_mut(colon);
        let raw = &mut tail[1..];
        let len = raw.len() - usize::from(raw.ends_with(b"\r"));
        let Ok(path) = std::str::from_utf8(&raw[..len]) else {
            continue;
        };
        let Ok(abs) = mirror.join(path).canonicalize() else {
            continue;
        };
        let Ok(rel) = abs.strip_prefix(mirror) else {
            continue;
        };
        if !crate::project::is_tex(rel) || !inputs.texts.contains_key(rel) {
            continue;
        }
        let tag = std::str::from_utf8(tag)?;
        let alias = format!("F{tag:_>width$}", width = len.saturating_sub(1));
        ensure!(alias.len() == len, "SyncTeX 来源记录太短");
        raw[..len].copy_from_slice(alias.as_bytes());
        aliases.insert(tag.parse()?, (alias, rel.to_path_buf()));
    }
    let mut gz =
        flate2::write::GzEncoder::new(fs::File::create(dest)?, flate2::Compression::fast());
    gz.write_all(&data)?;
    gz.finish()?;
    Ok(SyncIndex {
        aliases,
        page_lines,
    })
}

pub struct Compiler {
    _scratch: Option<TempDir>,
    _lease: Option<fs::File>,
    mirror: PathBuf,
    output: PathBuf,
    previous: Option<Arc<Inputs>>,
}

impl Compiler {
    pub fn new() -> Result<Self> {
        let scratch = tempdir()?;
        let mirror = scratch.path().join("source");
        let output = mirror.join(".lowerleaf");
        fs::create_dir(&mirror)?;
        fs::create_dir(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: None,
            _scratch: Some(scratch),
            _lease: None,
        })
    }
    // Keep one ordinary project warm across launches. latexmk owns its dependency
    // database; it still checks the mirrored sources, figures and bibliography.
    // An overlapping window or temporary manuscript gets its own workspace.
    fn last_project(root: &Path, main: &Path) -> Result<Self> {
        ensure!(
            !root.starts_with(std::env::temp_dir().canonicalize()?),
            "临时工程"
        );
        let local = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
            .context("找不到本地缓存目录")?;
        let cache = local.join("Lowerleaf/tex-work-v1");
        fs::create_dir_all(&cache)?;
        let cache = cache.canonicalize()?;
        ensure!(
            !cache.starts_with(root) && !root.starts_with(&cache),
            "工程与缓存目录重叠"
        );
        let lease = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(cache.join("lock"))?;
        lease.try_lock()?;
        let identity = serde_json::to_vec(&(root, main))?;
        let owner = cache.join("project.json");
        let mirror = cache.join("source");
        let output = mirror.join(".lowerleaf");
        let same = fs::read(&owner).ok().as_ref() == Some(&identity);
        let mut previous = same.then(|| Inputs::read(&mirror, main).ok()).flatten();
        if previous.is_none() || cache.join("building").exists() {
            previous = None;
            if mirror.exists() {
                ensure!(
                    mirror.canonicalize()?.parent() == Some(cache.as_path()),
                    "缓存目录位置已改变"
                );
                fs::remove_dir_all(&mirror)?;
            }
            fs::write(owner, identity)?;
        }
        fs::create_dir_all(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: previous.map(Arc::new),
            _scratch: None,
            _lease: Some(lease),
        })
    }
    pub fn compile(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
    ) -> Result<Edition> {
        self.compile_with_preview(root, main, inputs, stop, None)
    }
    fn compile_with_preview(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
        mut preview: Option<&dyn Fn(eframe::egui::ColorImage)>,
    ) -> Result<Edition> {
        let building = self
            ._lease
            .as_ref()
            .map(|_| self.mirror.with_file_name("building"));
        if let Some(path) = &building {
            fs::write(path, [])?;
        }
        inputs
            .mirror(root, &self.mirror, self.previous.as_deref())
            .context("无法准备排版工作目录")?;
        // Added files can shadow system packages or change \IfFileExists branches
        // that were absent from the previous recorder file.
        let changed_paths = self
            .previous
            .as_ref()
            .is_some_and(|old| !old.paths().eq(inputs.paths()));
        self.previous = Some(inputs.clone());
        let stem = main.file_stem().context("无主文件名")?;
        let artifact = |ext: &str| {
            let mut name = stem.to_os_string();
            name.push(".");
            name.push(ext);
            self.output.join(name)
        };
        let mut cmd = command("latexmk");
        cmd.current_dir(&self.mirror).arg("-norc");
        if changed_paths {
            cmd.arg("-g");
        }
        let preview_dir = preview
            .filter(|_| !artifact("pdf").exists())
            .and_then(|_| tempdir().ok());
        if let Some(dir) = &preview_dir {
            let rc = dir.path().join("cover.latexmkrc");
            if fs::write(&rc, include_bytes!("first_page.latexmkrc")).is_ok() {
                cmd.arg("-r")
                    .arg(rc)
                    .env("LOWERLEAF_PASS_PDF", artifact("pdf"))
                    .env("LOWERLEAF_COVER", dir.path().join("cover"));
            }
        }
        cmd.args([
            engine(&inputs.texts[main]),
            "-synctex=1",
            "-file-line-error",
            "-interaction=nonstopmode",
            "-halt-on-error",
            "-no-shell-escape",
        ])
        .arg("-outdir=.lowerleaf")
        .arg(Path::new(".").join(main));
        let cover = preview_dir.as_ref().map(|d| d.path().join("cover.png"));
        check_progress(cmd, stop, 120, || {
            if preview.is_some()
                && let Some(path) = &cover
                && path.is_file()
                && let Some(send) = preview.take()
                && let Ok(image) = image::open(path)
            {
                let image = image.into_rgba8();
                send(eframe::egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    &image,
                ));
            }
        })
        .context("TeX 排版未完成")?;
        let dir = tempdir()?;
        let pdf = dir.path().join("proof.pdf");
        fs::copy(artifact("pdf"), &pdf).context("无法读取排版生成的 PDF")?;
        let sync = sync_index(
            &artifact("synctex.gz"),
            &dir.path().join("proof.synctex.gz"),
            &self.mirror,
            &inputs,
        )
        .context("PDF 已生成，无法建立 SyncTeX 源码索引")?;
        let xml = dir.path().join("words.xml");
        let mut cmd = command("pdftotext");
        cmd.args(["-enc", "UTF-8", "-bbox-layout"])
            .arg(&pdf)
            .arg(&xml);
        check(cmd, stop, 40).context("PDF 已生成，无法提取文字坐标")?;
        let edition = Edition {
            review_marks: Vec::new(),
            review_textures: Default::default(),
            original: None,
            pages: mapping::pages(&fs::read_to_string(xml).context("无法读取 PDF 文字坐标")?)
                .context("PDF 已生成，无法解析文字坐标")?,
            inputs,
            pdf,
            dir,
            sync,
        };
        if let Some(path) = building {
            fs::remove_file(path)?;
        }
        Ok(edition)
    }
}

pub enum Event {
    Changed(Arc<Inputs>),
    FirstPage(eframe::egui::ColorImage),
    Built(Arc<Edition>),
    Error(String),
}

pub struct Worker {
    pub events: mpsc::Receiver<(u64, Event)>,
    wake: mpsc::Sender<()>,
    revision: Arc<AtomicU64>,
    edited: Arc<Mutex<Option<Instant>>>,
    stop: Arc<AtomicBool>,
    review: Arc<AtomicBool>,
}
impl Worker {
    pub fn start(root: PathBuf, main: PathBuf, ctx: eframe::egui::Context) -> Self {
        let (tx, events) = mpsc::channel();
        let (wake, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let review = Arc::new(AtomicBool::new(false));
        let mode = review.clone();
        let revision = Arc::new(AtomicU64::new(0));
        let latest = revision.clone();
        let edited = Arc::new(Mutex::new(None::<Instant>));
        let activity = edited.clone();
        thread::spawn(move || {
            let publish = |rev, e| {
                let _ = tx.send((rev, e));
                ctx.request_repaint();
            };
            let mut compiler =
                match Compiler::last_project(&root, &main).or_else(|_| Compiler::new()) {
                    Ok(c) => c,
                    Err(e) => {
                        publish(latest.load(Ordering::Acquire), Event::Error(e.to_string()));
                        return;
                    }
                };
            let mut accepted_edition: Option<Arc<Edition>> = None;
            let mut observed = None;
            let mut previous_revision = 0;
            while !cancelled.load(Ordering::Relaxed) {
                // A saved intermediate revision can arrive halfway through a typing burst.
                // Wait for quiet before handing TeX the mirror. Explicit refresh clears this delay.
                let quiet = activity.lock().unwrap().map_or(Duration::ZERO, |t| {
                    Duration::from_millis(360).saturating_sub(t.elapsed())
                });
                if !quiet.is_zero() {
                    if rx.recv_timeout(quiet) == Err(mpsc::RecvTimeoutError::Disconnected) {
                        break;
                    }
                    continue;
                }
                let rev = latest.load(Ordering::Acquire);
                let reviewing = mode.load(Ordering::Acquire);
                let read = || crate::revisions::Revisions::inputs(&root, &main, reviewing);
                match read() {
                    Ok(input)
                        if previous_revision != rev || Some(&input) != observed.as_deref() =>
                    {
                        let input = Arc::new(input);
                        let first = observed.is_none();
                        observed = Some(input.clone());
                        previous_revision = rev;
                        publish(rev, Event::Changed(input.clone()));
                        let cover = |image| publish(rev, Event::FirstPage(image));
                        let result = compiler
                            .compile_with_preview(
                                &root,
                                &main,
                                input.clone(),
                                &cancelled,
                                first.then_some(&cover),
                            )
                            .and_then(|mut doc| {
                                if reviewing && latest.load(Ordering::Acquire) == rev {
                                    let disk = Arc::new(Inputs::read(&root, &main)?);
                                    if *disk != *input
                                        && !accepted_edition
                                            .as_ref()
                                            .is_some_and(|d| d.inputs == disk)
                                    {
                                        accepted_edition = Compiler::new()
                                            .and_then(|mut c| {
                                                c.compile(&root, &main, disk.clone(), &cancelled)
                                            })
                                            .ok()
                                            .map(Arc::new);
                                    }
                                    let original = accepted_edition
                                        .as_ref()
                                        .filter(|d| d.inputs == disk)
                                        .cloned();
                                    doc.mark_changes(&root, &disk, original, &cancelled)?;
                                }
                                Ok(doc)
                            });
                        if cancelled.load(Ordering::Relaxed) {
                            break;
                        }
                        // Keep latexmk's completed auxiliary files for the next pass, but never
                        // publish a superseded PDF or an error from a superseded revision.
                        if latest.load(Ordering::Acquire) != rev
                            || !read().is_ok_and(|now| now == *input)
                        {
                            observed = None;
                            continue;
                        }
                        match result {
                            Ok(edition) => {
                                let edition = Arc::new(edition);
                                if !reviewing {
                                    accepted_edition = Some(edition.clone());
                                }
                                publish(rev, Event::Built(edition));
                            }
                            Err(e) => publish(rev, Event::Error(format!("{e:#}"))),
                        }
                    }
                    Err(e) => {
                        observed = None;
                        publish(rev, Event::Error(format!("{e:#}")));
                    }
                    _ => {}
                }
                match rx.recv_timeout(Duration::from_millis(550)) {
                    Ok(()) => while rx.try_recv().is_ok() {},
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(_) => break,
                }
            }
        });
        Self {
            events,
            wake,
            revision,
            edited,
            stop,
            review,
        }
    }
    pub fn set_review(&self, active: bool, rebuild: bool) {
        self.review.store(active, Ordering::Release);
        if rebuild {
            self.refresh();
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
    pub fn editing(&self) {
        *self.edited.lock().unwrap() = Some(Instant::now());
    }
    pub fn saved(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        let _ = self.wake.send(());
    }
    pub fn refresh(&self) {
        *self.edited.lock().unwrap() = None;
        self.saved();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.wake.send(());
    }
}
