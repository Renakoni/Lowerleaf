//! Measure natural, unstretched boxes on the paragraph worker's first page.
//! Decode a saved page with the same font lookup and glyph readers as live TeX.
use super::super::{Layout, Mark, Profile, Shape, chinese, fonts::Fonts, ink, pdf, xdv};
use super::{Bank, Word, tokens};
use crate::typeset::{Compiler, live::BP};
use ab_glyph::Font;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

fn numbers<const N: usize>(trace: &[String], tag: &str) -> Option<[i32; N]> {
    let mut values = trace.iter().find_map(|s| s.strip_prefix(tag))?.split(',');
    let mut a = [0; N];
    for x in &mut a {
        *x = values.next()?.parse().ok()?;
    }
    Some(a)
}

#[derive(Default, Serialize, Deserialize)]
pub(in crate::typeset::live::stock) struct Sample {
    root: PathBuf,
    main: PathBuf,
    profile: String,
    #[serde(skip)]
    intro: String,
    words: Vec<String>,
    pub header: Vec<String>,
    pub paths: Vec<u8>,
    stream: Vec<u8>,
    offset: usize,
    trace: Vec<String>,
}

impl Sample {
    pub fn plan(root: &Path, main: &Path, source: &str, p: &Profile) -> Option<Self> {
        if p.infer && p.exe == "pdflatex"
            || p.header.contains(r"{CJKutf8}")
            || root.starts_with(std::env::temp_dir().canonicalize().ok()?)
        {
            return None;
        }
        // Only copy the opening pages here. Collecting and checking tokens
        // belongs on the worker, and is unnecessary on a cache hit.
        let (_, body) = source.split_once(r"\begin{document}")?;
        Some(Self {
            root: root.into(),
            main: main.into(),
            profile: format!("{} {}", p.exe, p.header),
            intro: body[..body.floor_char_boundary(8192)].into(),
            ..Self::default()
        })
    }
    pub fn command(&mut self, p: &Profile) -> String {
        let mut seen = HashSet::new();
        let mut words: Vec<_> =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.,;:!?()/+-"
                .chars()
                .map(|c| c.to_string())
                .collect();
        if p.chinese {
            words.extend("测，。；：、！？（）“”《》".chars().map(|c| c.to_string()));
            words.push("测A".into());
            words.push("测 A".into());
            for ch in p.sample.chars().filter(|&c| chinese(c)) {
                words.push(ch.to_string());
            }
        }
        for word in tokens(&self.intro) {
            if word.len() > 1
                && !word.contains(chinese)
                && !word.contains(['#', '%', '&'])
                && !word.contains(r"\LL")
                && !word.contains(r"\[")
                && seen.insert(word)
                && let Some(s) = p.literal(word, Shape::Paragraph(Default::default()))
            {
                words.push(s);
                // Leave room for the tallest supported formula boxes on
                // a single TeX page. Other words can be shaped on demand.
                if words.len() >= 384 {
                    break;
                }
            }
        }
        if !p.header.contains(r"\LLphysical") {
            super::math::probes(&mut words);
        }
        self.words = words;
        let mut s = String::from(r"\LLsample{");
        if p.chinese {
            s.push_str(r"\LLcjkprobe");
            for c in "，。；：、！？）”》".chars() {
                s.push_str(&format!(r"\LLpunctglue{{{}}}{{{c}}}", c as u32));
            }
        }
        if p.exe == "pdflatex" {
            for a in ('a'..='z').chain('A'..='Z') {
                for b in 'a'..='z' {
                    s.push_str(&format!(r"\LLpair {a}{b}"));
                }
            }
        }
        for w in self.words.iter().filter(|w| w.len() == 1) {
            s.push_str(&format!(r"\LLchar{{{}}}", w.as_bytes()[0]));
        }
        let mut seen = HashSet::new();
        let plain = self
            .words
            .iter()
            .map(|w| w.trim_end_matches(|c: char| c.is_ascii_punctuation()))
            .filter(|w| {
                w.len() >= 5 && w.bytes().all(|b| b.is_ascii_alphabetic()) && seen.insert(*w)
            })
            .collect::<Vec<_>>();
        for part in plain.chunks(40) {
            s.push_str(&format!(r"\LLhyphens{{{}}}", part.join(" ")));
        }
        for word in &self.words {
            s.push_str(r"\LLword{");
            s.push_str(word);
            s.push('}');
        }
        s.push('}');
        s
    }
    pub fn save(&mut self, dir: &Path, p: &Profile, layout: Layout) -> Option<Bank> {
        if layout.rows == 0 {
            return None;
        }
        let file = Compiler::sample_path(&self.root, &self.main)?;
        self.offset = self.stream.len();
        self.stream = fs::read(dir.join(if layout.xdv {
            "worker.xdv"
        } else {
            "worker.pdf"
        }))
        .ok()?;
        self.header.extend(
            self.trace
                .iter()
                .filter(|s| s.starts_with("LLFONT "))
                .cloned(),
        );
        self.trace = layout.vertical;
        fs::write(file, serde_json::to_vec(&self).ok()?).ok()?;
        if !p.chinese || self.offset != 0 {
            return None;
        }
        // The opening worker already decoded this page and owns its fonts.
        self.bank(layout.xdv, layout.marks, layout.rules)
    }
    pub fn load(&self, p: &Profile) -> Option<(Bank, bool)> {
        let file = Compiler::sample_path(&self.root, &self.main)?;
        let mut data: Self = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
        if data.root != self.root || data.main != self.main || data.profile != self.profile {
            return None;
        }
        let paths = std::mem::take(&mut data.paths);
        let mut fonts = Fonts::read(&data.header, |_| Some(paths))?;
        for l in &data.trace {
            if let Some(s) = l.strip_prefix("LLCJK ") {
                fonts.cjk(s)?;
            }
            if let Some(s) = l.strip_prefix("LLFONT ") {
                fonts.lua(s)?;
            }
        }
        let mut rules = vec![];
        let mut overflow = vec![];
        let xe = p.exe == "xelatex";
        let (prefix, page) = data.stream.split_at_checked(data.offset)?;
        let id = if prefix.is_empty() { 1 } else { 2 };
        let marks = if xe {
            let mut xdv = xdv::Xdv::new(fonts);
            // XeTeX only defines a font the first time it occurs in the file.
            if !prefix.is_empty() {
                xdv.decode(prefix, 1, &mut vec![], &mut vec![])?;
            }
            xdv.decode(page, id, &mut rules, &mut overflow)?
        } else {
            pdf::Text(fonts).decode(page, id, &mut rules, &mut overflow)?
        };
        // Older pages still cover prose and Latin formulas during warm-up.
        let refresh = !p.header.contains(r"\LLphysical")
            && !data.words.iter().any(|w| w == r"$\scriptstyle \alpha$");
        Some((data.bank(xe, marks, rules)?, refresh))
    }

