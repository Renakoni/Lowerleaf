mod around;
use super::Edition;
use crate::typeset::mapping;
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Read,
    ops::Range,
    path::{Path, PathBuf},
};

#[derive(Default, Clone, Copy, PartialEq)]
pub(in crate::typeset) struct LineContext {
    pub width: i32,
    pub indent: i32,
    pub previous_depth: Option<i32>,
    pub next_height: Option<i32>,
    pub overflow_edge: Option<f32>,
}

impl Edition {
    // Keep the exact scaled points, before the page offset is added.
    // Equal-width columns with different origins are ambiguous.
    pub(in crate::typeset) fn column_x(&self, page: usize, width: i32) -> Option<i64> {
        let mut xs = self
            .sync
            .boxes
            .get(&(page + 1))?
            .iter()
            .filter(|b| b.width == width)
            .map(|b| b.raw);
        let first = xs.next()?;
        xs.all(|x| x == first).then_some(i64::from(first))
    }

    pub fn contains_source_line(&self, page: usize, file: &Path, line: usize) -> bool {
        self.sync.page_lines.get(&(page + 1)).is_some_and(|lines| {
            self.sync
                .aliases
                .iter()
                .any(|(tag, (_, path))| path == file && lines.contains(&(*tag, line)))
        })
    }

    // Keep the parent of a candidate line through the last shipout. A
    // footer and nested CJK boxes may follow the last line of body text.
    fn end_rows(&self) -> impl Iterator<Item = (&LineBox, &LineBox)> {
        let rows = self.sync.boxes.get(&self.pages.len());
        self.sync
            .end_rows
            .iter()
            .filter_map(move |(i, column)| Some((rows?.get(*i)?, column)))
    }

    // Reserve 18 bp of headroom. LuaTeX records the top of the vbox,
    // whereas pdfTeX and XeTeX give its reference point at the bottom.
    pub(in crate::typeset) fn last_space(&self, y: f32, lua: bool) -> Option<i32> {
        let mut rows = self
            .end_rows()
            .filter(|(b, _)| b.height > 0 && (b.y / 65781.76 - y).abs() < 0.15);
        let (row, column) = rows.next()?;
        if rows.next().is_some() {
            return None;
        }
        let height = column.height as f32;
        let top = if lua { column.y } else { column.y - height };
        if row.y - (row.height as f32) + 4. < top || row.y > top + height + 4. {
            return None;
        }
        let room = top + height - row.y - row.depth as f32 - 18. * 65781.76;
        (room > 0.).then_some(room as i32)
    }

    // The shipped blank template uses LuaLaTeX and emits a single empty
    // indented line. Read its exact baseline instead of guessing a margin.
    pub(in crate::typeset) fn empty_line(&self) -> Option<(LineContext, [f32; 2], i32)> {
        let mut rows = self
            .end_rows()
            .filter(|(row, _)| row.height == 0 && row.depth == 0 && row.indent > 0);
        let (row, column) = rows.next()?;
        if rows.next().is_some() || row.y <= column.y || row.indent >= row.width {
            return None;
        }
        let room = column.y + column.height as f32 - row.y - 18. * 65781.76;
        if room <= 0. {
            return None;
        }
        let shape = LineContext {
            width: row.width,
            indent: row.indent,
            ..Default::default()
        };
        Some((
            shape,
            [(row.x + row.indent as f32) / 65781.76, row.y / 65781.76],
            room as i32,
        ))
    }

    // The line before a display determines both its centre and whether TeX
    // uses the short skip. An isolated \[ also generates a zero-height line.
    pub fn display_shape(
        &self,
        page: usize,
        file: &Path,
        lines: Range<usize>,
        standalone: bool,
    ) -> Option<((i32, i32), [f32; 4])> {
        const BP: f32 = 1. / 65781.76;
        let mut boxes = self.sync.boxes.get(&(page + 1))?.iter().filter(|b| {
            lines.contains(&b.line)
                && self
                    .sync
                    .aliases
                    .get(&b.tag)
                    .is_some_and(|(_, p)| p == file)
        });
        let first = boxes.next()?;
        if standalone != (first.height == 0) {
            return None;
        }
        let center = 2. * first.x + first.width as f32;
        let eq = boxes.find(|b| {
            b.line == lines.end - 1
                && b.y > first.y
                && b.width > 0
                && b.width < first.width
                && (2. * b.x + b.width as f32 - center).abs() * BP < 0.1
        })?;
        Some(((first.width, first.indent), eq.bounds()))
    }

