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

// Direct children of a shipped vertical box, in scaled points. A paragraph
// may continue on another sheet with the same source endpoint but a new x.
#[derive(Clone, Copy, Debug)]
pub(in crate::typeset) struct Row {
    // SyncTeX source tag and line. A single column can contain several files.
    pub end: (usize, usize),
    pub y: i32,
    pub height: i32,
    pub depth: i32,
}

pub(in crate::typeset) struct Column {
    pub x: i32,
    pub width: i32,
    pub padding: i32,
    pub top: i32,
    pub height: i32,
    pub rows: Vec<Row>,
    pub nested: Vec<(i32, [f32; 4])>,
}

impl Edition {
    pub(crate) fn continues_on_next_page(&self, page: usize) -> bool {
        let Some(boxes) = self.sync.boxes.get(&(page + 1)) else {
            return false;
        };
        let Some((row, (y, height))) = boxes
            .iter()
            .filter(|b| b.height > 0 && !b.narrow)
            .filter_map(|b| Some((b, b.column?)))
            .max_by_key(|(b, (_, h))| (*h, b.x as i32, b.y))
        else {
            return false;
        };
        let bottom = if self.driver == "-lualatex" {
            y + height
        } else {
            y
        };
        bottom - row.y <= row.height + row.depth && !self.forced_break((row.tag, row.line))
    }

    pub(in crate::typeset) fn forced_break(&self, (tag, end): (usize, usize)) -> bool {
        let Some((_, file)) = self.sync.aliases.get(&tag) else {
            return true;
        };
        self.inputs
            .texts
            .get(file)
            .and_then(|text| {
                text.lines()
                    .skip(end.saturating_sub(1))
                    .map(|s| s.split('%').next().unwrap_or_default().trim())
                    .find(|s| !s.is_empty())
            })
            .is_some_and(|s| {
                [
                    r"\newpage",
                    r"\clearpage",
                    r"\cleardoublepage",
                    r"\pagebreak",
                    r"\columnbreak",
                ]
                .iter()
                .any(|cmd| s.contains(cmd))
            })
    }

    // Pick a size for a private warm-up glyph. Only real edits decide
    // which paragraph metrics and glyphs may appear on the page.
    pub(in crate::typeset) fn body_sample(&self) -> Option<(i32, i32)> {
        let mut counts = HashMap::new();
        for lines in self.sync.boxes.values() {
            let rows = lines
                .iter()
                .filter(|b| !b.narrow && b.height > 0 && b.column.is_some());
            for (a, b) in rows.clone().zip(rows.skip(1)) {
                if a.tag == b.tag
                    && a.line == b.line
                    && a.column == b.column
                    && a.x == b.x
                    && a.height == b.height
                    && self.sync.aliases.contains_key(&a.tag)
                {
                    let em = a.body_em(self.driver);
                    let leading = b.y - a.y;
                    if em > 0 && leading >= em {
                        *counts.entry((em, leading)).or_insert(0usize) += 1;
                    }
                }
            }
        }
        counts
            .into_iter()
            .max_by_key(|&(size, hits)| (hits, size))
            .map(|(size, _)| size)
    }

    pub(in crate::typeset) fn cjk_body(
        &self,
        page: usize,
        file: &Path,
        end: usize,
    ) -> Option<(i32, i32)> {
        let rows = self.draft_rows(page, file, end, false)?;
        let mut row = *rows.first()?;
        // A fraction on the opening line can enlarge the LuaTeX box.
        // Prefer a repeated height and depth in the same paragraph.
        if self.driver == "-lualatex"
            && let Some(pair) = rows
                .windows(2)
                .find(|p| p[0].height == p[1].height && p[0].depth == p[1].depth && p[0].y < p[1].y)
        {
            row = pair[0];
        }
        let em = row.body_em(self.driver);
        // Prefer two consecutive lines of one paragraph. Section titles
        // and lists often have a different set of vertical skips.
        let boxes =
            self.sync.boxes.get(&(page + 1))?.iter().filter(|b| {
                !b.narrow && b.column.is_some() && b.column == row.column && b.x == row.x
            });
        let leading = boxes
            .clone()
            .zip(boxes.skip(1))
            .filter(|(a, b)| a.height == row.height && b.height == row.height && b.y - a.y >= em)
            .min_by_key(|(a, b)| (a.line != b.line, (row.y - b.y).abs()))
            .map(|(a, b)| b.y - a.y)?;
        Some((em, leading))
    }