    fn bank(&self, xe: bool, marks: Vec<Mark>, rules: Vec<[f32; 4]>) -> Option<Bank> {
        let mut trace = self.trace.iter().filter(|s| s.starts_with("D "));
        let metrics = self.trace.iter().find(|s| s.starts_with("M "))?.clone();
        let spaces = numbers(&self.trace, "S ")?;
        let skips = |tag| {
            use crate::typeset::edition::vertical::Gap;
            let data = numbers::<8>(&self.trace, tag)?;
            Some([0, 4].map(|i| Gap {
                space: data[i],
                grow: data[i + 1],
                shrink: data[i + 2],
                cost: data[i + 3],
                ..Gap::default()
            }))
        };
        let settings = numbers(&self.trace, "P ")?;
        let expand = numbers(&self.trace, "E ").unwrap_or([0, 0, 1]);
        let mut edge = HashMap::new();
        let mut cuts = HashMap::new();
        let mut kern = HashMap::new();
        let mut punct = HashMap::new();
        for s in &self.trace {
            if let Some(info) = s.strip_prefix("K ") {
                let (pair, value) = info.split_once(',')?;
                kern.insert(pair.as_bytes().try_into().ok()?, value.parse().ok()?);
            }
            if let Some(info) = s.strip_prefix("J ") {
                let mut v = info.split(',');
                let mut value = || v.next()?.parse::<i32>().ok();
                punct.insert(
                    char::from_u32(value()? as u32)?,
                    [value()?, value()?, value()?],
                );
            }
            if let Some(info) = s.strip_prefix("C ") {
                let mut v = info.split(',');
                let mut value = || v.next()?.parse::<i32>().ok();
                let scale = settings[5] as f32 / 1000.;
                edge.insert(
                    char::from_u32(value()? as u32)?,
                    [value()? as f32 * scale, value()? as f32 * scale],
                );
            }
            if let Some(h) = s.strip_prefix("H ") {
                for word in h.split_whitespace().filter(|s| {
                    s.contains('-') && s.bytes().all(|b| b == b'-' || b.is_ascii_alphabetic())
                }) {
                    cuts.insert(
                        word.replace('-', ""),
                        word.match_indices('-')
                            .enumerate()
                            .map(|(i, (j, _))| j - i)
                            .collect(),
                    );
                }
            }
        }
        let x = marks.first()?.x;
        let origin = marks.first()?.y;
        let mut bottom = 0_i64;
        let mut map = HashMap::new();
        let mut glyphs = marks.into_iter().peekable();
        for (i, key) in self.words.iter().enumerate() {
            let mut fields = trace
                .next()?
                .strip_prefix("D ")?
                .split(',')
                .map(|v| v.parse::<i32>().ok());
            let (width, height, depth, sf) = (
                fields.next()??,
                fields.next()??,
                fields.next()??,
                fields.next()??,
            );
            // Keep the running height in TeX scaled points. Hundreds of
            // boxes can otherwise accumulate visible baseline drift.
            let baseline = if i == 0 {
                0
            } else {
                bottom + i64::from(height)
            };
            bottom = baseline + i64::from(depth) + 65536;
            let y = origin + baseline as f32 * BP;
            let top = origin + bottom as f32 * BP;
            let mut marks = Vec::new();
            while let Some(mut mark) = glyphs.next_if(|m| m.y < top - 0.5) {
                mark.x -= x;
                mark.y -= y;
                mark.device = None;
                marks.push(mark);
            }
            let ink = rules
                .iter()
                .filter(|r| r[1] >= y - height as f32 * BP - 0.05 && r[3] < top - 0.5)
                .map(|r| [r[0] - x, r[1] - y, r[2] - x, r[3] - y])
                .collect();
            if !marks.is_empty() && width > 0 && sf > 0 {
                map.insert(
                    key.clone(),
                    Word {
                        marks,
                        width,
                        height,
                        depth,
                        sf,
                        rules: ink,
                        ..Word::default()
                    },
                );
            }
        }
        let shaper = match &map.get("A")?.marks.first()?.font {
            ink::Face::OpenType(f, _, index) => harfrust::Font::new(f.font_data().to_vec(), *index),
            _ => None,
        };
        Some(Bank {
            displays: [skips("A ")?, skips("Q ")?],
            body: self
                .header
                .iter()
                .find_map(|s| s.strip_prefix("LLBODY ").map(str::to_owned)),
            kern,
            punct,
            shaper,
            cjk: numbers(&self.trace, "G "),
            cross: numbers(&self.trace, "X "),
            widow: numbers(&self.trace, "W ").unwrap_or([0])[0],
            edge,
            cuts,
            expand,
            settings,
            map,
            metrics,
            spaces,
            xe,
            cache: Default::default(),
        })
    }
}

