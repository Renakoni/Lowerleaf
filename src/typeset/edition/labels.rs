//! Freeze simple numeric references from the same proof that owns the
//! SyncTeX index. No auxiliary-file control sequence reaches the worker.
use std::{collections::HashMap, fs, path::Path};

#[derive(Default)]
pub(super) struct Labels {
    plain: bool,
    biblatex: bool,
    entries: HashMap<String, Option<String>>,
}

fn number(s: &str) -> bool {
    !s.is_empty()
        && s.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

impl Labels {
    pub(super) fn read(file: &Path, state: Option<&super::Auxiliary>) -> Self {
        let raw;
        let bytes = if let Some(data) = state.and_then(|s| s.get(Path::new(file.file_name()?))) {
            data
        } else {
            let Ok(data) = fs::read(file) else {
                return Self::default();
            };
            raw = data;
            &raw
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Self::default();
        };
        if text.contains(r"\hyper@newdestlabel")
            || text.contains(r"\HyField@")
            || text.contains(r"\HyperFirstAtBeginDocument")
        {
            return Self::default();
        }
        let mut result = Self {
            plain: true,
            biblatex: text.contains(r"\abx@aux@"),
            ..Self::default()
        };
        for line in text.lines() {
            if let Some((key, raw)) = line
                .strip_prefix(r"\newlabel{")
                .and_then(|s| s.split_once("}{{"))
            {
                if let Some((label, rest)) = raw.split_once("}{")
                    && let Some((page, _)) = rest.split_once('}')
                {
                    result.add("ref", key, label);
                    result.add("pageref", key, page);
                }
            } else if let Some((key, value)) = line
                .strip_prefix(r"\bibcite{")
                .and_then(|s| s.strip_suffix('}'))
                .and_then(|s| s.split_once("}{"))
            {
                result.add("cite", key, value);
            }
        }
        result
    }
    fn add(&mut self, kind: &str, key: &str, value: &str) {
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b":-._".contains(&b))
        {
            return;
        }
        let name = if kind == "cite" {
            "LLCitation"
        } else {
            "LLNumber"
        };
        self.entries
            .entry(format!(r"\{kind}{{{key}}}"))
            .and_modify(|v| *v = None)
            .or_insert_with(|| number(value).then(|| format!(r"\{name}{{{value}}}")));
    }
    fn expand<'a>(&self, mut text: &'a str) -> Option<(String, Vec<&'a str>)> {
        let mut result = String::new();
        let mut keys = Vec::new();
        while let Some(i) = text.find('\\') {
            result.push_str(&text[..i]);
            text = &text[i..];
            if [r"\ref{", r"\pageref{", r"\cite{"]
                .iter()
                .any(|p| text.starts_with(p))
            {
                let n = text.find('}')? + 1;
                let tag = &text[..n];
                result.push_str(self.entries.get(tag)?.as_ref()?);
                keys.push(tag);
                text = &text[n..];
            } else {
                result.push('\\');
                text = &text[1..];
            }
        }
        result.push_str(text);
        Some((result, keys))
    }
}

#[test]
fn long_auxiliary_retains_labels_and_honors_late_hyperref() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join(".lowerleaf");
    fs::create_dir(&dir)?;
    let key = "some-name-".repeat(30);
    let body = "% previous entry\n".repeat(260_000);
    let aux = dir.join("main.aux");
    let src = format!("{body}\\newlabel{{{key}}}{{{{3.21}}{{90}}}}\n");
    fs::write(&aux, &src)?;
    let state = super::auxiliary_state(&dir.join("main.pdf")).unwrap();
    assert_eq!(state[Path::new("main.aux")], src.as_bytes());
    let labels = Labels::read(&aux, Some(&state));
    assert_eq!(
        labels.expand(&format!(r"\ref{{{key}}}")).unwrap().0,
        r"\LLNumber{3.21}"
    );
    fs::write(&aux, format!(r"{src}\hyper@newdestlabel"))?;
    assert!(!Labels::read(&aux, None).plain);
    Ok(())
}

impl super::Edition {
    pub(in crate::typeset) fn theorem_number(&self, key: &str) -> Option<&str> {
        self.labels
            .entries
            .get(&format!(r"\ref{{{key}}}"))?
            .as_ref()?
            .strip_prefix(r"\LLNumber{")?
            .strip_suffix('}')
    }
    pub(in crate::typeset) fn fixed_numbers(
        &self,
        page: usize,
        file: &Path,
        end: usize,
        old: &str,
        new: &str,
    ) -> Option<(String, String)> {
        // Class files may have loaded hyperref without an explicit usepackage.
        // A link outline is not a black glyph and must never be erased.
        if !self.labels.plain {
            return None;
        }
        let marked;
        let (old, new) =
            if old.contains(r"\footnote{") || self.labels.biblatex && old.contains(r"\cite{") {
                marked = self.terminal_mark(page, file, end, old, new)?;
                (marked.0.as_str(), marked.1.as_str())
            } else {
                (old, new)
            };
        let (before, a) = self.labels.expand(old)?;
        let (after, b) = self.labels.expand(new)?;
        (a == b && (!a.is_empty() || old.contains(r"\LL"))).then_some((before, after))
    }
}
