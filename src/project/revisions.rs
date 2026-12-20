use crate::project::{self, Inputs};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use similar::{Algorithm, DiffTag, capture_diff_slices};
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Write},
    ops::Range,
    path::{Component, Path, PathBuf},
};

pub const FILE: &str = ".lowerleaf/revisions.json";

pub fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

/// Byte ranges within each version, on Unicode word boundaries.
pub fn word_changes(old: &str, new: &str) -> [Vec<std::ops::Range<usize>>; 2] {
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(15))
        .diff_unicode_words(old, new);
    let mut ranges = [Vec::new(), Vec::new()];
    let mut offsets = [0; 2];
    for piece in diff.iter_all_changes() {
        for side in 0..2 {
            if (side == 0 && piece.tag() == similar::ChangeTag::Insert)
                || (side == 1 && piece.tag() == similar::ChangeTag::Delete)
            {
                continue;
            }
            let start = offsets[side];
            offsets[side] += piece.value().len();
            if piece.tag() != similar::ChangeTag::Equal {
                ranges[side].push(start..offsets[side]);
            }
        }
    }
    ranges
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub file: PathBuf,
    pub old: String,
    pub new: String,
    anchor: Anchor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    insertion: Option<(String, usize)>,
    #[serde(default)]
    detached: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    version: String,
    start: usize,
    occurrences: usize,
    left: String,
    right: String,
}

impl Anchor {
    pub fn at(source: &str, version: &str, range: Range<usize>) -> Self {
        let at = range.start;
        let end = range.end;
        let left = &source[..at];
        Self {
            version: version.into(),
            start: at,
            occurrences: if end == at {
                0
            } else {
                source.matches(&source[range]).count()
            },
            left: left[left.char_indices().rev().nth(47).map_or(0, |(i, _)| i)..].into(),
            right: source[end..].chars().take(48).collect(),
        }
    }
    pub fn locate(&self, text: &str, version: &str, quote: &str) -> Option<Range<usize>> {
        let at = if self.version == version {
            let end = self.start.checked_add(quote.len())?;
            return (text.get(self.start..end) == Some(quote)).then_some(self.start..end);
        } else if quote.is_empty() {
            let joint = format!("{}{}", self.left, self.right);
            if joint.is_empty() {
                return None;
            }
            let mut matches = text.match_indices(&joint).filter(|(at, _)| {
                (!self.left.is_empty() || *at == 0)
                    && (!self.right.is_empty() || *at + joint.len() == text.len())
            });
            let at = matches.next()?.0 + self.left.len();
            if matches.next().is_some() {
                return None;
            }
            at
        } else {
            if text.matches(quote).count() != self.occurrences {
                return None;
            }
            let mut matches = text.match_indices(quote);
            let first = matches.next()?.0;
            if matches.next().is_none() {
                // A surviving duplicate elsewhere must not inherit a deleted paragraph.
                let left = self.left.trim_end().lines().next_back().unwrap_or("");
                let right = self.right.trim_start().lines().next().unwrap_or("");
                let prefix = &text[..first];
                let suffix = &text[first + quote.len()..];
                let evidence = (!left.is_empty() && prefix.trim_end().ends_with(left))
                    || (!right.is_empty() && suffix.trim_start().starts_with(right))
                    || (self.left.is_empty() && prefix.is_empty())
                    || (self.right.is_empty() && suffix.is_empty());
                if !evidence {
                    return None;
                }
                first
            } else {
                let mut exact = text.match_indices(quote).filter(|(i, _)| {
                    text[..*i].ends_with(&self.left)
                        && text[*i + quote.len()..].starts_with(&self.right)
                        && (!self.left.is_empty() || *i == 0)
                        && (!self.right.is_empty() || *i + quote.len() == text.len())
                });
                let at = exact.next()?.0;
                if exact.next().is_some() {
                    return None;
                }
                at
            }
        };
        Some(at..at + quote.len())
    }
}

impl Change {
    // Offsets and neighbouring text can change when the reader accepts another paragraph.
    fn variant(&self) -> String {
        let mut hash = Sha256::new();
        for part in [self.id.as_bytes(), self.old.as_bytes(), self.new.as_bytes()] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        format!("{:x}", hash.finalize())
    }
    fn locate(&self, text: &str, version: &str) -> Option<Range<usize>> {
        if self.detached {
            None
        } else {
            self.anchor.locate(text, version, &self.old)
        }
    }
    fn anchor(&mut self, text: &str, version: &str, at: usize) {
        self.anchor = Anchor::at(text, version, at..at + self.old.len());
    }
}