#[test]
fn only_literal_boxes_reach_the_measurement_page() {
    let src = r"\documentclass{article}\begin{document}
        Text $\partial f / \partial x$ \input{private} ^^41 %comment \LLstop A\[x\]B";
    let p = Profile::read(src).unwrap();
    let mut s = Sample::plan(Path::new("book"), Path::new("main.tex"), src, &p).unwrap();
    let command = s.command(&p);
    assert!(command.contains(r"\LLword{Text}\LLword{$\partial f / \partial x$}"));
    for item in ["private", "^^41", "comment", "LLstop", r"\[x\]"] {
        assert!(!command.contains(item));
    }
}

#[test]
#[ignore = "requires TeX Live and the bundled engines"]
fn compose_new_math_from_measured_glyphs() -> anyhow::Result<()> {
    use super::super::Session;
    use std::sync::{Arc, atomic::AtomicBool};

    let cases = [
        r"$u_n$",
        r"$E = m c^{2}$",
        r"$a_i^2+b_j^2=c_k^2$",
        r"result.$x_i^2+\frac{a}{b}+\sqrt{y}$",
        r"$v^3-\frac{z}{\,}$",
        r"$f_j^3+X_y^g$",
        r"$\alpha_i+\beta_j=\theta_{i+1}$",
        r"$x_{i-1}^{n+2}+\pi^2\cdot r^2$",
        r"$a_{12}\times b_{32}\leq c_{\delta}$",
        r"$n\to\infty$",
        r"$x\approx\mu\pm\sigma$",
        r"$\partial f/\partial x+\frac{\alpha}{\beta}$",
        r"$\sqrt{\omega}+\chi_{\lambda}^{j}$",
    ];
    for (driver, pre) in [
        ("-pdf", r"\documentclass{article}"),
        (
            "-xelatex",
            "\\documentclass{article}\n\\usepackage{unicode-math}",
        ),
        ("-xelatex", r"\documentclass[UTF8,fontset=fandol]{ctexart}"),
        ("-lualatex", r"\documentclass[UTF8,fontset=fandol]{ctexart}"),
    ] {
        let src = format!("{pre}\n\\begin{{document}}\n{}", cases.join(" "));
        let p = Profile::with_driver(&src, driver).unwrap();
        let mut sample = Sample::plan(Path::new("book"), Path::new("main.tex"), &src, &p).unwrap();
        let (mut session, _) = Session::new(&p, Arc::new(AtomicBool::new(false)), None)?;
        let shape = Shape::Paragraph(Default::default());
        let mut command = sample.command(&p);
        let mut cases = cases.to_vec();
        if p.chinese {
            let mixed = r"测。$x_i^2+\frac{c}{d}$测";
            command.pop();
            command.push_str(&format!(r"\LLword{{{mixed}}}}}"));
            sample.words.push(mixed.into());
            cases.push(mixed);
        }
        let layout = session.measure(&command, shape, false, -1)?;
        sample.trace = layout.vertical;
        let mut bank = sample.bank(layout.xdv, layout.marks, layout.rules).unwrap();
        check_display(&mut session, &bank, driver)?;
        for text in cases {
            let expected = bank.map.remove(text).unwrap();
            let mut pieces = vec![];
            if text.contains(chinese) {
                bank.chinese_words(text, &mut pieces)
            } else {
                bank.push(text, &mut pieces)
            }
            .unwrap_or_else(|| panic!("{driver} {text}"));
            let mut actual = Word::default();
            for w in pieces {
                w.put(
                    actual.width as f32 * BP,
                    0.,
                    1.,
                    &mut actual.marks,
                    &mut actual.rules,
                );
                actual.width += w.width + w.gap.unwrap_or_default()[0].round() as i32;
                actual.height = actual.height.max(w.height);
                actual.depth = actual.depth.max(w.depth);
            }
            assert_eq!(actual.marks.len(), expected.marks.len(), "{driver} {text}");
            assert_eq!(actual.rules.len(), expected.rules.len(), "{driver} {text}");
            for (a, b) in actual.marks.iter().zip(&expected.marks) {
                assert!(
                    a.id == b.id && a.font == b.font && a.em == b.em,
                    "{driver} {text}"
                );
                assert!(
                    (a.x - b.x).abs() < 0.08 && (a.y - b.y).abs() < 0.08,
                    "{driver} {text} {:?} vs {:?}",
                    (a.x, a.y),
                    (b.x, b.y)
                );
            }
            for (a, b) in actual
                .rules
                .iter()
                .flatten()
                .zip(expected.rules.iter().flatten())
            {
                assert!((a - b).abs() < 0.08, "{driver} {text} rule {a} vs {b}");
            }
            for (a, b) in [actual.width, actual.height, actual.depth]
                .into_iter()
                .zip([expected.width, expected.height, expected.depth])
            {
                assert!(
                    (a - b).abs() as f32 * BP < 0.08,
                    "{driver} {text} extent {a} vs {b}"
                );
            }
        }
        assert!(bank.push(r"$\input{file}$", &mut vec![]).is_none());
        assert!(bank.push(r"$x_i", &mut vec![]).is_none());
    }
    Ok(())
}