    // A tabular sits in a line box with the same baseline, height and
    // depth. Its own width is allowed to change when any cell is edited.
    pub fn table_shape(
        &self,
        page: usize,
        file: &Path,
        lines: Range<usize>,
    ) -> Option<(i32, Option<i32>, [f32; 4])> {
        const EPS: f32 = 0.1 * 65781.76;
        let mut hit = None;
        for group in self.sync.boxes.get(&(page + 1))?.windows(3) {
            let (line, table, row) = (&group[0], &group[1], &group[2]);
            if (row.x, row.width) != (table.x, table.width)
                || !lines.contains(&table.line)
                || table.width >= line.width
                || table.height == 0
                || !self
                    .sync
                    .aliases
                    .get(&table.tag)
                    .is_some_and(|(_, p)| p == file)
                || (table.y, table.height, table.depth) != (line.y, line.height, line.depth)
            {
                continue;
            }
            let gap = table.x - line.x;
            let indent = if (gap - line.indent as f32).abs() < EPS {
                Some(line.indent)
            } else if (2. * gap + (table.width - line.width) as f32).abs() < EPS {
                None
            } else {
                continue;
            };
            if hit.is_some() {
                return None;
            }
            hit = Some((line.width, indent, table.bounds()));
        }
        hit
    }

    // Use the shipped outer box, never the ink width of a short caption.
    // The standard class also emits a smaller nested box for the same line.
    pub fn caption_box(
        &self,
        page: usize,
        file: &Path,
        line: usize,
        glyphs: &[[f32; 2]],
        bounds: [f32; 4],
    ) -> Option<(i32, i64)> {
        const BP: f32 = 1. / 65781.76;
        let y = glyphs.first()?[1];
        if glyphs.iter().any(|g| (g[1] - y).abs() > 0.15) {
            return None;
        }
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let mut found = None;
        for (i, b) in boxes.iter().enumerate() {
            if b.height <= 0
                || b.line != line
                || !self
                    .sync
                    .aliases
                    .get(&b.tag)
                    .is_some_and(|(_, p)| p == file)
                || (b.y * BP - y).abs() >= 0.15
                || b.x * BP >= bounds[0] - 1.
            {
                continue;
            }
            let center = 2. * b.x + b.width as f32;
            // With CJK punctuation compression, the last extracted glyph's
            // nominal advance can extend beyond the actual caption box.
            let centered = boxes.get(i + 1).is_some_and(|inner| {
                (inner.tag, inner.line, inner.y, inner.height, inner.depth)
                    == (b.tag, b.line, b.y, b.height, b.depth)
                    && (inner.x * BP - bounds[0]).abs() < 0.15
                    && (2. * inner.x + inner.width as f32 - center).abs() * BP < 0.15
                    && glyphs
                        .iter()
                        .all(|g| g[0] < (inner.x + inner.width as f32) * BP)
            });
            if centered || (center * BP - bounds[0] - bounds[2]).abs() < 0.4 {
                // Both columns may have exactly this width. Preserve the
                // physical origin of the box on the matching source line.
                let key = (b.width, i64::from(b.raw));
                if found.is_some_and(|v| v != key) {
                    return None;
                }
                found = Some(key);
            }
        }
        found
    }