// Paragraph tokens own their trailing separator. A physical line break inside prose
// stays in the same token. Standalone TeX structure has its own decision boundary.
pub(crate) fn paragraphs(text: &str) -> Vec<&str> {
    let mut cuts = vec![0];
    let mut end = 0;
    let mut boundary = false;
    let mut closing: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let content = line.trim();
        if let Some(delimiter) = &closing {
            end += line.len();
            if content.contains(delimiter) {
                closing = None;
                boundary = true;
            }
            continue;
        }
        let block = if let Some(rest) = content.strip_prefix(r"\begin{")
            && let Some((name, _)) = rest.split_once('}')
            && matches!(
                name.trim_end_matches('*'),
                "equation"
                    | "align"
                    | "alignat"
                    | "gather"
                    | "multline"
                    | "displaymath"
                    | "figure"
                    | "table"
                    | "tabular"
                    | "verbatim"
                    | "lstlisting"
                    | "tikzpicture"
            ) {
            Some(format!(r"\end{{{name}}}"))
        } else if content.starts_with(r"\[") {
            Some(r"\]".into())
        } else if content.starts_with("$$") {
            Some("$$".into())
        } else {
            None
        };
        if let Some(delimiter) = block {
            if end != 0 {
                cuts.push(end);
            }
            end += line.len();
            boundary = true;
            if !content[1..].contains(&delimiter) {
                closing = Some(delimiter);
            }
            continue;
        }
        let command = content.strip_prefix('\\').map(|s| {
            s.split(|c: char| !c.is_ascii_alphabetic())
                .next()
                .unwrap_or("")
        });
        let structure = matches!(
            command,
            Some(
                "begin"
                    | "end"
                    | "part"
                    | "chapter"
                    | "section"
                    | "subsection"
                    | "subsubsection"
                    | "paragraph"
                    | "subparagraph"
                    | "item"
                    | "par"
                    | "documentclass"
                    | "usepackage"
                    | "maketitle"
                    | "setcounter"
                    | "input"
                    | "include"
            )
        ) || matches!(content, "\\[" | "\\]" | "$$");
        if end != 0 && !content.is_empty() && (boundary || structure) {
            cuts.push(end);
        }
        end += line.len();
        boundary = content.is_empty() || (structure && command != Some("item"));
    }
    cuts.push(end);
    cuts.windows(2)
        .filter(|p| p[0] < p[1])
        .map(|p| &text[p[0]..p[1]])
        .collect()
}

fn differences(base: &str, next: &str) -> Vec<(Range<usize>, String)> {
    let old = paragraphs(base);
    let new = paragraphs(next);
    let mut offsets = vec![0];
    for s in &old {
        offsets.push(offsets.last().unwrap() + s.len());
    }
    let mut changes = Vec::new();
    for op in capture_diff_slices(Algorithm::Patience, &old, &new) {
        if op.tag() == DiffTag::Equal {
            continue;
        }
        let (a, b) = (op.old_range(), op.new_range());
        if a.is_empty() {
            for j in b {
                changes.push((offsets[a.start]..offsets[a.start], new[j].into()));
            }
        } else if b.is_empty() {
            for i in a {
                changes.push((offsets[i]..offsets[i + 1], String::new()));
            }
        } else if a.len() == b.len() {
            for (i, j) in a.zip(b) {
                changes.push((offsets[i]..offsets[i + 1], new[j].to_owned()));
            }
        } else {
            changes.push((offsets[a.start]..offsets[a.end], new[b].concat()));
        }
    }
    changes
}