#[cfg(test)]
fn check_display(
    session: &mut super::super::Session,
    bank: &Bank,
    driver: &str,
) -> anyhow::Result<()> {
    use super::super::flow::Spacing;
    let shape = crate::typeset::edition::LineContext {
        width: 300 * 65536,
        indent: 15 * 65536,
        ..Default::default()
    };
    for text in [
        r"A \[x_i^2+\frac{a}{b}+\sqrt{y}\] B",
        r"A \[z^n-\frac{y}{\,}\]",
        r"A \[f_j^3+\sqrt{M}\] B",
        r"A \[x_j^g+E_0^g\] B",
        r"A \[\alpha_{i+1}^2+\beta_{j-1}^2\geq\gamma^2\] B",
        r"A \[\sqrt{\tau}\cdot\frac{\rho}{\delta}\to\infty\] B",
        r"A B C D E F G H I J K L M N O P \[x_i^2+\frac{a}{b}\] Q",
    ] {
        let expected = session.measure(
            &format!(r"\LLflow {text}"),
            Shape::Paragraph(shape),
            false,
            -1,
        )?;
        let (spacing, native) = Spacing::read(&expected.vertical, expected.rows, None).unwrap();
        let (actual, rows) = bank
            .layout(text, shape, &spacing, None, None)
            .unwrap_or_else(|| panic!("missing display {driver} {text}"));
        assert_eq!(rows.len(), native.len(), "{driver} {text}");
        assert_eq!(actual.marks.len(), expected.marks.len(), "{driver} {text}");
        assert_eq!(actual.rules.len(), expected.rules.len(), "{driver} {text}");
        let first = (&actual.marks[0], &expected.marks[0]);
        let dx = first.0.x - first.1.x;
        let dy = first.0.y - first.1.y;
        for (a, b) in actual.marks.iter().zip(&expected.marks) {
            assert!(
                a.id == b.id && a.font == b.font && a.em == b.em,
                "{driver} {text}"
            );
            let delta = (a.x - b.x - dx, a.y - b.y - dy);
            assert!(
                delta.0.abs() < 0.08 && delta.1.abs() < 0.08,
                "{driver} {text} {delta:?}"
            );
        }
        for (a, b) in actual.rules.iter().zip(&expected.rules) {
            for k in 0..4 {
                assert!(
                    (a[k] - b[k] - [dx, dy][k % 2]).abs() < 0.08,
                    "{driver} {text} {k}"
                );
            }
        }
    }
    Ok(())
}
