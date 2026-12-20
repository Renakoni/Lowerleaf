//! Derive bibliography and index jobs from files TeX actually wrote.
//! Store their content signatures with the private recorder. A checkpoint
//! then rolls the control files, results and dependency information back
//! together, even when the editor has already advanced to a new revision.
use super::{PassFiles, check_progress};
#[cfg(windows)]
use crate::typeset::texlive;
use crate::{
    platform::command,
    typeset::{edition::Auxiliary, process::capture},
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
};

type Keys = BTreeMap<PathBuf, [u8; 32]>;
const PREFIX: &str = "LOWERLEAF ";

pub(super) struct Jobs {
    saved: Keys,
    dependencies: BTreeSet<PathBuf>,
    resolved: BTreeMap<String, Option<PathBuf>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Bibtex,
    Biber,
    Index,
}

struct Rule<'a> {
    tool: Tool,
    control: &'a Path,
    files: Vec<String>,
    key: Sha256,
}

fn argument<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    Some(line.strip_prefix(prefix)?.split_once('}')?.0)
}

fn with_suffix(name: &str, suffix: &str) -> String {
    if name.ends_with(suffix) {
        name.to_owned()
    } else {
        format!("{name}{suffix}")
    }
}

// BibTeX follows chapter files in order. The answers (\bibcite) and the
// positions of ordinary labels are outputs, not part of the request.
fn citations(file: &Path, state: &Auxiliary, seen: &mut BTreeSet<PathBuf>, rule: &mut Rule<'_>) {
    let Some(data) = state.get(file) else { return };
    if !seen.insert(file.to_owned()) {
        return;
    }
    for line in String::from_utf8_lossy(data).lines() {
        if let Some(name) = argument(line, r"\@input{") {
            citations(Path::new(name), state, seen, rule);
            continue;
        }
        if let Some(names) = argument(line, r"\bibdata{") {
            for name in names.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                rule.files.push(with_suffix(name, ".bib"));
            }
        } else if let Some(name) = argument(line, r"\bibstyle{") {
            rule.files.push(with_suffix(name, ".bst"));
        } else if !line.starts_with(r"\citation{") {
            continue;
        }
        rule.key.update(line);
        rule.key.update(b"\n");
    }
}

fn outputs(recorder: &str) -> BTreeSet<&Path> {
    recorder
        .lines()
        .filter_map(|s| {
            let value = s.strip_prefix("OUTPUT ")?;
            let file = Path::new(value.strip_prefix("./").unwrap_or(value));
            file.strip_prefix(".lowerleaf").ok()
        })
        .collect()
}

fn rules<'a>(state: &'a Auxiliary, active: &BTreeSet<&Path>) -> Result<Vec<Rule<'a>>> {
    let mut result = Vec::new();
    for name in active.iter() {
        let Some((path, bytes)) = state.get_key_value(*name) else {
            continue;
        };
        let mut files = Vec::new();
        let tool = match path.extension().and_then(|s| s.to_str()) {
            Some("aux") => {
                if !bytes
                    .split(|&b| b == b'\n')
                    .any(|s| s.starts_with(br"\bibdata{"))
                    || active.contains(path.with_extension("bcf").as_path())
                {
                    continue;
                }
                let mut rule = Rule {
                    tool: Tool::Bibtex,
                    control: path,
                    files,
                    key: Sha256::new(),
                };
                citations(path, state, &mut BTreeSet::new(), &mut rule);
                result.push(rule);
                continue;
            }
            Some("bcf") if !bytes.is_empty() => {
                let xml = roxmltree::Document::parse(std::str::from_utf8(bytes)?)
                    .context("无法读取 Biber 控制文件")?;
                for node in xml
                    .descendants()
                    .filter(|n| n.tag_name().name() == "datasource")
                {
                    if let Some(source) = node.text() {
                        files.push(source.to_owned());
                    }
                }
                Tool::Biber
            }
            Some("idx") => Tool::Index,
            _ => continue,
        };
        result.push(Rule {
            tool,
            control: path,
            files,
            key: Sha256::new_with_prefix(bytes),
        });
    }
    Ok(result)
}

