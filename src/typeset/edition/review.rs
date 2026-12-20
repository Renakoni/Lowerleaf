use super::Edition;
use crate::{
    project::{
        Inputs,
        revisions::{self, Change, Revisions},
    },
    typeset::mapping,
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeSet,
    ops::Range,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub struct Passage {
    pub page: usize,
    pub bounds: [f32; 4],
    pub emphasis: Vec<[f32; 4]>,
}

pub struct ReviewMark {
    pub change: Change,
    pub line: usize,
    pub old: Vec<Passage>,
    pub new: Vec<Passage>,
}

// A revision can cover an entire float even if just one argument changed.
// Keep that revision intact and narrow the crops only if both PDFs agree.
fn edited_group(before: &str, after: &str) -> Option<[Range<usize>; 2]> {
    let (a, b) = mapping::changed_bytes(before, after);
    let open = before[..a.start].rfind('{')?;
    let (old, tail) = crate::tex::tex_group(&before[open..], false)?;
    let (new, rest) = crate::tex::tex_group(&after[open..], false)?;
    let start = open + 1;
    (tail == rest && a.end <= start + old.len() && b.end <= start + new.len())
        .then_some([start..start + old.len(), start..start + new.len()])
}

#[test]
fn a_crop_must_include_every_edit() {
    let old = "\\place{img}{实验\n  Before.}\\label{x}";
    let new = "\\place{img}{实验\n  After.}\\label{x}";
    let [a, b] = edited_group(old, new).unwrap();
    assert_eq!(&old[a], "实验\n  Before.");
    assert_eq!(&new[b], "实验\n  After.");
    assert!(edited_group(old, &new.replace("img", "other")).is_none());
    assert!(edited_group(old, &new.replace("{x}", "{y}")).is_none());
}

impl Edition {
    /// Capture native typeset regions, including math, under the SyncTeX identity
    /// for this file. A uniquely matched literal paragraph also includes soft wraps.
    fn passages(
        &self,
        file: &Path,
        span: Range<usize>,
        changed: &[Range<usize>],
        focus: Option<Range<usize>>,
    ) -> Vec<Passage> {
        let source = &self.inputs.texts[file];
        let base = span.start;
        let span = focus
            .as_ref()
            .map_or(span, |r| base + r.start..base + r.end);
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
        let needle = crate::tex::blocks::title(text)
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
            if focus.is_some() && matched.is_none() {
                continue;
            }
            let mut rect = matched.as_ref().map(|(_, b)| *b).unwrap_or_else(|| {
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
            let edited = |r: Range<usize>| {
                changed
                    .iter()
                    .any(|c| base + c.start < r.end && base + c.end > r.start)
            };
            if let Some((ids, _)) = matched
                && let Some(line) = mapping::SourceLine::new(source, span.clone())
            {
                let first = ids[0];
                let words = &page.words[first..=*ids.last().unwrap()];
                line.visit(words, |i, r| {
                    if edited(r) {
                        emphasis.push(words[i].bounds);
                    }
                });
            } else {
                for (i, w) in page
                    .words
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| touches(w.bounds, rect))
                {
                    if (first..=last)
                        .any(|n| mapping::locate(source, n, page, i).is_some_and(edited))
                    {
                        emphasis.push(w.bounds);
                    }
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
    pub(in crate::typeset) fn mark_changes(
        &mut self,
        root: &Path,
        disk: &Inputs,
        original: Option<Arc<Edition>>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let set = Revisions::load(root)?;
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
                let [removed, added] = revisions::word_changes(&change.old, &change.new);
                let prior = original.as_ref().filter(|_| !old_range.is_empty());
                let focused = prior.and_then(|doc| {
                    let [a, b] = edited_group(&change.old, &change.new)?;
                    let old = doc.passages(file, old_range.clone(), &removed, Some(a));
                    let new = self.passages(file, span.clone(), &added, Some(b));
                    (old.len() == 1 && new.len() == 1).then_some((old, new))
                });
                let (old, new) = focused.unwrap_or_else(|| {
                    let old = prior.map_or_else(Vec::new, |doc| {
                        doc.passages(file, old_range, &removed, None)
                    });
                    (old, self.passages(file, span.clone(), &added, None))
                });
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
                    let tex =
                        original
                            .raster(old.page, &AtomicBool::new(false))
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
}