    // Match an actual shipped line. The enclosing box can be narrower than
    // the document text width even in a single-column article.
    pub(in crate::typeset) fn paragraph_shape(
        &self,
        page: usize,
        accepts: impl Fn(&Path) -> bool,
        glyphs: &[[f32; 2]],
        paragraph: &str,
        opening: bool,
        minipage_end: Option<usize>,
    ) -> Option<(LineContext, usize, i64)> {
        const BP: f32 = 1. / 65781.76;
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let mut first: Option<&LineBox> = None;
        let mut last: Option<&LineBox> = None;
        let mut count = 0;
        let mut overflow_edge = None;
        // A superscript can have a separate TeX box. Validate the outer
        // line here. The live worker still matches each script's exact origin.
        let math = paragraph.contains('$');
        let multiple_paragraphs = paragraph.lines().any(|line| line.trim().is_empty());
        let tolerance = if math { 5.5 } else { 0.05 };
        for row in glyphs.chunk_by(|a, b| (a[1] - b[1]).abs() < tolerance) {
            let mut candidates = boxes.iter().filter(|b| {
                // A top-aligned minipage and the surrounding paragraph can
                // share a baseline. Only the inner lines end at the closing tag.
                b.height > 0
                    && minipage_end.is_none_or(|end| b.line == end)
                    && (b.y * BP - row[0][1]).abs() < 0.15
                    && (b.x * BP) <= row[0][0] + 2.
                    && [Some(&b.tag), self.sync.input_ends.get(&(b.tag, b.line))]
                        .into_iter()
                        .flatten()
                        .any(|tag| self.sync.aliases.get(tag).is_some_and(|(_, p)| accepts(p)))
            });
            let right = |b: &LineBox| (b.x + b.width as f32) * BP;
            let mut fitted = candidates
                .clone()
                .filter(|b| right(b) >= row.last().unwrap()[0]);
            let line = if let Some(line) = fitted.next() {
                if fitted.next().is_some() {
                    return None;
                }
                line
            } else {
                // A long token can run past the nominal box. Require one
                // unique line and verify the protruding glyphs at replay.
                let line = candidates.next()?;
                if math || line.width <= 0 || candidates.next().is_some() {
                    return None;
                }
                overflow_edge = Some(right(line));
                line
            };
            // CJK opening punctuation can hang to the left of the indent.
            // Confirm that the indent is inside that first character's advance.
            let left = (line.x + line.indent as f32) * BP;
            let hanging = opening
                && first.is_none()
                && row.len() > 1
                && (row[0][0]..row[1][0]).contains(&left);
            if !hanging && (left - row[0][0]).abs() > 2. {
                return None;
            }
            if let Some(base) = first {
                if line.x != base.x
                    || line.width != base.width
                    || line.indent != 0 && !(multiple_paragraphs && line.indent == base.indent)
                {
                    return None;
                }
            } else {
                first = Some(line);
            }
            if last.is_some_and(|previous| line.y <= previous.y) {
                return None;
            }
            last = Some(line);
            count += 1;
        }
        // Even a single changed superscript can replace baseline glue by
        // lineskip. Supply TeX with the two adjacent line dimensions.
        let mut shape = LineContext::between(boxes, first?, last?);
        shape.overflow_edge = overflow_edge;
        Some((shape, count, i64::from(first?.raw)))
    }

    // Repeated text may have a unique paragraph endpoint in SyncTeX.
    pub(in crate::typeset) fn occurrence(
        &self,
        page: usize,
        file: &Path,
        end: usize,
        needle: &str,
    ) -> Option<(Vec<usize>, [f32; 4])> {
        let mut tags = self
            .sync
            .aliases
            .iter()
            .filter(|(_, (_, path))| path == file);
        let &tag = tags.next()?.0;
        if tags.next().is_some() {
            return None;
        }
        let (_, count, [l, t, r, b]) = self.math_lines(page, file, end)?;
        // An occurrence in a narrower box or on another page can be a second copy.
        // Count every independent box with this endpoint, including on other pages.
        let all = self
            .sync
            .boxes
            .values()
            .flatten()
            .filter(|row| row.tag == tag && row.line == end && row.height > 0 && !row.inline)
            .take(count + 1)
            .count();
        if all != count {
            return None;
        }
        let words = &self.pages[page].words;
        let mut indices = Vec::new();
        let mut scoped = Vec::new();
        for (i, word) in words.iter().enumerate() {
            let [a, c, x, y] = word.bounds;
            if (l..=r).contains(&((a + x) * 0.5)) && (t..=b).contains(&((c + y) * 0.5)) {
                indices.push(i);
                scoped.push(word.clone());
            }
        }
        // Poppler may emit a separate block per line. The unique TeX
        // paragraph above bounds the search. Require every word in it.
        let (matched, bounds) = mapping::sequence_words(&scoped, needle, true)?;
        (matched.len() == indices.len()).then_some((indices, bounds))
    }