fn bib_search(cmd: &mut Command, root: &Path) -> Result<()> {
    // BibTeX changes into the output directory to resolve \@input.
    // Retain the original project search, including journal bst/ trees.
    for var in ["BIBINPUTS", "BSTINPUTS"] {
        let mut dirs = vec![root.to_owned()];
        if let Some(paths) = env::var_os(var) {
            dirs.extend(env::split_paths(&paths).map(|p| {
                if p.as_os_str().is_empty() {
                    p
                } else {
                    root.join(p)
                }
            }));
        } else {
            dirs.push(PathBuf::new());
            if var == "BSTINPUTS" && root.join("bst").is_dir() {
                dirs.push(root.join("bst"));
            }
        }
        cmd.env(var, env::join_paths(dirs)?);
    }
    Ok(())
}

impl Jobs {
    pub(super) fn read(pdf: &Path) -> Self {
        let saved = fs::read_to_string(pdf.with_extension("fls"))
            .ok()
            .and_then(|s| serde_json::from_str(s.lines().last()?.strip_prefix(PREFIX)?).ok())
            .unwrap_or_default();
        Self {
            saved,
            dependencies: BTreeSet::new(),
            resolved: BTreeMap::new(),
        }
    }

    fn resolve(&mut self, root: &Path, name: &str, stop: &AtomicBool) -> Option<PathBuf> {
        let local = root.join(name);
        if local.is_file() {
            return Some(local);
        }
        let generated = root.join(".lowerleaf").join(name);
        if generated.is_file() {
            return Some(generated);
        }
        self.resolved
            .entry(name.to_owned())
            .or_insert_with(|| {
                let format = if name.ends_with(".bst") { "bst" } else { "bib" };
                #[cfg(windows)]
                let mut cmd = texlive::lookup();
                #[cfg(not(windows))]
                let mut cmd = command("kpsewhich");
                bib_search(&mut cmd, root).ok()?;
                cmd.current_dir(root)
                    .arg(format!("--format={format}"))
                    .arg("--")
                    .arg(name);
                let bytes = capture(cmd, Stdio::null(), stop, 15).ok()?;
                let selected = std::str::from_utf8(&bytes).ok()?.lines().next()?;
                Some(root.join(selected))
            })
            .clone()
    }

