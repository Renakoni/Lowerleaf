use super::Edition;
use crate::typeset::mapping;
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
};

impl Edition {
    pub fn contains_source_line(&self, page: usize, file: &Path, line: usize) -> bool {
        self.sync.page_lines.get(&(page + 1)).is_some_and(|lines| {
            self.sync
                .aliases
                .iter()
                .any(|(tag, (_, path))| path == file && lines.contains(&(*tag, line)))
        })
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
        self.forward_candidates(file, line)?
            .into_iter()
            .next()
            .context("此行没有可定位的排版结果")
    }

    pub fn forward_heading(
        &self,
        file: &Path,
        line: usize,
        title: &str,
    ) -> Result<(usize, [f32; 4])> {
        let candidates = self.forward_candidates(file, line)?;
        let needle = title.split_whitespace().collect::<String>();
        // A page break on the heading line can give both the old footer and the new title.
        for &(page, [left, top, right, bottom]) in &candidates {
            let words: Vec<_> = self.pages[page]
                .words
                .iter()
                .filter(|w| {
                    let [x, y, r, b] = w.bounds;
                    x <= right + 1. && r >= left - 1. && y <= bottom + 1. && b >= top - 1.
                })
                .cloned()
                .collect();
            if let Some((_, bounds)) = mapping::paragraph_words(&words, &needle) {
                return Ok((page, bounds));
            }
        }
        candidates
            .into_iter()
            .next()
            .context("此行没有可定位的排版结果")
    }

    fn forward_candidates(&self, file: &Path, line: usize) -> Result<Vec<(usize, [f32; 4])>> {
        let alias = self
            .sync
            .aliases
            .values()
            .find_map(|(k, p)| (p == file).then_some(k))
            .context("当前文件没有参与排版")?;
        let mut candidates = self.forward_boxes(line, alias)?;
        candidates.retain(|(page, _)| *page < self.pages.len());
        Ok(candidates)
    }
    pub(super) fn forward_boxes(&self, line: usize, alias: &str) -> Result<Vec<(usize, [f32; 4])>> {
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
pub(super) struct SyncIndex {
    pub(super) aliases: HashMap<usize, (String, PathBuf)>,
    page_lines: HashMap<usize, BTreeSet<(usize, usize)>>,
}

pub(super) fn sync_index(
    src: &Path,
    dest: &Path,
    mirror: &Path,
    inputs: &Inputs,
) -> Result<SyncIndex> {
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
