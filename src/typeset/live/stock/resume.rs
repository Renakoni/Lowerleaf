//! A provisional paragraph during TeX startup. Use measured boxes for
//! known words and shape new words with the same font. The private TeX
//! session then receives the latest edit, including loaded neighbour pages.
mod lines;
mod math;
mod sample;

use super::{
    Font, Frame, GlyphId, Layout, Mark, Profile, Request, Shape, Target, chinese,
    flow::{Display, Spacing},
    ink,
};
use crate::typeset::{
    edition::{Row, vertical::Gap},
    live::{BP, PageNeed},
};
pub(super) use sample::Sample;
use std::collections::HashMap;

fn tokens(text: &str) -> impl Iterator<Item = &str> {
    let mut math = false;
    text.split(move |c: char| {
        if c == '$' {
            math = !math;
        }
        !math && c.is_whitespace()
    })
    .filter(|s| !s.is_empty())
}

#[derive(Clone, Default)]
struct Word {
    gap: Option<[f32; 3]>,
    penalty: i32,
    hyphen: bool,
    text: bool,
    edge: [f32; 2],
    width: i32,
    fragment: i32,
    height: i32,
    depth: i32,
    sf: i32,
    marks: Vec<Mark>,
    rules: Vec<[f32; 4]>,
}

#[cfg_attr(test, derive(Default))]
pub(super) struct Bank {
    displays: [[Gap; 2]; 2],
    body: Option<String>,
    kern: HashMap<[u8; 2], i32>,
    punct: HashMap<char, [i32; 3]>,
    shaper: Option<harfrust::Font>,
    cjk: Option<[i32; 3]>,
    cross: Option<[i32; 3]>,
    widow: i32,
    edge: HashMap<char, [f32; 2]>,
    cuts: HashMap<String, Vec<usize>>,
    expand: [i32; 3],
    settings: [i32; 8],
    map: HashMap<String, Word>,
    metrics: String,
    spaces: [i32; 4],
    xe: bool,
    cache: super::flow::Cache,
}

impl Word {
    fn put(&self, x: f32, y: f32, scale: f32, marks: &mut Vec<Mark>, rules: &mut Vec<[f32; 4]>) {
        marks.extend(self.marks.iter().cloned().map(|mut m| {
            m.x = m.x * scale + x;
            m.em[0] *= scale;
            m.y += y;
            m
        }));
        rules.extend(
            self.rules
                .iter()
                .map(|r| [r[0] + x, r[1] + y, r[2] + x, r[3] + y]),
        );
    }
    fn glue(&self, [space, stretch, shrink, extra]: [i32; 4]) -> [f32; 3] {
        if let Some(g) = self.gap {
            return g;
        }
        let f = self.sf as f32 / 1000.;
        [
            (space + if self.sf >= 2000 { extra } else { 0 }) as f32,
            stretch as f32 * f,
            shrink as f32 / f,
        ]
    }
}

impl Bank {
    pub(super) fn body_size(&self) -> Option<i32> {
        self.map.get("测").map(|w| w.width)
    }