    pub(super) fn apply(
        &mut self,
        pdf: &Path,
        pass: &mut PassFiles,
        stop: &AtomicBool,
        mut progress: impl FnMut(bool) -> bool,
    ) -> Result<(u64, bool)> {
        let out = pdf.parent().context("输出目录")?;
        let root = out.parent().context("项目目录")?;
        let state = pass.auxiliary.as_mut().context("辅助文件")?;
        let mut peak = 0;
        let mut changed = false;
        let mut updates = Vec::new();
        self.dependencies.clear();
        let mut next = Keys::new();
        let active = outputs(&pass.recorder);
        let mut missing_db = BTreeSet::new();
        let requests = rules(state, &active)?;
        let single = requests.len() == 1;
        for mut rule in requests {
            let index = rule.tool == Tool::Index;
            let product = rule
                .control
                .with_extension(if index { "ind" } else { "bbl" });
            let old = state.get(&product);
            let mut missing = false;
            for name in rule.files {
                rule.key.update(name.as_bytes());
                let Some(path) = self.resolve(root, &name, stop) else {
                    missing |= name.ends_with(".bib");
                    continue;
                };
                rule.key.update(Sha256::digest(fs::read(&path)?));
                if !path.starts_with(out) {
                    self.dependencies
                        .insert(path.strip_prefix(root).unwrap_or(&path).to_owned());
                }
            }
            // A submitted paper may have a finished bibliography but no
            // database. An unfinished one may have neither. Let TeX show
            // its usual missing citations until the database arrives.
            if missing && (rule.tool == Tool::Bibtex || root.join(&product).is_file()) {
                missing_db.insert(product);
                continue;
            }
            let signature =
                |data: &[u8]| -> [u8; 32] { rule.key.clone().chain_update(data).finalize().into() };
            if let Some(key) = old.map(|data| signature(data))
                && self.saved.get(&product) == Some(&key)
            {
                next.insert(product, key);
                continue;
            }
            let cmd = match rule.tool {
                Tool::Bibtex => {
                    #[cfg(windows)]
                    let mut cmd = texlive::bibtex();
                    #[cfg(not(windows))]
                    let mut cmd = command("bibtex");
                    bib_search(&mut cmd, root)?;
                    cmd.current_dir(out).arg(Path::new(".").join(rule.control));
                    cmd
                }
                Tool::Biber => {
                    #[cfg(windows)]
                    let mut cmd = texlive::biber();
                    #[cfg(not(windows))]
                    let mut cmd = command("biber");
                    cmd.current_dir(root)
                        .arg(Path::new(".lowerleaf").join(rule.control));
                    cmd
                }
                Tool::Index => {
                    let mut cmd = command("makeindex");
                    cmd.current_dir(out).arg(Path::new(".").join(rule.control));
                    cmd
                }
            };
            // With no previous .bbl a successful Biber run necessarily
            // changes the pass. The next preamble can start immediately.
            let prepare = single && rule.tool == Tool::Biber && old.is_none();
            ensure!(progress(prepare), "本次排版已被更新的稿件取代");
            #[cfg(test)]
            eprintln!("Lowerleaf tool {}", rule.control.display());
            match check_progress(cmd, stop, 120, None, || progress(false)) {
                Ok(bytes) => peak = peak.max(bytes),
                // BibTeX still writes a style-specific empty bibliography.
                Err(e)
                    if rule.tool == Tool::Bibtex
                        && e.to_string().contains(r"I found no \citation commands")
                        && e.to_string().ends_with("(There was 1 error message)") => {}
                Err(e) => return Err(e),
            }
            let data = fs::read(out.join(&product))
                .with_context(|| format!("缺少排版输出 {}", product.display()))?;
            changed |= old != Some(&data);
            next.insert(product.clone(), signature(&data));
            updates.push((product, data));
        }
        // A private result shadows a supplied .bbl, even for indirect
        // \input calls. Retire it once its request disappears. Leave files
        // written by the manuscript itself alone.
        let stale: Vec<_> = state
            .keys()
            .filter(|name| {
                name.extension().is_some_and(|s| s == "bbl")
                    && !next.contains_key(*name)
                    && !active.contains(name.as_path())
                    && (missing_db.contains(*name) || root.join(name).is_file())
            })
            .cloned()
            .collect();
        for product in stale {
            fs::remove_file(out.join(&product))?;
            state.remove(&product);
            changed = true;
        }
        self.saved = next;
        state.extend(updates);
        Ok((peak, changed))
    }

    pub(super) fn finish(&self, pdf: &Path, pass: &mut PassFiles) -> Result<()> {
        if self.saved.is_empty() {
            return Ok(());
        }
        let mut trailer = String::new();
        for path in &self.dependencies {
            trailer.push_str("INPUT ");
            trailer.push_str(path.to_str().context("文献路径")?);
            trailer.push('\n');
        }
        trailer.push_str(PREFIX);
        trailer.push_str(&serde_json::to_string(&self.saved)?);
        trailer.push('\n');
        fs::OpenOptions::new()
            .append(true)
            .open(pdf.with_extension("fls"))?
            .write_all(trailer.as_bytes())?;
        pass.recorder.push_str(&trailer);
        Ok(())
    }
}

#[test]
fn bibtex_reads_chapter_requests_but_not_previous_answers() -> Result<()> {
    let active = outputs("OUTPUT .lowerleaf/main.aux\nOUTPUT .lowerleaf/chap/a.aux\n");
    let key = |cite, answer| -> Result<_> {
        let state = Auxiliary::from([
            (
                "main.aux".into(),
                b"\\@input{chap/a.aux}\n\\bibdata{db.bib,extra}\n\\bibstyle{plain}\n".to_vec(),
            ),
            (
                "chap/a.aux".into(),
                format!("\\citation{{{cite}}}\n\\bibcite{{{cite}}}{{{answer}}}\n").into_bytes(),
            ),
            ("old.idx".into(), b"\\indexentry{old}{1}\n".to_vec()),
        ]);
        let mut requests = rules(&state, &active)?;
        assert_eq!(requests.len(), 1);
        let rule = requests.pop().unwrap();
        assert_eq!(rule.files, ["db.bib", "extra.bib", "plain.bst"]);
        Ok(rule.key.finalize())
    };
    assert_eq!(key("a", 1)?, key("a", 2)?);
    assert_ne!(key("a", 1)?, key("b", 1)?);
    Ok(())
}