    pub(in crate::typeset) fn text_columns(
        &self,
        page: usize,
        width: i32,
        end: Option<(usize, usize)>,
    ) -> Option<Vec<Column>> {
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let matches = |b: &LineBox| {
            !b.narrow
                && b.width == width
                && b.height > 0
                && b.column.is_some()
                && self.sync.aliases.contains_key(&b.tag)
        };
        let endpoint = |b: &LineBox| {
            let key = (b.tag, b.line);
            self.sync.input_ends.get(&key).copied().unwrap_or(key)
        };
        let anchor = boxes
            .iter()
            .filter(|b| matches(b) && end.is_none_or(|n| n == endpoint(b)))
            .max_by_key(|b| {
                (
                    b.column
                        .map(|(_, h)| (self.vertical.has(page, width, h), h)),
                    -(b.x as i32),
                )
            })?;
        let (y, height) = anchor.column?;
        let mut starts: Vec<_> = boxes
            .iter()
            .filter(|b| !b.narrow && b.column == anchor.column && b.width == width)
            .map(|b| b.x as i32)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let padding = starts
            .windows(2)
            .map(|w| (w[1] - w[0] - width) / 2)
            .min()
            .unwrap_or(width);
        if padding < 0 {
            return None;
        }
        // LuaTeX records the top of a vbox, pdfTeX and XeTeX its baseline.
        let top = if self.driver == "-lualatex" {
            y
        } else {
            y.checked_sub(height)?
        };
        starts
            .into_iter()
            .filter(|&x| x >= anchor.x as i32)
            .map(|x| {
                let rows = boxes
                    .iter()
                    .filter(|b| {
                        b.direct
                            && b.column == anchor.column
                            && (b.x as i32 == x && b.width == width
                                || b.narrow
                                    && b.x >= x as f32
                                    && b.x + b.width as f32 <= (x + width) as f32)
                    })
                    // Keep a display's own baseline and skip its empty introduction.
                    .filter(|b| b.height != 0 || b.depth != 0)
                    .map(|b| {
                        (matches(b) || b.narrow).then_some(Row {
                            end: endpoint(b),
                            y: b.y,
                            height: b.height,
                            depth: b.depth,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                if rows.windows(2).any(|w| {
                    w[0].y >= w[1].y || w[0].end.0 == w[1].end.0 && w[0].end.1 > w[1].end.1
                }) {
                    return None;
                }
                let nested = boxes
                    .iter()
                    .filter(|b| {
                        (b.height > 0 || b.depth > 0)
                            && b.width < width
                            && b.x >= x as f32
                            && b.x + b.width as f32 <= x as f32 + width as f32
                            && b.y >= top
                            && b.y <= top + height
                    })
                    .map(|b| (b.y, b.bounds()))
                    .collect();
                Some(Column {
                    x,
                    width,
                    padding,
                    top,
                    height,
                    rows,
                    nested,
                })
            })
            .collect()
    }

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
        self.source_tag(page, file, line).is_some()
    }

    // A contents list or bibliography can displace the page being read.
    // Follow an unchanged line of prose only when it identifies one sheet.
    pub(crate) fn page_after_first_pass(&self, page: usize, next: &Self) -> Option<usize> {
        let (file, line, _) = self
            .sync
            .page_lines
            .get(&(page + 1))?
            .iter()
            .filter_map(|&(tag, line)| {
                let file = &self.sync.aliases.get(&tag)?.1;
                let old = self.inputs.texts.get(file)?;
                let new = next.inputs.texts.get(file)?;
                let text = old[mapping::line_range(old, line)?].trim();
                (text.starts_with(char::is_alphabetic)
                    && text == new[mapping::line_range(new, line)?].trim())
                .then_some((file, line, text.len()))
            })
            .max_by_key(|&(_, _, len)| len)?;
        if next.contains_source_line(page, file, line) {
            return None;
        }
        let mut pages = (0..next.pages.len()).filter(|&p| next.contains_source_line(p, file, line));
        let moved = pages.next()?;
        pages.next().is_none().then_some(moved)
    }

    pub(in crate::typeset) fn source_tag(
        &self,
        page: usize,
        file: &Path,
        line: usize,
    ) -> Option<usize> {
        let lines = self.sync.page_lines.get(&(page + 1))?;
        self.sync.aliases.iter().find_map(|(&tag, (_, path))| {
            (path == file && lines.contains(&(tag, line))).then_some(tag)
        })
    }

    // A float may move a source line. These are hints, not proof of placement.
    fn source_lines(&self, page: usize, file: &Path) -> impl Iterator<Item = usize> {
        self.sync
            .page_lines
            .get(&(page + 1))
            .into_iter()
            .flatten()
            .filter_map(move |(tag, line)| (self.sync.aliases.get(tag)?.1 == file).then_some(*line))
    }

    pub(super) fn page_start(&self, page: usize, file: &Path) -> Option<usize> {
        let line = self.source_lines(page, file).min()?;
        Some(mapping::line_range(self.inputs.texts.get(file)?, line)?.start)
    }

    pub(crate) fn page_source(&self, page: usize, file: &Path) -> Option<std::ops::Range<usize>> {
        let end = self.source_lines(page, file).max()?;
        let last = mapping::line_range(self.inputs.texts.get(file)?, end)?;
        Some(self.page_start(page, file)?..last.end)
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
            .filter(|(b, _)| b.height > 0 && (b.y as f32 / 65781.76 - y).abs() < 0.15);
        let (row, column) = rows.next()?;
        if rows.next().is_some() {
            return None;
        }
        let height = column.height;
        let top = if lua { column.y } else { column.y - height };
        if row.y - row.height + 4 < top || row.y > top + height + 4 {
            return None;
        }
        let room = (top + height - row.y - row.depth) as f32 - 18. * 65781.76;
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
        let room = (column.y + column.height - row.y) as f32 - 18. * 65781.76;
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
            [
                (row.x + row.indent as f32) / 65781.76,
                row.y as f32 / 65781.76,
            ],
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

    // A display can end the paragraph before the empty separator line.
    // Include only the formula box, never its nested script boxes.
    pub(in crate::typeset) fn display_paragraph(
        &self,
        page: usize,
        file: &Path,
        lines: Range<usize>,
    ) -> Option<(LineContext, usize, [f32; 4], usize)> {
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let mut rows = boxes.iter().filter(|b| {
            b.direct
                && b.column.is_some()
                && (lines.start..=lines.end).contains(&b.line)
                && self
                    .sync
                    .aliases
                    .get(&b.tag)
                    .is_some_and(|(_, p)| p == file)
        });
        let first = rows.next()?;
        if first.narrow || first.height == 0 {
            return None;
        }
        let mut last = first;
        let mut count = 1;
        let mut display = false;
        for row in rows.filter(|b| b.column == first.column) {
            if row.y <= last.y || row.tag != first.tag {
                return None;
            }
            if row.narrow {
                let dx = 2. * (row.x - first.x) + (row.width - first.width) as f32;
                if display || dx.abs() > 0.1 * 65781.76 {
                    return None;
                }
                display = true;
            } else if row.x != first.x || row.width != first.width || row.indent != 0 {
                return None;
            }
            count += 1;
            last = row;
        }
        let mut area = first.bounds();
        area[3] = last.bounds()[3];
        display.then(|| {
            (
                LineContext::between(boxes, first, last),
                count,
                area,
                last.line,
            )
        })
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
                || (b.y as f32 * BP - y).abs() >= 0.15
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
                    && (b.y as f32 * BP - row[0][1]).abs() < 0.15
                    && (b.x * BP) <= row[0][0] + 2.
                    && [
                        Some(&b.tag),
                        self.sync.input_ends.get(&(b.tag, b.line)).map(|p| &p.0),
                    ]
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
            && c.y > b.y + b.depth + c.height
        {
            rows.drain(..2);
        }
        if let [.., a, b, c] = rows.as_slice()
            && twins(b, c)
            && a.y + a.depth + b.height < b.y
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
        Fragment::from_rows(boxes, &rows)
    }

    pub(in crate::typeset) fn column_break(
        &self,
        page: usize,
        file: &Path,
        end: usize,
    ) -> Option<(Fragment, Fragment)> {
        let boxes = self.sync.boxes.get(&(page + 1))?;
        let rows = self.draft_rows(page, file, end, true)?;
        let first = *rows.first()?;
        let cut = rows.iter().position(|b| b.x != first.x)?;
        if rows[cut].x < first.x + first.width as f32 || rows[cut].column? != first.column? {
            return None;
        }
        Some((
            Fragment::from_rows(boxes, &rows[..cut])?,
            Fragment::from_rows(boxes, &rows[cut..])?,
        ))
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

impl Fragment {
    fn from_rows(boxes: &[LineBox], rows: &[&LineBox]) -> Option<Self> {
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
            rows: rows
                .iter()
                .map(|b| (b.height, b.depth, b.y as f32))
                .collect(),
        })
    }
}

impl LineContext {
    fn between(boxes: &[LineBox], first: &LineBox, last: &LineBox) -> Self {
        let column = boxes.iter().filter(|b| {
            b.height > 0 && b.x < first.x + first.width as f32 && first.x < b.x + b.width as f32
        });
        let above = column
            .clone()
            .filter(|b| b.y + b.depth <= first.y - first.height + 4)
            .max_by_key(|b| (b.y as i64 + b.depth as i64, b.width));
        let below = column
            .filter(|b| b.y - b.height >= last.y + last.depth - 4)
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
    pub fn locate_word(
        &self,
        file: &Path,
        line: usize,
        page: usize,
        index: usize,
    ) -> Option<Range<usize>> {
        let text = self.inputs.texts.get(file)?;
        mapping::locate(text, line, self.pages.get(page)?, index)
            .or_else(|| self.paragraph_word(file, line, page, index))
    }

    // TeX tags the outer rows with the paragraph end. Reconstruct the
    // reading order across sheets, excluding headers, footers and floats.
    fn paragraph_word(
        &self,
        file: &Path,
        line: usize,
        page: usize,
        index: usize,
    ) -> Option<Range<usize>> {
        let text = self.inputs.texts.get(file)?;
        let span = mapping::line_range(text, line)?;
        // Read the endpoint from the clicked row. A paragraph can finish
        // with an environment command instead of a blank source line.
        let word = self.pages.get(page)?.words.get(index)?;
        let mut ends = self
            .sync
            .boxes
            .get(&(page + 1))?
            .iter()
            .filter(|row| {
                row.height > 0
                    && !row.inline
                    && row.line >= line
                    && row.contains(word)
                    && !graphics_line(text, row.line)
                    && self
                        .sync
                        .aliases
                        .get(&row.tag)
                        .is_some_and(|(_, p)| p == file)
            })
            .map(|row| row.line);
        let end = ends.next()?;
        if ends.any(|other| other != end) {
            return None;
        }
        let mut first = page;
        while first > 0 && self.draft_rows(first - 1, file, end, true).is_some() {
            first -= 1;
        }
        let mut words = Vec::new();
        let mut target = None;
        let mut row_id = 0;
        for sheet in first..self.pages.len() {
            let Some(rows) = self.draft_rows(sheet, file, end, true) else {
                break;
            };
            for row in rows {
                for (i, w) in self.pages[sheet].words.iter().enumerate() {
                    if !row.contains(w) {
                        continue;
                    }
                    if sheet == page && i == index && target.replace(words.len()).is_some() {
                        return None;
                    }
                    words.push(mapping::Word {
                        block: 0,
                        row: row_id,
                        ..w.clone()
                    });
                }
                row_id += 1;
            }
        }
        mapping::locate_in_block(text, span, &words, target?)
    }

    // A reading-position jump can use a line (including a graphic) without
    // claiming that the user may replace its bytes.
    pub fn reading_hit(&self, page: usize, center: [f32; 2]) -> Option<Hit> {
        self.candidates(page, center, None)
            .ok()?
            .into_iter()
            .find_map(|mut h| {
                if !self.contains_source_line(page, &h.file, h.line) {
                    return None;
                }
                let line = mapping::line_range(&self.inputs.texts[&h.file], h.line)?;
                let code = self.inputs.texts[&h.file][line.clone()].trim();
                if code.is_empty() || code.starts_with(r"\end{") {
                    return None;
                }
                h.range = Some(line);
                Some(h)
            })
    }

    fn query_sync(&self, _request: std::fmt::Arguments<'_>, args: &[&str]) -> Result<Vec<u8>> {
        #[cfg(windows)]
        if let Some(data) = self.navigator.query(&self.dir, _request.to_string()) {
            return Ok(data);
        }
        let out = command("synctex")
            .args(args)
            .current_dir(self.dir.path())
            .output()?;
        ensure!(out.status.success(), "SyncTeX 无法定位该位置");
        Ok(out.stdout)
    }

    fn candidates(&self, page: usize, [x, y]: [f32; 2], word: Option<usize>) -> Result<Vec<Hit>> {
        let target = format!("{}:{x:.3}:{y:.3}:proof.pdf", page + 1);
        let out = self.query_sync(
            format_args!("E {} {x:.3} {y:.3}", page + 1),
            &["edit", "-o", &target],
        )?;
        let mut input = None;
        let mut places = Vec::new();
        for line in String::from_utf8_lossy(&out).lines() {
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
                let range = word.and_then(|i| self.locate_word(rel, n, page, i));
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
        Ok(places)
    }

    pub fn hit(&self, page: usize, index: usize) -> Result<Hit> {
        let p = self.pages.get(page).context("页面已更新")?;
        let word = p.words.get(index).context("选区已更新")?;
        let [x, y, r, b] = word.bounds;
        let mut places = self.candidates(page, [(x + r) / 2., (y + b) / 2.], Some(index))?;
        let mut hit = places.remove(0);
        // SyncTeX often also returns a neighbouring physical line. Require the top hit's
        // forward box to contain the word and withhold edits if another viable line overlaps.
        if hit.range.is_some() {
            let center = [(x + r) / 2., (y + b) / 2.];
            if !self.forward_contains(&hit, page, index, center)? {
                hit.range = None;
            }
            for other in places.iter().filter(|other| other.range.is_some()) {
                if self.forward_contains(other, page, index, center)? {
                    hit.range = None;
                    break;
                }
            }
        }
        // Output routines can attribute a whole column to the end of the
        // document or a float. Recover only from these structural hits.
        else if graphics_line(&self.inputs.texts[&hit.file], hit.line)
            || matches!(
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
            )
        {
            let mut verified = None;
            for &(tag, line) in self.sync.page_lines.get(&(page + 1)).into_iter().flatten() {
                let Some((alias, file)) = self.sync.aliases.get(&tag) else {
                    continue;
                };
                let Some(range) = self.locate_word(file, line, page, index) else {
                    continue;
                };
                let candidate = Hit {
                    file: file.clone(),
                    line,
                    range: Some(range),
                    alias: alias.clone(),
                };
                if self.forward_contains(&candidate, page, index, [(x + r) / 2., (y + b) / 2.])? {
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
        let tag = alias.trim_start_matches('F').trim_start_matches('_');
        let out = self.query_sync(
            format_args!("V {tag} {line}"),
            &[
                "view",
                "-i",
                &format!("{line}:0:{alias}"),
                "-o",
                "proof.pdf",
            ],
        )?;
        let mut hits = Vec::new();
        let mut page = 0usize;
        let mut b = [f32::NAN; 4];
        for l in String::from_utf8_lossy(&out).lines() {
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
    fn forward_contains(
        &self,
        hit: &Hit,
        page: usize,
        index: usize,
        point: [f32; 2],
    ) -> Result<bool> {
        let boxes = self.forward_boxes(hit.line, &hit.alias)?;
        // synctex view may omit a continuation with just one word. Require
        // the original SyncTeX row AND a full, unambiguous paragraph match.
        if !boxes.is_empty() && boxes.iter().all(|(p, _)| *p != page) {
            return Ok(hit.range.is_some()
                && self.paragraph_word(&hit.file, hit.line, page, index) == hit.range);
        }
        Ok(boxes.iter().any(|(p, [x, y, r, b])| {
            *p == page
                && point[0] >= x - 1.
                && point[0] <= r + 1.
                && point[1] >= y - 1.
                && point[1] <= b + 1.
        }))
    }
}

// Imported PDF forms can have a SyncTeX box much larger than their
// scaled image, covering unrelated paragraphs and taking the first hit.
fn graphics_line(text: &str, line: usize) -> bool {
    mapping::line_range(text, line).is_some_and(|span| {
        text[span]
            .trim_start()
            .strip_prefix(r"\includegraphics")
            .is_some_and(|s| s.starts_with(['[', '{', '*']))
    })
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
    input_ends: HashMap<(usize, usize), (usize, usize)>,
}

#[derive(Clone, Copy)]
struct LineBox {
    tag: usize,
    line: usize,
    raw: i32,
    inline: bool,
    direct: bool,
    narrow: bool,
    x: f32,
    y: i32,
    width: i32,
    indent: i32,
    advance: i32,
    height: i32,
    depth: i32,
    column: Option<(i32, i32)>,
}

impl LineBox {
    fn body_em(&self, driver: &str) -> i32 {
        // A XeTeX line can be shorter than a square CJK advance.
        // Its first kern ends after the character and its adjusted gap.
        if driver == "-xelatex" && self.advance > 0 {
            self.advance
        } else {
            self.height + self.depth
        }
    }

    fn advance_before_kern(&self, position: &[u8]) -> Option<i32> {
        let (at, gap) = std::str::from_utf8(position).ok()?.trim().split_once(':')?;
        let x = at.split_once(',')?.0.parse::<i32>().ok()?;
        x.checked_sub(gap.parse().ok()?)?
            .checked_sub(self.raw)?
            .checked_sub(self.indent)
    }

    fn contains(&self, word: &mapping::Word) -> bool {
        let [l, t, r, b] = self.bounds();
        let [x, y, u, v] = word.bounds;
        (l..r).contains(&((x + u) * 0.5)) && (t..b).contains(&((y + v) * 0.5))
    }

    fn bounds(&self) -> [f32; 4] {
        [
            self.x,
            (self.y - self.height) as f32,
            self.x + self.width as f32,
            (self.y + self.depth) as f32,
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
        column: None,
        narrow: false,
        raw,
        inline: false,
        direct: false,
        tag,
        line: number,
        x: raw as f32 + offset[0],
        y: y.parse::<i32>().ok()?.checked_add(offset[1] as i32)?,
        width,
        indent: 0,
        advance: 0,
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
}

fn sync_source(raw: &[u8], mirror: &Path, inputs: &Inputs) -> Option<PathBuf> {
    let resolve = |name: &str| {
        // Skip packages and fonts before touching the filesystem.
        if !crate::project::is_tex(Path::new(name)) {
            return None;
        }
        let abs = mirror.join(name).canonicalize().ok()?;
        let rel = abs.strip_prefix(mirror).ok()?;
        inputs
            .texts
            .get_key_value(rel)
            .map(|(path, _)| path.clone())
    };
    let utf8 = std::str::from_utf8(raw).ok();
    let file = utf8.and_then(resolve);
    // XeTeX can record Windows code page bytes even for a UTF-8 document.
    // If both readings name different inputs, do not guess where to edit.
    #[cfg(windows)]
    if !raw.is_ascii()
        && let Some(name) = crate::platform::windows::system_text(raw)
        && utf8 != Some(&name)
        && let Some(local) = resolve(&name)
    {
        return (file.is_none() || file.as_ref() == Some(&local)).then_some(local);
    }
    file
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
        // A cached build may have been produced with -synctex=1.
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
            columns.push((line_box(line, offset), open_rows.len()));
        } else if line.starts_with(b"]") {
            columns.pop();
        } else if let Some(page) = page
            // XeTeX can encode all adjusted spaces on a justified line as kern records.
            && matches!(line.first(), Some(b'x' | b'g' | b'k'))
            && let Some(comma) = line.iter().position(|&c| c == b',')
            && let Some(tag) = decimal(&line[1..comma])
            && let Some(end) = line[comma + 1..]
                .iter()
                .position(|&c| c == b':' || c == b',')
            && let Some(n) = decimal(&line[comma + 1..comma + 1 + end])
        {
            // LuaTeX can emit kern nodes with line zero and an unrelated tag.
            // SyncTeX skips character records, preserving the private copy's offsets.
            #[cfg(target_os = "linux")]
            if line[0] == b'k' && n == 0 {
                line[0] = b'c';
                continue;
            }
            if !aliases.contains_key(&tag) {
                continue;
            }
            page_lines.entry(page).or_default().insert((tag, n));
            if line[0] == b'k'
                && let Some(&Some(i)) = open_rows.last()
                && let Some(row) = boxes.get_mut(&page).and_then(|rows| rows.get_mut(i))
                && row.advance == 0
            {
                row.advance = row
                    .advance_before_kern(&line[comma + end + 2..])
                    .unwrap_or_default();
            }
        }
        if let Some(page) = page
            && matches!(line.first(), Some(b'(' | b'h'))
            && let Some(mut b) = line_box(line, offset)
            && aliases.contains_key(&b.tag)
        {
            let rows = boxes.entry(page).or_default();
            if line[0] == b'(' {
                if let Some((Some(v), depth)) = columns.last() {
                    b.direct = open_rows.len() == depth + 1;
                    if v.x == b.x && v.width == b.width {
                        b.column = Some((v.y, v.height));
                        end_rows.push((rows.len(), *v));
                    } else if b.width < v.width && open_rows.len() == depth + 1 {
                        // A centred display is a direct child of the vbox.
                        // Its own scripts are descendants of its hbox.
                        b.column = Some((v.y, v.height));
                        b.narrow = true;
                    }
                }
                // LuaTeX-ja can box half-width punctuation and full-width glyphs.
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
                        && (b.width < b.height || b.width == b.height + b.depth)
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
                            && ends_input(
                                r,
                                &inputs.texts[&aliases[&r.tag].1],
                                &aliases[&b.tag].1,
                            )))
            }) && b.width < rows[i].width
            {
                let r = &mut rows[i];
                if b.tag != r.tag {
                    // TeX ended the child's paragraph on a blank line in
                    // its caller. Use the virtual next source line at EOF.
                    let end = inputs.texts[&aliases[&b.tag].1].lines().count() + 1;
                    input_ends.insert((r.tag, r.line), (b.tag, end));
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
        let Some(rel) = sync_source(&raw[..len], mirror, inputs) else {
            continue;
        };
        let tag = std::str::from_utf8(tag)?;
        let alias = format!("F{tag:_>width$}", width = len.saturating_sub(1));
        ensure!(alias.len() == len, "SyncTeX 来源记录太短");
        raw[..len].copy_from_slice(alias.as_bytes());
        aliases.insert(tag.parse()?, (alias, rel));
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

#[cfg(windows)]
#[test]
fn ambiguous_synctex_names_never_choose_an_edit_target() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mirror = dir.path().canonicalize()?;
    let name = "é.tex";
    fs::write(mirror.join(name), "first")?;
    let inputs = Inputs::read(&mirror, Path::new(name))?;
    let resolve = |inputs| sync_source(name.as_bytes(), &mirror, inputs);
    assert_eq!(resolve(&inputs).as_deref(), Some(Path::new(name)));
    if let Some(other) = crate::platform::windows::system_text(name.as_bytes())
        && other != name
    {
        fs::write(mirror.join(other), "second")?;
        let both = Inputs::read(&mirror, Path::new(name))?;
        assert!(resolve(&both).is_none());
    }
    Ok(())
}

#[test]
#[ignore = "requires TeX Live and XeLaTeX"]
fn xetex_maps_a_paragraph_in_a_chinese_filename() -> Result<()> {
    use crate::typeset::compiler::Compiler;
    use std::sync::{Arc, atomic::AtomicBool};

    let dir = tempfile::tempdir()?;
    let main = Path::new("行星轨道.tex");
    let source = r"% !TeX program = xelatex
\documentclass[fontset=fandol]{ctexart}
\begin{document}
行星靠近太阳时，公转速度会逐渐加快。
\end{document}";
    fs::write(dir.path().join(main), source)?;
    let inputs = Arc::new(Inputs::read(dir.path(), main)?);
    let doc = Compiler::new()?.compile(dir.path(), main, inputs, &AtomicBool::new(false))?;
    let index = doc.pages[0]
        .words
        .iter()
        .position(|word| word.text.contains("行星"))
        .context("text")?;
    let hit = doc.hit(0, index)?;
    assert_eq!(hit.file, main);
    let range = hit.range.context("editable text")?;
    assert!(source[range].contains("行星"));
    Ok(())
}

#[test]
#[ignore = "requires TeX Live and LuaLaTeX"]
fn an_inline_fraction_does_not_change_the_cjk_body_size() -> Result<()> {
    use crate::typeset::compiler::Compiler;
    use std::sync::{Arc, atomic::AtomicBool};

    let dir = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    let prose = "接下来比较同一段内几行正文的高度和行距。".repeat(7);
    let source = format!(
        r"% !TeX program = lualatex
\documentclass[UTF8,zihao=5,fontset=fandol]{{ctexbook}}
\begin{{document}}
普通正文。{prose}

第一行有分式$\frac{{a}}{{b}}$。{prose}

\end{{document}}"
    );
    fs::write(dir.path().join(main), source)?;
    let inputs = Arc::new(Inputs::read(dir.path(), main)?);
    let doc = Compiler::new()?.compile(dir.path(), main, inputs, &AtomicBool::new(false))?;
    let plain = doc.cjk_body(0, main, 5).context("plain paragraph")?;
    assert_eq!(doc.cjk_body(0, main, 7), Some(plain));
    Ok(())
}