    fn push(&self, s: &str, out: &mut Vec<Word>) -> Option<()> {
        if s.contains('$') && !self.map.contains_key(s) {
            return self.inline(s, out);
        }
        let w = self.word(s)?;
        let stem = s.trim_end_matches(|c: char| c.is_ascii_punctuation());
        let cuts = self
            .cuts
            .get(stem)
            .filter(|_| s.is_ascii() && w.rules.is_empty());
        let clusters = (self.xe && cuts.is_some() && s.len() != w.marks.len())
            .then(|| self.shape(s))
            .flatten()
            .filter(|b| b.glyph_infos().len() == w.marks.len());
        let splits = cuts.filter(|_| s.len() == w.marks.len() || clusters.is_some());
        let mut start = 0;
        let mut first = 0;
        let mut x = 0.;
        for end in splits.into_iter().flatten().copied().chain([s.len()]) {
            let mut piece = if start == 0 && end == s.len() {
                w.clone()
            } else {
                let last = clusters.as_ref().map_or(end, |b| {
                    b.glyph_infos().partition_point(|g| g.cluster < end as u32)
                });
                let next = w.marks.get(last).map_or(w.width as f32, |m| m.x / BP);
                let mut marks = w.marks.get(first..last)?.to_vec();
                first = last;
                for m in &mut marks {
                    m.x -= x * BP;
                }
                let width = (next - x).round() as i32;
                x = next;
                Word {
                    marks,
                    width,
                    rules: vec![],
                    ..w
                }
            };
            // XeTeX measures separate native nodes during the hyphenated
            // pass. Packing the chosen line merges adjacent fragments again.
            if self.xe
                && splits.is_some()
                && let Some(b) = self.shape(&s[start..end])
            {
                piece.fragment =
                    b.glyph_positions().iter().map(|p| p.x_advance).sum::<i32>() - piece.width;
            }
            piece.hyphen = end < s.len();
            piece.text = !s.contains('$');
            let left = s[start..end].chars().next()?;
            let right = s[start..end].chars().next_back()?;
            piece.edge = [
                self.edge.get(&left).map_or(0., |p| p[0]),
                self.edge.get(&right).map_or(0., |p| p[1]),
            ];
            start = end;
            out.push(piece);
        }
        Some(())
    }
    fn word(&self, s: &str) -> Option<Word> {
        if let Some(word) = self.map.get(s) {
            return Some(word.clone());
        }
        if !s.is_ascii() {
            return None;
        }
        let mut word = Word::default();
        for i in 0..s.len() {
            let letter = self.map.get(&s[i..i + 1])?;
            if self.shaper.is_none() {
                if i > 0
                    && let Some(k) = self.kern.get(&[s.as_bytes()[i - 1], s.as_bytes()[i]])
                {
                    word.width = word.width.checked_add(*k)?;
                }
                letter.put(
                    word.width as f32 * BP,
                    0.,
                    1.,
                    &mut word.marks,
                    &mut word.rules,
                );
                word.width = word.width.checked_add(letter.width)?;
            }
            word.height = word.height.max(letter.height);
            word.depth = word.depth.max(letter.depth);
            word.sf = letter.sf;
        }
        if self.shaper.is_some() {
            let model = self.map.get("A")?.marks.first()?;
            let b = self.shape(s)?;
            for (g, pos) in b.glyph_infos().iter().zip(b.glyph_positions()) {
                word.marks.push(Mark::new(
                    &model.font,
                    GlyphId(g.glyph_id.try_into().ok()?),
                    (word.width + pos.x_offset) as f32 * BP,
                    -(pos.y_offset as f32) * BP,
                    model.em,
                )?);
                word.width = word.width.checked_add(pos.x_advance)?;
            }
        }
        Some(word)
    }
    fn shape(&self, s: &str) -> Option<harfrust::Buffer> {
        let model = self.map.get("A")?.marks.first()?;
        let shape = harfrust::ShaperFont::new(self.shaper.as_ref()?)
            .with_scale((model.em[0] / BP).round() as i32);
        let mut b = harfrust::Buffer::new();
        b.push_str(s);
        b.guess_segment_properties();
        harfrust::shape(&shape, &mut b, harfrust::ShapeOptions::new()).ok()?;
        Some(b)
    }
    fn chinese_words(&self, s: &str, words: &mut Vec<Word>) -> Option<()> {
        let normal = self.cjk?.map(|n| n as f32);
        let model = self.map.get("测")?;
        let em = model.width as f32;
        let compact = self.map.get("，")?.width < model.width;
        let cross = |space: bool| {
            if !space && let Some(gap) = self.cross {
                return Some(gap.map(|v| v as f32));
            }
            let pair = self.map.get(if space { "测 A" } else { "测A" })?;
            let gap = pair.width - model.width - self.map.get("A")?.width;
            Some([gap as f32, self.spaces[1] as f32, self.spaces[2] as f32])
        };
        let mut prior = false;
        let mut after = false;
        let mut widow = None;
        for token in tokens(s) {
            let mut part = token;
            while !part.is_empty() {
                let c = part.chars().next()?;
                let han = chinese(c);
                let start = "（“《".contains(c);
                let end = "，。；：、！？）”》".contains(c);
                if let Some(last) = words.last_mut() {
                    if after && c == '$' && part.len() < token.len() {
                        // Punctuation keeps its right bearing before math.
                        // XeCJK adds the inter-ideograph stretch only before Han.
                        if self.xe
                            && let Some(gap) = &mut last.gap
                        {
                            gap[1] = (gap[1] - normal[1]).max(0.);
                        }
                    } else if prior != han {
                        let space = part.len() == token.len();
                        let mut gap = cross(space)?;
                        // xeCJK can use the math font's interword skip after
                        // an unspaced formula. Measure it in the same session.
                        if self.xe
                            && han
                            && !space
                            && token[..token.len() - part.len()].ends_with('$')
                            && let (Some(pair), Some(x)) =
                                (self.map.get("$x$测"), self.map.get("$x$"))
                            && gap[0] > 0.
                        {
                            let ratio = (pair.width - x.width - model.width) as f32 / gap[0];
                            gap = gap.map(|v| v * ratio);
                        }
                        last.gap = Some(gap);
                    } else if han && end {
                        last.penalty = 10000;
                        if !compact && !after {
                            last.gap = Some([0.; 3]);
                        }
                    }
                }
                if han {
                    let mut word = if let Some(w) = self.map.get(&part[..c.len_utf8()]) {
                        w.clone()
                    } else {
                        let mut w = model.clone();
                        let m = w.marks.first_mut()?;
                        let ink::Face::OpenType(font, ..) = &m.font else {
                            return None;
                        };
                        m.id = font.glyph_id(c);
                        if !m.font.has(m.id) {
                            return None;
                        }
                        w
                    };
                    if start {
                        word.penalty = 10000;
                    } else if !end {
                        widow = words.len().checked_sub(1);
                    }
                    word.gap = Some(if end {
                        if let Some(&[gap, a, b]) = self.punct.get(&c) {
                            word.width = model.width - gap;
                            [
                                gap as f32,
                                a as f32 + if self.xe { normal[1] } else { 0. },
                                b as f32,
                            ]
                        } else {
                            let gap = em - word.width as f32;
                            [gap, 0., gap]
                        }
                    } else {
                        normal
                    });
                    words.push(word);
                    part = &part[c.len_utf8()..];
                } else {
                    let stop = part.find(chinese).unwrap_or(part.len());
                    self.push(&part[..stop], words)?;
                    part = &part[stop..];
                }
                prior = han;
                after = end;
            }
        }
        // LuaTeX-ja penalizes a break before the last ideograph, even
        // when the sentence ends with punctuation.
        if let Some(i) = widow {
            words[i].penalty += self.widow;
        }
        Some(())
    }
    pub fn preview(
        &mut self,
        request: &Request,
        p: &Profile,
        need: &mut Option<PageNeed>,
    ) -> Option<Vec<(usize, Frame)>> {
        let first = &request.target;
        let flow = first.proof.as_ref()?.flow.as_ref()?;
        let mut spacing = Spacing::metrics(&self.metrics)?;
        let mut runs = Vec::with_capacity(1 + flow.parts.len());
        for t in std::iter::once(first).chain(&flow.parts) {
            let (layout, rows) = self.paragraph(t, request, p, &mut spacing)?;
            runs.push((t, layout, rows));
        }
        flow.draft(&mut runs, spacing, &mut self.cache, need)
    }

