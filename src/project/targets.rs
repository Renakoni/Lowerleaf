//! Entry points and source ownership. Only resolve names already in the project
//! snapshot. In particular, never follow a root directive out of an imported ZIP.
use super::{Inputs, is_tex, is_typst};
use regex::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};

pub fn manuscript(path: &Path) -> bool {
    is_tex(path) || is_typst(path)
}

fn relative(from: &Path, name: &str) -> Option<PathBuf> {
    let mut path = if is_typst(from) && name.starts_with('/') {
        PathBuf::new()
    } else {
        from.parent()?.to_owned()
    };
    for part in Path::new(name.trim_start_matches('/')).components() {
        match part {
            Component::Normal(s) => path.push(s),
            Component::CurDir => {}
            Component::ParentDir => {
                if !path.pop() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(path)
}

pub fn tex_root(text: &str) -> Option<&str> {
    text.lines().take(12).find_map(|line| {
        let (key, value) = line.split_once('=')?;
        key.trim()
            .replace(' ', "")
            .eq_ignore_ascii_case("%!texroot")
            .then_some(value.trim())
    })
}

#[derive(Default)]
pub struct Catalog {
    pub entries: BTreeSet<PathBuf>,
    links: BTreeMap<PathBuf, Vec<PathBuf>>,
    roots: BTreeMap<PathBuf, PathBuf>,
}
impl Catalog {
    pub fn read(inputs: &Inputs) -> Self {
        static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\documentclass\b").unwrap());
        static TEX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"\\(?:input|include|subfile)\s*\{([^{}]+)\}").unwrap());
        static TYP: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"#(?:include|import)\s*"([^"]+)""#).unwrap());
        let mut result = Self::default();
        let mut included = BTreeSet::new();
        for (path, src) in &inputs.texts {
            if !manuscript(path) {
                continue;
            }
            let typ = is_typst(path);
            if !typ
                && let Some(name) = tex_root(src)
                && let Some(root) = relative(path, name)
                && is_tex(&root)
                && inputs.texts.contains_key(&root)
                && root != *path
            {
                result.roots.insert(path.clone(), root);
            }
            // A multi-line function or template can span hundreds of lines,
            // yet still produce no content when evaluated on its own.
            let mut entry = typ
                && typst_syntax::parse(src.trim_start_matches('\u{feff}'))
                    .children()
                    .any(|node| {
                        use typst_syntax::SyntaxKind::*;
                        !node.kind().is_trivia()
                            && !matches!(node.kind(), Hash | LetBinding | ModuleImport | Semicolon)
                    });
            for line in src.lines() {
                let line = line.trim_start_matches('\u{feff}').trim();
                let code = if typ {
                    line.split("//").next().unwrap()
                } else {
                    line.split('%').next().unwrap()
                };
                if code.is_empty() {
                    continue;
                }
                entry |= !typ && CLASS.is_match(code);
                for cap in (if typ { &TYP } else { &TEX }).captures_iter(code) {
                    let Some(mut child) = relative(path, cap[1].trim()) else {
                        continue;
                    };
                    if !typ && child.extension().is_none() {
                        child.set_extension("tex");
                    }
                    if manuscript(&child) && inputs.texts.contains_key(&child) {
                        included.insert(child.clone());
                        result.links.entry(path.clone()).or_default().push(child);
                    }
                }
            }
            if entry
                || (typ
                    && path
                        .file_name()
                        .is_some_and(|s| s.eq_ignore_ascii_case("main.typ")))
            {
                result.entries.insert(path.clone());
            }
        }
        result
            .entries
            .retain(|p| !result.roots.contains_key(p) && (!is_typst(p) || !included.contains(p)));
        result.entries.extend(result.roots.values().cloned());
        result
    }

    fn contains(&self, entry: &Path, file: &Path) -> bool {
        let mut todo = vec![entry];
        let mut visited = BTreeSet::new();
        while let Some(path) = todo.pop() {
            if path == file {
                return true;
            }
            if visited.insert(path)
                && let Some(children) = self.links.get(path)
            {
                todo.extend(children.iter().map(PathBuf::as_path));
            }
        }
        false
    }

    // Shared or ambiguous chapters stay with their current proof.
    pub fn follow(
        &self,
        file: &Path,
        current: &Path,
        recorded: &BTreeMap<PathBuf, BTreeSet<PathBuf>>,
    ) -> Option<PathBuf> {
        if !manuscript(file) || file == current {
            return None;
        }
        if let Some(root) = self.roots.get(file) {
            return Some(root.clone());
        }
        let used = |entry: &Path| {
            recorded
                .get(entry)
                .is_some_and(|files| files.contains(file))
                || self.contains(entry, file)
        };
        if self.entries.contains(file) && is_tex(file) {
            return Some(file.to_owned());
        }
        if used(current) {
            return None;
        }
        let mut owners = self
            .entries
            .iter()
            .filter(|p| p.as_path() != file && used(p));
        if let Some(one) = owners.next() {
            return owners.next().is_none().then(|| one.clone());
        }
        self.entries.contains(file).then(|| file.to_owned())
    }

    pub fn recommended(&self) -> Option<&Path> {
        self.entries
            .iter()
            .min_by_key(|p| {
                let name = p
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                (
                    match name.as_str() {
                        "main" => 0,
                        "manuscript" | "paper" | "thesis" => 1,
                        "cover-letter" | "supplement" | "response" => 3,
                        _ => 2,
                    },
                    p.components().count(),
                )
            })
            .map(PathBuf::as_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets_resolve_chapters_without_stealing_shared_files() {
        let inputs = Inputs {
            dirs: vec![],
            assets: Default::default(),
            texts: [
                (
                    "paper.tex",
                    r"\documentclass{article}\input{ch/a}\include{shared}",
                ),
                ("letter.tex", r"\documentclass{letter}\input{shared}"),
                ("shared.tex", "content"),
                ("ch/a.tex", r"\input{b}"),
                ("ch/b.tex", "text"),
                ("ch/c.tex", "% !TeX root = ../letter.tex"),
                ("bad.tex", "% \\documentclass{article}"),
                ("paper.typ", "#include \"ch/one.typ\""),
                ("ch/one.typ", "= Test"),
                ("lib.typ", "#let foo(x) = [\n  #x\n]\n/* notes\nend */"),
                ("refs.bib", "data"),
            ]
            .into_iter()
            .map(|(p, s)| (p.into(), s.into()))
            .collect(),
        };
        let c = Catalog::read(&inputs);
        assert_eq!(c.entries.len(), 3);
        for (file, current, want) in [
            ("ch/b.tex", "letter.tex", Some("paper.tex")),
            ("shared.tex", "letter.tex", None),
            ("shared.tex", "paper.typ", None),
            ("ch/c.tex", "paper.tex", Some("letter.tex")),
            ("paper.typ", "letter.tex", Some("paper.typ")),
            ("ch/one.typ", "paper.tex", Some("paper.typ")),
            ("refs.bib", "letter.tex", None),
            ("lib.typ", "paper.typ", None),
        ] {
            assert_eq!(
                c.follow(Path::new(file), Path::new(current), &Default::default())
                    .as_deref(),
                want.map(Path::new),
                "{file}"
            )
        }
    }
}