#[derive(Clone, Serialize, Deserialize)]
struct Acceptance {
    id: String,
    file: PathBuf,
    before: String,
    after: String,
    // Anchors after the known edit, including offsets of identical neighbouring paragraphs.
    remaining: Vec<Change>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Revisions {
    schema: u32,
    pub pending: Vec<Change>,
    closed: BTreeSet<String>,
    transaction: Option<Acceptance>,
}
impl Default for Revisions {
    fn default() -> Self {
        Self {
            schema: 1,
            pending: vec![],
            closed: BTreeSet::new(),
            transaction: None,
        }
    }
}

fn checked_source(root: &Path, file: &Path) -> Result<PathBuf> {
    ensure!(
        project::editable(file)
            && file.components().all(|c| matches!(c, Component::Normal(_)))
            && !file.components().any(|c| {
                let part = c.as_os_str().to_string_lossy();
                part.contains(':')
                    || part.eq_ignore_ascii_case(".git")
                    || part.eq_ignore_ascii_case(".lowerleaf")
            }),
        "无效的修订文件路径"
    );
    let path = root.join(file).canonicalize()?;
    ensure!(path.starts_with(root), "文件位于工程外");
    Ok(path)
}

impl Revisions {
    pub fn load(root: &Path) -> Result<Self> {
        let set = Self::read(root)?;
        if set.transaction.is_none() {
            return Ok(set);
        }
        let _lock = Self::lock(root)?;
        Self::load_locked(root)
    }
    fn read(root: &Path) -> Result<Self> {
        let path = root.join(FILE);
        let raw = match path.canonicalize() {
            Ok(p) => {
                ensure!(p.starts_with(root), "修订文件位于工程外");
                fs::read(p)?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let set: Self = serde_json::from_slice(&raw).context("无法读取段落建议")?;
        ensure!(set.schema == 1, "未知的修订数据版本");
        Ok(set)
    }
    fn load_locked(root: &Path) -> Result<Self> {
        let mut set = Self::read(root)?;
        if let Some(txn) = set.transaction.take() {
            let version = checked_source(root, &txn.file)
                .ok()
                .and_then(|p| fs::read_to_string(p).ok())
                .map(|s| digest(&s));
            if version.as_ref() == Some(&txn.after) {
                if let Some(c) = set.pending.iter().find(|c| c.id == txn.id) {
                    set.closed.insert(c.variant());
                }
                set.pending.retain(|c| c.file != txn.file);
                set.pending.extend(txn.remaining);
                set.closed.insert(txn.id);
            } else if version.as_ref() != Some(&txn.before)
                && let Some(c) = set.pending.iter_mut().find(|c| c.id == txn.id)
            {
                c.detached = true;
            }
            set.store(root)?;
        }
        Ok(set)
    }
    fn lock(root: &Path) -> Result<fs::File> {
        let dir = root.join(".lowerleaf");
        fs::create_dir_all(&dir)?;
        ensure!(dir.canonicalize()?.starts_with(root), "修订目录位于工程外");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("revisions.lock"))?;
        file.lock()?;
        Ok(file)
    }
    fn store(&self, root: &Path) -> Result<()> {
        let path = root.join(FILE);
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        Ok(())
    }
    fn locations<'a>(&'a self, file: &Path, text: &str) -> Vec<(&'a Change, Option<Range<usize>>)> {
        let mut items = self.pending.iter().filter(|c| c.file == file).peekable();
        if items.peek().is_none() {
            return vec![];
        }
        let version = digest(text);
        let mut result: Vec<_> = items.map(|c| (c, c.locate(text, &version))).collect();
        result.sort_by_key(|(c, r)| {
            (
                r.as_ref().map(|r| (r.start, r.end)),
                c.insertion.as_ref().map(|(_, n)| *n),
            )
        });
        // Overlapping suggestions from independent reviewers require an explicit choice.
        let mut i = 0;
        while i < result.len() {
            let Some(first) = result[i].1.clone() else {
                i += 1;
                continue;
            };
            let mut end = first.end;
            let mut j = i + 1;
            while j < result.len() {
                let r = result[j].1.as_ref().unwrap();
                if r.start >= end && r.start != first.start {
                    break;
                }
                end = end.max(r.end);
                j += 1;
            }
            if j > i + 1 {
                let group = result[i].0.insertion.as_ref().map(|(id, _)| id);
                let mut ordinals = BTreeSet::new();
                let siblings = end == first.start
                    && result[i..j].iter().all(|(c, _)| {
                        c.insertion
                            .as_ref()
                            .is_some_and(|(id, n)| Some(id) == group && ordinals.insert(n))
                    });
                if !siblings {
                    for (_, r) in &mut result[i..j] {
                        *r = None;
                    }
                }
            }
            i = j;
        }
        result
    }
    pub fn project(&self, file: &Path, mut text: String) -> String {
        for (c, r) in self.locations(file, &text).into_iter().rev() {
            if let Some(r) = r {
                text.replace_range(r, &c.new);
            }
        }
        text
    }
    // Ranges in the exact proposed source that SyncTeX indexed.
    pub fn spans(&self, file: &Path, text: &str) -> Vec<(&Change, Range<usize>)> {
        let mut offset = 0isize;
        self.locations(file, text)
            .into_iter()
            .filter_map(|(c, r)| {
                let r = r?;
                let start = r.start.checked_add_signed(offset)?;
                offset += c.new.len() as isize - r.len() as isize;
                Some((c, start..start + c.new.len()))
            })
            .collect()
    }
    pub fn inputs(root: &Path, main: &Path, reviewing: bool) -> Result<Inputs> {
        Self::project_inputs(root, Inputs::read(root, main)?, reviewing)
    }
    pub(crate) fn project_inputs(
        root: &Path,
        mut inputs: Inputs,
        reviewing: bool,
    ) -> Result<Inputs> {
        if reviewing {
            let set = Self::load(root)?;
            for (file, text) in &mut inputs.texts {
                *text = set.project(file, std::mem::take(text));
            }
        }
        Ok(inputs)
    }
    pub fn edit(root: &Path, file: &Path, expected: &str, next: &str) -> Result<Self> {
        let _lock = Self::lock(root)?;
        let mut set = Self::load_locked(root)?;
        let src = fs::read_to_string(checked_source(root, file)?)?;
        ensure!(
            set.project(file, src.clone()) == expected,
            "建议稿已在外部更新，请重新载入"
        );
        let existing = set.locations(file, &src);
        let mut available: Vec<_> = existing
            .into_iter()
            .filter_map(|(c, r)| Some((r?, c.clone())))
            .collect();
        set.pending
            .retain(|c| !available.iter().any(|(_, prior)| prior.id == c.id));
        let version = digest(&src);
        let mut insertions = std::collections::BTreeMap::new();
        for (r, replacement) in differences(&src, next) {
            let previous = available
                .iter()
                .position(|(a, c)| *a == r && c.new == replacement)
                .or_else(|| {
                    available
                        .iter()
                        .position(|(a, _)| *a == r || (a.start < r.end && r.start < a.end))
                })
                .map(|i| available.remove(i));
            let (id, prior) = previous
                .map(|(_, c)| (c.id, c.insertion))
                .unwrap_or_else(|| (uuid::Uuid::new_v4().to_string(), None));
            let insertion = r.is_empty().then(|| {
                let (group, n) = insertions
                    .entry(r.start)
                    .or_insert_with(|| (prior.map_or_else(|| id.clone(), |(group, _)| group), 0));
                let order = *n;
                *n += 1;
                (group.clone(), order)
            });
            let c = Change {
                id,
                file: file.into(),
                old: src[r.clone()].into(),
                new: replacement,
                anchor: Anchor::at(&src, &version, r),
                insertion,
                detached: false,
            };
            set.pending.push(c);
        }
        ensure!(
            set.project(file, src) == next,
            "此段有重叠建议，请先在审阅栏取舍"
        );
        for (_, c) in available {
            set.closed.insert(c.variant());
            set.closed.insert(c.id);
        }
        set.store(root)?;
        Ok(set)
    }
    pub fn import(root: &Path, other: &Self) -> Result<usize> {
        let _lock = Self::lock(root)?;
        let mut local = Self::load_locked(root)?;
        let mut count = 0;
        for source in &other.pending {
            let variant = source.variant();
            if local.closed.contains(&variant)
                || local.pending.iter().any(|c| {
                    c.id == source.id
                        && c.file == source.file
                        && c.old == source.old
                        && c.new == source.new
                })
            {
                continue;
            }
            let mut change = source.clone();
            if local.closed.contains(&source.id) || local.pending.iter().any(|c| c.id == change.id)
            {
                // Two reviewers may have continued editing a shared suggestion independently.
                change.id = variant;
            }
            if !local.closed.contains(&change.id)
                && !local.pending.iter().any(|c| c.id == change.id)
            {
                local.pending.push(change);
                count += 1;
            }
        }
        if count > 0 {
            local.store(root)?;
        }
        Ok(count)
    }
    pub fn decide(root: &Path, shown: &Change, accept: bool) -> Result<Self> {
        let _lock = Self::lock(root)?;
        let mut set = Self::load_locked(root)?;
        ensure!(
            set.pending.iter().any(|c| c == shown),
            "这条建议已更新，请重新查看"
        );
        if accept {
            let path = checked_source(root, &shown.file)?;
            let before = fs::read_to_string(&path)?;
            let version = digest(&before);
            let range = shown
                .locate(&before, &version)
                .context("原段已改变或有多个候选，无法自动接受。可复制建议并重新选段。")?;
            let mut after = before.clone();
            after.replace_range(range.clone(), &shown.new);
            let next = digest(&after);
            let mut remaining: Vec<_> = set
                .pending
                .iter()
                .filter(|c| c.file == shown.file && c.id != shown.id)
                .cloned()
                .collect();
            for c in &mut remaining {
                if let Some(r) = c.locate(&before, &version) {
                    if r.is_empty()
                        && range.is_empty()
                        && r.start == range.start
                        && let (Some((a, n)), Some((b, m))) = (&shown.insertion, &c.insertion)
                        && a == b
                        && n != m
                    {
                        let at = r.start + if m > n { shown.new.len() } else { 0 };
                        c.anchor(&after, &next, at);
                    } else if r.start >= range.end && r.start != range.start {
                        c.anchor(&after, &next, r.start - range.len() + shown.new.len());
                    } else if r.end <= range.start && r.start != range.start {
                        c.anchor(&after, &next, r.start);
                    } else {
                        c.detached = true;
                    }
                }
            }
            set.transaction = Some(Acceptance {
                id: shown.id.clone(),
                file: shown.file.clone(),
                before: version,
                after: next,
                remaining,
            });
            set.store(root)?;
            project::save(&path, &before, &after)?;
            return Self::load_locked(root);
        } else {
            set.pending.retain(|c| c.id != shown.id);
            set.closed.insert(shown.variant());
            set.closed.insert(shown.id.clone());
        }
        set.store(root)?;
        Ok(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_edits_and_interrupted_insertions_keep_their_anchors() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let file = Path::new("chapter.tex");
        let path = root.join(file);
        let base = "甲。\r\n\r\n乙。\r\n\r\n";
        fs::write(&path, base)?;
        let added = "甲。\r\n\r\nFirst.\r\n\r\nSecond.\r\n\r\n乙。\r\n\r\n";
        let proposed = Revisions::edit(&root, file, base, added)?;
        assert_eq!(proposed.pending.len(), 2);
        let second = proposed
            .pending
            .iter()
            .find(|c| c.new.starts_with("Second"))
            .unwrap()
            .clone();
        let next = Revisions::decide(&root, &second, true)?;
        assert_eq!(
            fs::read_to_string(&path)?,
            "甲。\r\n\r\nSecond.\r\n\r\n乙。\r\n\r\n"
        );
        let first = next.pending[0].clone();
        let before = fs::read_to_string(&path)?;
        let mut interrupted = next;
        interrupted.transaction = Some(Acceptance {
            id: first.id.clone(),
            file: file.into(),
            before: digest(&before),
            after: digest(added),
            remaining: vec![],
        });
        interrupted.store(&root)?;
        fs::write(&path, added)?;
        let reopened = Revisions::load(&root)?;
        assert!(reopened.pending.is_empty());
        assert!(Revisions::decide(&root, &first, true).is_err());
        assert_eq!(Revisions::import(&root, &proposed)?, 0);
        assert_eq!(fs::read_to_string(&path)?, added);

        let base = "Opening.\n\nRepeated.\n\nSeparator.\n\nRepeated.\n\nClosing.\n";
        fs::write(&path, base)?;
        let desired = base.replacen("Repeated.", "Changed.", 1);
        let set = Revisions::edit(&root, file, base, &desired)?;
        let original = set.pending[0].clone();
        fs::write(&path, base.replacen("Repeated.\n\n", "", 1))?;
        assert!(Revisions::decide(&root, &original, true).is_err());
        assert!(fs::read_to_string(&path)?.contains("Repeated."));
        let external = format!("% 外部补充\n{base}");
        fs::write(&path, &external)?;
        Revisions::decide(&root, &original, true)?;
        assert_eq!(
            fs::read_to_string(&path)?,
            external.replacen("Repeated.", "Changed.", 1)
        );
        let base = "One sentence. Another sentence.\r\n\r\n";
        fs::write(&path, base)?;
        let split = base.replace(" Another", "\r\n\r\nAnother");
        let set = Revisions::edit(&root, file, base, &split)?;
        assert_eq!(set.pending.len(), 1);
        Revisions::decide(&root, &set.pending[0], true)?;
        let set = Revisions::edit(&root, file, &split, base)?;
        assert_eq!(set.pending.len(), 1);
        assert_eq!(set.project(file, split), base);
        Ok(())
    }
}