    // Math extraction can put a radical or an upper limit on a separate
    // text row. TeX tags the outer lines with the end of the paragraph.

    fn draft_rows(
        &self,
        page: usize,
        file: &Path,
        end: usize,
        across: bool,
    ) -> Option<Vec<&LineBox>> {
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let rows = boxes.iter().filter(|b| {
            b.height > 0
                && b.line == end
                && self
                    .sync
                    .aliases
                    .get(&b.tag)
                    .is_some_and(|(_, p)| p == file)
        });
        let width = rows.clone().map(|b| b.width).max()?;

        let mut rows: Vec<_> = rows.filter(|b| b.width == width).collect();
        // In a split paragraph the same source line can also tag the
        // overlapping header/footer boxes. Only the full vertical trace
        // may confirm a candidate that ignored a pair at either edge.
        if !across {
            return Some(rows);
        }
        let twins = |a: &LineBox, b: &LineBox| {
            (a.tag, a.x, a.y, a.height, a.depth, a.indent)
                == (b.tag, b.x, b.y, b.height, b.depth, b.indent)
        };
        if let [a, b, c, ..] = rows.as_slice()
            && twins(a, b)
            && c.y > b.y + b.depth as f32 + c.height as f32
        {
            rows.drain(..2);
        }
        if let [.., a, b, c] = rows.as_slice()
            && twins(b, c)
            && a.y + a.depth as f32 + (b.height as f32) < b.y
        {
            rows.truncate(rows.len() - 2);
        }
        Some(rows)
    }

    pub(in crate::typeset) fn fragment(
        &self,
        page: usize,
        file: &Path,
        end: usize,
        across: bool,
    ) -> Option<Fragment> {
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let rows = self.draft_rows(page, file, end, across)?;
        let first = *rows.first()?;
        if rows
            .windows(2)
            .any(|w| w[1].x != first.x || w[1].y <= w[0].y || w[1].indent != 0)
        {
            return None;
        }
        let last = *rows.last()?;
        let mut area = first.bounds();
        area[3] = last.bounds()[3];
        Some(Fragment {
            shape: LineContext::between(boxes, first, last),
            area,
            rows: rows.into_iter().map(|b| (b.height, b.depth, b.y)).collect(),
        })
    }

    pub(in crate::typeset) fn math_lines(
        &self,
        page: usize,
        file: &Path,
        end: usize,
    ) -> Option<(LineContext, usize, [f32; 4])> {
        let f = self.fragment(page, file, end, false)?;
        Some((f.shape, f.rows.len(), f.area))
    }
}

pub(in crate::typeset) struct Fragment {
    pub shape: LineContext,
    pub area: [f32; 4],
    pub rows: Vec<(i32, i32, f32)>,
}

impl LineContext {
    fn between(boxes: &[LineBox], first: &LineBox, last: &LineBox) -> Self {
        let column = boxes.iter().filter(|b| {
            b.height > 0 && b.x < first.x + first.width as f32 && first.x < b.x + b.width as f32
        });
        let above = column
            .clone()
            .filter(|b| b.y + b.depth as f32 <= first.y - first.height as f32 + 4.)
            .max_by_key(|b| (b.y as i64 + b.depth as i64, b.width));
        let below = column
            .filter(|b| b.y - b.height as f32 >= last.y + last.depth as f32 - 4.)
            .min_by_key(|b| (b.y as i64 - b.height as i64, -b.width));
        Self {
            width: first.width,
            indent: first.indent,
            previous_depth: above.map(|b| b.depth),
            next_height: below.map(|b| b.height),
            overflow_edge: None,
        }
    }
}

impl Edition {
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
    boxes: HashMap<usize, Vec<LineBox>>,
    end_rows: Vec<(usize, LineBox)>,
    input_ends: HashMap<(usize, usize), usize>,
}

#[derive(Clone, Copy)]
struct LineBox {
    tag: usize,
    line: usize,
    raw: i32,
    inline: bool,
    x: f32,
    y: f32,
    width: i32,
    indent: i32,
    height: i32,
    depth: i32,
}

impl LineBox {
    fn bounds(&self) -> [f32; 4] {
        [
            self.x,
            self.y - self.height as f32,
            self.x + self.width as f32,
            self.y + self.depth as f32,
        ]
        .map(|v| v / 65781.76)
    }
}