    fn paragraph(
        &mut self,
        t: &Target,
        request: &Request,
        p: &Profile,
        spacing: &mut Spacing,
    ) -> Option<(Layout, Vec<Row>)> {
        let proof = t.proof.as_ref()?;
        let Shape::Paragraph(shape) = proof.shape else {
            return None;
        };
        let flow = proof.flow.as_ref()?;
        if !p.chinese
            && let Some(state) = flow.doc.contexts.get(flow.lines.end())
            && (state.body.is_none() || state.body != self.body)
        {
            return None;
        }
        if t.rows == 0 || proof.wrap.is_some() || proof.tight_edge {
            return None;
        }
        let mut source = if proof.after.trim().is_empty() {
            String::new()
        } else {
            p.literal(&proof.after, proof.shape)?
        };
        let mut before = p.literal(&proof.before, proof.shape)?;
        // The lower skip of a shipped display belongs to the next line.
        // Replacing it needs the old vertical list from the TeX worker.
        if before == source || before.contains(r"\[") {
            return None;
        }
        for text in [&mut before, &mut source] {
            if text.contains(r"\(") {
                *text = text.replace(r"\(", "$").replace(r"\)", "$");
            }
        }
        // A custom class need not use the sample's point size. For plain
        // Han text the scalable face and full-width advances can be reused
        // at the size of the shipped lines. Match the old ink first.
        let size = if p.infer {
            let han = |s: &str| s.chars().all(|c| chinese(c) || c.is_whitespace());
            let prose = |s: &str| {
                s.split('$')
                    .step_by(2)
                    .all(|s| s.split(r"\LLnext ").all(han))
            };
            let valid = if let Some((a, rest)) = source.split_once(r"\[") {
                prose(a) && prose(rest.split_once(r"\]")?.1)
            } else {
                prose(&source)
            };
            if !prose(&before) || !valid {
                return None;
            }
            let (em, leading) = flow
                .doc
                .cjk_body(t.page, &request.file, flow.lines.end().1)?;
            spacing.leading = leading;
            Some(em)
        } else {
            None
        };
        let lua_cjk = proof.column.filter(|_| p.exe == "lualatex" && p.chinese);
        let mut original = None;
        if p.infer || (p.chinese && proof.plain_han()) {
            let (mut base, rows) = self.layout(&before, shape, spacing, size, lua_cjk)?;
            if before.contains(r"\LLnext ") {
                flow.align_original(t.page, shape.width, &mut base, &rows)?;
            }
            base.anchor(proof, t, &mut self.cache.ink)?;
            if self.xe {
                let left = proof.column? as f32 * BP + 72.;
                original = Some(base.remember(proof, left));
            }
        }
        let (mut layout, rows) = self.layout(&source, shape, spacing, size, lua_cjk)?;
        if let Some(positions) = original {
            layout.adjust(&positions);
        }
        Some((layout, rows))
    }