fn line_box(line: &[u8], offset: [f32; 2]) -> Option<LineBox> {
    let mut fields = std::str::from_utf8(&line[1..]).ok()?.trim().split(':');
    let mut source = fields.next()?.split(',');
    let tag = source.next()?.parse().ok()?;
    let number = source.next()?.parse().ok()?;
    let (x, y) = fields.next()?.split_once(',')?;
    let mut dims = fields.next()?.split(',');
    let width = dims.next()?.parse::<i32>().ok()?;
    let height = dims.next()?.parse::<i32>().ok()?;
    let depth = dims.next()?.parse::<i32>().ok()?;
    // Centering and list environments can insert empty alignment boxes.
    // Keep the wide, zero-height pseudo-line TeX uses before a display.
    if width <= 0 || height < 0 {
        return None;
    }
    let raw: i32 = x.parse().ok()?;
    Some(LineBox {
        raw,
        inline: false,
        tag,
        line: number,
        x: raw as f32 + offset[0],
        y: y.parse::<f32>().ok()? + offset[1],
        width,
        indent: 0,
        height,
        depth,
    })
}

// Ending an input file does not end the TeX paragraph. With no final
// blank line, its indent belongs to the child and the enclosing box can
// belong to the blank line immediately after the call in the parent.
fn ends_input(row: &LineBox, parent: &str, file: &Path) -> bool {
    let mut lines = parent.lines().skip(row.line.saturating_sub(2));
    let Some(name) = lines
        .next()
        .and_then(|line| line.trim().strip_prefix(r"\input{")?.strip_suffix('}'))
    else {
        return false;
    };
    let p = Path::new(name);
    (p == file || p.extension().is_none() && p.with_extension("tex") == file)
        && lines
            .next()
            .is_some_and(|line| matches!(line.trim(), "" | r"\par"))
        && parent.matches(r"\input").count() == 1
        && !parent.contains(r"\include{")
}

pub(super) fn sync_index(
    src: &Path,
    dest: &Path,
    mirror: &Path,
    inputs: &Inputs,
) -> Result<(SyncIndex, usize)> {
    let mut data = if src.is_file() {
        fs::read(src)?
    } else {
        // latexmk may reuse a cached build produced with -synctex=1.
        let mut bytes = Vec::new();
        let compressed = fs::File::open(src.with_extension("synctex.gz"))?;
        flate2::read::GzDecoder::new(compressed).read_to_end(&mut bytes)?;
        bytes
    };
    let mut sheets = 0;
    let mut aliases: HashMap<usize, (String, PathBuf)> = HashMap::new();
    let mut input_ends = HashMap::new();
    let mut page_lines: HashMap<_, BTreeSet<_>> = HashMap::new();
    let mut page = None;
    let mut boxes: HashMap<usize, Vec<LineBox>> = HashMap::new();
    let mut offset = [0.; 2];
    let mut columns = Vec::new();
    let mut open_rows = Vec::<Option<usize>>::new();
    let mut end_rows = Vec::new();
    let decimal = |b: &[u8]| std::str::from_utf8(b).ok()?.trim().parse::<usize>().ok();
    for line in data.split_mut(|b| *b == b'\n') {
        if let Some(n) = line.strip_prefix(b"X Offset:") {
            offset[0] = decimal(n).unwrap_or(0) as f32;
        } else if let Some(n) = line.strip_prefix(b"Y Offset:") {
            offset[1] = decimal(n).unwrap_or(0) as f32;
        } else if let Some(n) = line.strip_prefix(b"{") {
            page = decimal(n);
            columns.clear();
            open_rows.clear();
            end_rows.clear();
            sheets += usize::from(page.is_some());
        } else if line.starts_with(b"}") {
            page = None;
        } else if line.starts_with(b"(") && page.is_some() {
            open_rows.push(None);
        } else if line.starts_with(b")") {
            open_rows.pop();
        } else if line.starts_with(b"[") && page.is_some() {
            columns.push(line_box(line, offset));
        } else if line.starts_with(b"]") {
            columns.pop();
        } else if let Some(page) = page
            // XeTeX can encode all adjusted spaces on a justified line as kern records.
            && matches!(line.first(), Some(b'x' | b'g' | b'k'))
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
        if let Some(page) = page
            && matches!(line.first(), Some(b'(' | b'h'))
            && let Some(mut b) = line_box(line, offset)
            && aliases.contains_key(&b.tag)
        {
            let rows = boxes.entry(page).or_default();
            if line[0] == b'(' {
                if let Some(Some(v)) = columns.last()
                    && v.x == b.x
                    && v.width == b.width
                {
                    end_rows.push((rows.len(), *v));
                }
                // LuaTeX-ja puts half-width punctuation in a nested hbox.
                // Exempt only a direct child with the same endpoint and baseline.
                if let Some(&Some(i)) = open_rows.iter().rev().nth(1) {
                    let parent = &rows[i];
                    b.inline = (b.tag, b.line, b.y, b.height, b.depth)
                        == (
                            parent.tag,
                            parent.line,
                            parent.y,
                            parent.height,
                            parent.depth,
                        )
                        && b.width < b.height
                        && b.width < parent.width
                        && b.raw >= parent.raw
                        && i64::from(b.raw) + i64::from(b.width)
                            <= i64::from(parent.raw) + i64::from(parent.width);
                }
                *open_rows.last_mut().unwrap() = Some(rows.len());
                rows.push(b);
            } else if let Some(&i) = open_rows.iter().rev().flatten().find(|&&i| {
                let r = &rows[i];
                (r.x, r.y) == (b.x, b.y)
                    && (r.tag == b.tag
                        || (b.height == 0
                            && b.depth == 0
                            && inputs.texts.len() == 2
                            && ends_input(
                                r,
                                &inputs.texts[&aliases[&r.tag].1],
                                &aliases[&b.tag].1,
                            )))
            }) && b.width < rows[i].width
            {
                let r = &mut rows[i];
                if b.tag != r.tag {
                    input_ends.insert((r.tag, r.line), b.tag);
                }
                r.indent = b.width;
            }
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
    fs::write(dest, data)?;
    Ok((
        SyncIndex {
            aliases,
            page_lines,
            boxes,
            end_rows,
            input_ends,
        },
        sheets,
    ))
}

// Permit only unchanged, final marks. The last visible token gives a candidate,
// never proof by itself. The native worker must still match the original run.
impl Edition {
    pub(super) fn terminal_mark(
        &self,
        page: usize,
        file: &Path,
        end: usize,
        old: &str,
        new: &str,
    ) -> Option<(String, String)> {
        let (prefix, kind, mark) = if let Some((prefix, note)) = old.split_once(r"\footnote{") {
            let body = note.strip_suffix('}')?;
            if body.trim().is_empty()
                || !body
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" .,;:!?'()-".contains(&b))
            {
                return None;
            }
            (prefix, "LLFoot", "")
        } else {
            let (prefix, cite) = old.split_once(r"\cite{")?;
            let (key, dot) = cite.split_once('}')?;
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_:.-".contains(&b))
                || !matches!(dot, "." | "")
            {
                return None;
            }
            (prefix, "LLSquare", dot)
        };
        let changed = new.strip_suffix(&old[prefix.len()..])?;
        if [prefix, changed]
            .iter()
            .any(|line| line.contains(r"\footnote") || line.contains(r"\cite"))
        {
            return None;
        }
        let [l, t, r, b] = self.draft_rows(page, file, end, true)?.last()?.bounds();
        let last = self
            .pages
            .get(page)?
            .words
            .iter()
            .filter(|word| {
                let [x, y, u, v] = word.bounds;
                (l..=r).contains(&((x + u) * 0.5)) && (t..=b).contains(&((y + v) * 0.5))
            })
            .max_by(|a, b| a.bounds[2].total_cmp(&b.bounds[2]))?;
        let token = last.text.strip_suffix(mark)?;
        let number = if kind == "LLFoot" {
            token
        } else {
            token.strip_prefix('[')?.strip_suffix(']')?
        };
        if number.is_empty()
            || number.len() > 5
            || !number.bytes().all(|b| b.is_ascii_digit())
            || number.starts_with('0')
        {
            return None;
        }
        let append = |head: &str| format!(r"{head}\{kind}{{{number}}}{mark}");
        Some((append(prefix), append(changed)))
    }
}