    fn layout(
        &self,
        source: &str,
        shape: crate::typeset::edition::LineContext,
        spacing: &Spacing,
        size: Option<i32>,
        lua_cjk: Option<i64>,
    ) -> Option<(Layout, Vec<Row>)> {
        let mut rows: Vec<Row> = Vec::new();
        let mut marks = Vec::new();
        let mut rules = Vec::new();
        let mut display = None;
        let mut last_x = 0;
        let mut below = 0;
        let (head, formula, tail) = if let Some((first, rest)) = source.split_once(r"\[") {
            let (formula, last) = rest.split_once(r"\]")?;
            (first.trim_end(), Some(formula), Some(last.trim_start()))
        } else {
            (source, None, None)
        };
        for (part, s) in head.split(r"\LLnext ").chain(tail).enumerate() {
            let mut indent = shape.indent;
            let para = if formula.is_some() { 0 } else { part };
            if part == 1
                && let Some(body) = formula
            {
                let equation = self.displayed(body)?;
                if equation.width > shape.width {
                    return None;
                }
                let x = (shape.width - equation.width) / 2;
                let [long, short] = self.displays;
                let skips = if last_x + 2 * self.settings[5] > x {
                    long
                } else {
                    short
                };
                display = Some(Display {
                    row: rows.len(),
                    skips,
                });
                let prev = rows.last()?;
                let y = prev.y + spacing.step(prev.depth, equation.height) + skips[0].space;
                rows.push(Row {
                    end: (usize::MAX, para),
                    y,
                    height: equation.height,
                    depth: equation.depth,
                });
                equation.put(x as f32 * BP, y as f32 * BP, 1., &mut marks, &mut rules);
                below = skips[1].space;
                indent = 0;
            }
            if s.is_empty() {
                if formula.is_some() && part == 0 {
                    rows.push(Row {
                        end: (usize::MAX, para),
                        y: 0,
                        height: 0,
                        depth: 0,
                    });
                }
                continue;
            }
            let mut words = Vec::new();
            if s.contains(chinese) {
                self.chinese_words(s, &mut words)?;
                if let Some(em) = size {
                    let model = self.map.get("测")?;
                    let factor = em as f32 / model.width as f32;
                    let han = &model.marks.first()?.font;
                    let bp = f64::from(em) / 65781.76;
                    let printed = if self.xe {
                        bp
                    } else {
                        (bp * 100000.).round() / 100000.
                    };
                    let scaled = |v: i32| (v as f32 * factor).round() as i32;
                    // CTEX's default stretch accommodates two fewer full
                    // characters than fit in the current measure.
                    let gaps = shape.width / em - 2;
                    let stretch = ((shape.width % em + em) as f32 / gaps.max(1) as f32).round();
                    for word in &mut words {
                        word.width = scaled(word.width);
                        word.height = scaled(word.height);
                        word.depth = scaled(word.depth);
                        word.gap = match word.gap {
                            Some([0., v, 0.]) if v > 0. => Some([0., stretch, 0.]),
                            gap => gap.map(|a| a.map(|v| v * factor)),
                        };
                        for mark in &mut word.marks {
                            mark.em = if &mark.font == han {
                                [printed as f32; 2]
                            } else {
                                mark.em.map(|v| v * factor)
                            };
                            mark.x *= factor;
                            mark.y *= factor;
                        }
                        for rule in &mut word.rules {
                            *rule = rule.map(|v| v * factor);
                        }
                    }
                }
            } else {
                for token in tokens(s) {
                    self.push(token, &mut words)?;
                }
            }
            for (end, step) in self.lines(&words, shape.width, indent)? {
                let begin = step.from;
                let ratio = step.ratio;
                let line = &words[begin..end];
                let mut x = if begin == 0 && indent > 0 {
                    indent as f32
                } else {
                    -line.first()?.edge[0] * step.scale
                };
                let height = line.iter().map(|w| w.height).max()?;
                let depth = line.iter().map(|w| w.depth).max()?;
                let y = rows
                    .last()
                    .map_or(0, |r| r.y + spacing.step(r.depth, height))
                    + std::mem::take(&mut below);
                rows.push(Row {
                    y,
                    height,
                    depth,
                    end: (usize::MAX, para),
                });
                let from = marks.len();
                let mut total = 0f64;
                for word in line {
                    let scale = if word.text { step.scale } else { 1. };
                    let at = x + total.round() as f32;
                    word.put(at * BP, y as f32 * BP, scale, &mut marks, &mut rules);
                    x += word.width as f32 * scale;
                    last_x = (x + total.round() as f32).round() as i32;
                    if !word.hyphen {
                        let [base, stretch, shrink] = word.glue(self.spaces);
                        x += base;
                        total +=
                            f64::from(ratio) * f64::from(if ratio < 0. { shrink } else { stretch });
                    }
                }
                if let Some(left) = lua_cjk {
                    let han = &self.map.get("测")?.marks.first()?.font;
                    for run in marks[from..].chunk_by_mut(|a, b| a.font == b.font && a.em == b.em) {
                        if &run[0].font == han {
                            lua_positions(run, left);
                        }
                    }
                } else if self.xe && size.is_some() {
                    for m in &mut marks[from..] {
                        m.set_xdv(
                            (f64::from(m.x) * 65781.76).round() as i64,
                            (f64::from(m.y) * 65781.76).round() as i64,
                            false,
                            None,
                        );
                    }
                }
                if line.last()?.hyphen {
                    self.map.get("-")?.put(
                        (x + total.round() as f32) * BP,
                        y as f32 * BP,
                        step.scale,
                        &mut marks,
                        &mut rules,
                    );
                }
            }
        }
        let layout = Layout {
            xdv: self.xe,
            display,
            vertical: Vec::new(),
            marks,
            rules,
            overflow: Vec::new(),
            dimensions: [0; 2],
            rows: rows.len(),
        };
        Some((layout, rows))
    }
}

// In LuaHBTeX, the PDF text matrix starts at 0.001 bp precision. A run of
// full-width characters advances in 1/10000 em, but TJ adjustments are
// truncated to 1/1000 em relative to the current cursor.
fn lua_positions(marks: &mut [Mark], column: i64) {
    let left = column as f64 / 65781.76;
    let first = &marks[0];
    let origin = ((left + f64::from(first.x)) * 1000.).round() / 1000.;
    let unit = (f64::from(first.em[0]) * 100_000.).round() / 1e9;
    let mut cursor = 0i64;
    for mark in marks {
        let position = ((left + f64::from(mark.x) - origin) / unit).round() as i64;
        cursor += (position - cursor) / 10 * 10;
        mark.x = (origin + cursor as f64 * unit - left) as f32;
        cursor += 10000;
    }
}
