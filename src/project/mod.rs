pub mod compile_prefs;
pub mod draft;
pub(crate) mod external;
pub mod files;
pub mod git;
pub mod revisions;
pub mod targets;

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

#[derive(Clone, PartialEq, Eq)]
pub struct Inputs {
    pub dirs: Vec<PathBuf>,
    pub texts: BTreeMap<PathBuf, String>,
    assets: BTreeMap<PathBuf, AssetStamp>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize)]
struct AssetStamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(windows)]
    change: Option<i64>,
    #[cfg(unix)]
    change: (i64, i64),
}

impl AssetStamp {
    fn read(_path: &Path, m: &fs::Metadata) -> Self {
        Self {
            len: m.len(),
            modified: m.modified().ok(),
            #[cfg(windows)]
            change: crate::platform::windows::attributes(_path)
                .ok()
                .and_then(|file| crate::platform::windows::change_time(&file)),
            #[cfg(unix)]
            change: {
                use std::os::unix::fs::MetadataExt;
                (m.ctime(), m.ctime_nsec())
            },
        }
    }
}

fn fingerprint(path: &Path) -> io::Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

pub fn is_typst(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("typ"))
}
pub fn is_tex(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("tex") || x.eq_ignore_ascii_case("ltx"))
}
pub fn display_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(net) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{net}");
        }
        s.trim_start_matches(r"\\?\").to_owned()
    }
    #[cfg(not(windows))]
    s.into_owned()
}

pub fn reveal(path: &Path) -> Result<()> {
    let file = path.canonicalize().context("找不到文件位置")?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        crate::platform::command("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", display_path(&file)))
            .spawn()
            .context("无法打开文件资源管理器")?;
    }
    #[cfg(target_os = "macos")]
    crate::platform::command("open")
        .arg("-R")
        .arg(file)
        .spawn()?;
    #[cfg(not(any(windows, target_os = "macos")))]
    crate::platform::command("xdg-open")
        .arg(file.parent().context("缺少文件目录")?)
        .spawn()?;
    Ok(())
}
pub fn editable(path: &Path) -> bool {
    files::Kind::of(path) == files::Kind::Source
}
pub fn asset(path: &Path) -> bool {
    files::Kind::of(path).is_input()
}

// The saved proof and its live preview must agree on external inputs.
pub(crate) fn tex_environment(inputs: &Inputs, pdf: &Path, files: &str) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    ensure!(!files.is_empty(), "缺少 TeX 文件记录");
    let root = pdf
        .parent()
        .and_then(Path::parent)
        .context("TeX 工作目录")?;
    // The recorder also includes inputs of the bibliography jobs.
    let names: std::collections::BTreeSet<_> = files
        .lines()
        .filter_map(|s| s.strip_prefix("INPUT "))
        .filter(|s| {
            let path = Path::new(s.strip_prefix("./").unwrap_or(s));
            !path.starts_with(".lowerleaf")
                && !inputs.texts.contains_key(path)
                && !inputs.assets.contains_key(path)
        })
        .map(Path::new)
        .collect();
    let mut paths = Vec::with_capacity(names.len());
    for &path in &names {
        // Luaotfload appends requests from every document to this memo.
        // Keep the font database and the resolved files themselves. Older
        // recorders that omit the physical fonts still need the memo.
        if matches!(
            path.file_name().and_then(|s| s.to_str()),
            Some("luaotfload-lookup-cache.luc" | "luaotfload-lookup-cache.lua")
        ) && names.contains(path.with_file_name("luaotfload-names.luc.gz").as_path())
            && names.iter().any(|p| {
                p.is_absolute()
                    && matches!(
                        p.extension().and_then(|s| s.to_str()),
                        Some("otf" | "ttf" | "ttc")
                    )
            })
        {
            continue;
        }
        paths.push(path);
    }
    let record = |paths: &[&Path]| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        for &path in paths {
            let file = root.join(path);
            // Windows file opens reject directories. On Unix reject pipes
            // and devices before trying to read the file.
            #[cfg(not(windows))]
            let meta = file.metadata()?;
            #[cfg(not(windows))]
            ensure!(meta.is_file(), "不是排版输入文件");
            serde_json::to_writer(&mut bytes, path)?;
            if editable(&file) {
                bytes.extend_from_slice(&fingerprint(&file)?);
            } else {
                #[cfg(windows)]
                let stamp = {
                    let handle = crate::platform::windows::attributes(&file)?;
                    let meta = handle.metadata()?;
                    AssetStamp {
                        len: meta.len(),
                        modified: meta.modified().ok(),
                        change: crate::platform::windows::change_time(&handle),
                    }
                };
                #[cfg(not(windows))]
                let stamp = AssetStamp::read(&file, &meta);
                serde_json::to_writer(&mut bytes, &stamp)?;
            }
        }
        Ok(bytes)
    };
    // Keep the same ordered byte stream across machines and thread counts.
    let workers = crate::platform::background_parallelism();
    let mut slices = paths.chunks(paths.len().div_ceil(workers).max(64));
    let mut key = Sha256::new();
    if let Some(first) = slices.next() {
        std::thread::scope(|scope| -> Result<()> {
            let jobs: Vec<_> = slices
                .map(|part| scope.spawn(move || record(part)))
                .collect();
            key.update(record(first)?);
            for job in jobs {
                key.update(job.join().unwrap()?);
            }
            Ok(())
        })?;
    }
    Ok(key.finalize().into())
}

#[test]
fn external_inputs_keep_the_order_of_the_saved_proof() -> Result<()> {
    use sha2::{Digest, Sha256};
    let work = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    fs::write(work.path().join(main), "")?;
    let inputs = Inputs::read(work.path(), main)?;
    let pdf = work.path().join(".lowerleaf/main.pdf");
    let packages = tempfile::tempdir()?;
    let mut recorder = String::new();
    let mut expected = Sha256::new();
    for i in 0..130 {
        let path = packages.path().join(format!("{i:03}.sty"));
        fs::write(&path, "abc")?;
        recorder.insert_str(0, &format!("INPUT {}\n", path.display()));
        serde_json::to_writer(&mut expected, &path)?;
        expected.update(fingerprint(&path)?);
    }
    let key = || tex_environment(&inputs, &pdf, &recorder);
    let original = key()?;
    assert_eq!(original, <[u8; 32]>::from(expected.finalize()));
    fs::write(packages.path().join("129.sty"), "def")?;
    assert_ne!(key()?, original);
    Ok(())
}

#[test]
fn font_queries_in_another_project_do_not_invalidate_measured_fonts() -> Result<()> {
    let work = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    fs::write(work.path().join(main), "")?;
    let inputs = Inputs::read(work.path(), main)?;
    let pdf = work.path().join(".lowerleaf/main.pdf");
    let fonts = tempfile::tempdir()?;
    let db = fonts.path().join("luaotfload-names.luc.gz");
    let memo = fonts.path().join("luaotfload-lookup-cache.luc");
    let face = fonts.path().join("body.otf");
    let standard = format!("INPUT {}\nINPUT {}\n", db.display(), memo.display());
    let resolved = format!("{standard}INPUT {}\n", face.display());
    let key = |files: &str| tex_environment(&inputs, &pdf, files);
    for path in [&db, &memo, &face] {
        fs::write(path, "original")?;
    }
    let previous = key(&standard)?;
    let original = key(&resolved)?;
    fs::write(&memo, "more queries")?;
    assert_eq!(key(&resolved)?, original);
    assert_ne!(key(&standard)?, previous);
    fs::write(&face, "new font file")?;
    let changed = key(&resolved)?;
    assert_ne!(changed, original);
    fs::write(&db, "updated names")?;
    assert_ne!(key(&resolved)?, changed);
    Ok(())
}

impl Inputs {
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.texts.keys().chain(self.assets.keys())
    }
    // Literal names are hints only. Match existing assets, preserving dots in stems.
    pub(crate) fn graphic_names(&self) -> impl Iterator<Item = &Path> {
        use crate::tex::{tex_group, tokens};
        self.texts
            .iter()
            .filter(|(p, s)| is_tex(p) && s.contains(r"\includegraphics"))
            .flat_map(move |(_, text)| {
                let mut comment = false;
                tokens(text).filter_map(move |(at, token, _)| {
                    if comment || token == "%" {
                        comment = token != "\n";
                        return None;
                    }
                    if token != "\\" {
                        return None;
                    }
                    let tail = text[at..].strip_prefix(r"\includegraphics")?;
                    // A broken optional argument must not swallow the next figure.
                    let tail = tail.split(r"\includegraphics").next()?;
                    let tail = tail.strip_prefix('*').unwrap_or(tail);
                    let (_, tail) = tex_group(tail, true).unwrap_or(("", tail));
                    let name = tex_group(tail, false)?.0.trim();
                    let name = name
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .unwrap_or(name);
                    let path = Path::new(name.strip_prefix("./").unwrap_or(name));
                    let find = |p: &Path| self.assets.get_key_value(p).map(|(k, _)| k.as_path());
                    find(path).or_else(|| {
                        ["pdf", "png", "jpg", "jpeg", "eps"]
                            .into_iter()
                            .find_map(|ext| find(&path.with_added_extension(ext)))
                    })
                })
            })
    }

    pub(crate) fn same_asset(&self, previous: &Self, name: &Path) -> bool {
        self.assets
            .get(name)
            .is_some_and(|s| previous.assets.get(name) == Some(s))
    }
    pub(crate) fn asset_current(&self, name: &Path, root: &Path) -> io::Result<bool> {
        let path = root.join(name);
        let meta = fs::symlink_metadata(&path)?;
        Ok(meta.is_file() && self.assets.get(name) == Some(&AssetStamp::read(&path, &meta)))
    }
    pub(crate) fn has_asset(&self, name: &Path) -> bool {
        self.assets.contains_key(name)
    }
    pub(crate) fn asset_size(&self, name: &Path) -> Option<u64> {
        self.assets.get(name).map(|stamp| stamp.len)
    }
    // A completed raster can wait in the channel after the next export.
    // Check only its file at presentation, without rescanning the project.
    pub(crate) fn picture_current(&self, root: &Path, prior: &Self) -> bool {
        self.replaced_picture(prior).is_some_and(|file| {
            let path = root.join(file);
            path.symlink_metadata()
                .is_ok_and(|m| m.is_file() && self.assets[file] == AssetStamp::read(&path, &m))
        })
    }

    // Reading file contents or metadata can also change distant text.
    pub(crate) fn reads_file_details(&self) -> bool {
        self.texts
            .values()
            .any(|s| Self::text_reads_file_details(s))
    }

    pub(crate) fn text_reads_file_details(s: &str) -> bool {
        [
            "filesize",
            "filemoddate",
            "filedump",
            "mdfivesum",
            "file_size:",
            "file_timestamp:",
            "file_hex_dump:",
            "file_mdfive_hash:",
            r"\directlua",
        ]
        .iter()
        .any(|key| s.contains(key))
    }
    // Fast image replacement is meaningful only for a single, already
    // included file. Never infer a binding just from the size of a PNG.
    pub fn replaced_picture(&self, previous: &Self) -> Option<&Path> {
        if self.assets == previous.assets
            || self.texts != previous.texts
            || !self.assets.keys().eq(previous.assets.keys())
        {
            return None;
        }
        let mut changed = self
            .assets
            .iter()
            .filter(|(name, stamp)| previous.assets.get(*name) != Some(*stamp));
        let (path, _) = changed.next()?;
        if changed.next().is_some()
            || !["png", "jpg", "jpeg"].iter().any(|ext| {
                path.extension()
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(ext))
            })
        {
            return None;
        }
        if self.reads_file_details() {
            return None;
        }
        let file = format!("{{{}}}", path.to_str()?.replace('\\', "/"));
        self.texts
            .iter()
            .filter(|(p, _)| is_tex(p))
            .any(|(_, s)| {
                s.lines().any(|line| {
                    let source = line.split('%').next().unwrap_or_default();
                    // A frame or a clipping command can wrap the graphic.
                    // The recorder and the output still have to identify it.
                    source.split(r"\includegraphics").skip(1).any(|rest| {
                        let args = rest.strip_prefix('*').unwrap_or(rest).trim_start();
                        let value = if args.starts_with('[') {
                            let Some((_, tail)) = args.split_once(']') else {
                                return false;
                            };
                            tail.trim_start()
                        } else {
                            args
                        };
                        value.starts_with(&file)
                    })
                })
            })
            .then_some(path.as_path())
    }
    // Only the last successfully built project has a provisional cover.
    // Keep a digest outside the source mirror, never a second copy of its text.
    pub(crate) fn proof_state(
        &self,
        driver: &str,
        pdf: &Path,
        index: &Path,
        shared: Option<[u8; 32]>,
    ) -> Result<sha2::Sha256> {
        use sha2::{Digest, Sha256};
        let mut key = Sha256::new();
        // Old cached PDFs may precede the final update to their cross-references.
        key.update(b"checked-aux-v4");
        // An updated engine choice can change the cover for identical sources.
        serde_json::to_writer(&mut key, &(driver, &self.texts, &self.assets))?;
        key.update(shared.context("TeX 依赖记录")?);
        key.update(fingerprint(pdf)?);
        key.update(fingerprint(index)?);
        Ok(key)
    }

    // Both text maps are ordered. Compare each pair once, with the caller
    // deciding which changes in content its proof can tolerate.
    fn matching_files(&self, other: &Self, same: impl Fn(&Path, &str, &str) -> bool) -> bool {
        self.assets == other.assets
            && self.texts.len() == other.texts.len()
            && self
                .texts
                .iter()
                .zip(&other.texts)
                .all(|((p, a), (q, b))| p == q && same(p, a, b))
    }

    // A background preview can still finish after the editor has saved
    // its own draft. No other source or project asset may have changed.
    pub(crate) fn matches_edit(&self, other: &Self, file: &Path, draft: &str) -> bool {
        self.dirs == other.dirs
            && self.matching_files(other, |p, a, b| {
                a == b || (p == file && is_tex(p) && b == draft)
            })
    }

    // An edit to a sibling manuscript does not invalidate a Typst proof unless
    // the compiler actually read that file (including dynamic imports).
    pub(crate) fn matches_typst(&self, other: &Self, sources: &[PathBuf]) -> bool {
        self.dirs == other.dirs
            && self.matching_files(other, |p, a, b| {
                a == b || (targets::manuscript(p) && !sources.iter().any(|source| source == p))
            })
    }

    pub fn same_dependencies(&self, other: &Self) -> bool {
        self.matching_files(other, |p, a, b| is_tex(p) || a == b)
    }
    pub fn read(root: &Path, main: &Path) -> Result<Self> {
        Self::scan(root, main, false)
    }

    fn scan(root: &Path, main: &Path, export: bool) -> Result<Self> {
        let mut inputs = Self {
            dirs: Vec::new(),
            texts: BTreeMap::new(),
            assets: BTreeMap::new(),
        };
        let output = main.with_extension("pdf");
        let mut typst_files = Vec::new();
        for item in WalkDir::new(root).into_iter().filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir()
                    && matches!(
                        e.file_name().to_str(),
                        Some(
                            ".git"
                                | ".hg"
                                | ".svn"
                                | "node_modules"
                                | "target"
                                | ".lowerleaf"
                                | ".folio"
                        )
                    ))
        }) {
            let item = item?;
            if item.depth() > 0 && item.file_type().is_dir() {
                inputs.dirs.push(item.path().strip_prefix(root)?.into());
            }
            if !item.file_type().is_file() {
                continue;
            }
            let path = item.path().strip_prefix(root)?;
            if files::is_output(path, &output) {
                continue;
            }
            if path == Path::new(draft::ARXIV) {
                if let Some(data) = draft::manifest(root) {
                    inputs.texts.insert(path.into(), data);
                }
                continue;
            }
            let kind = files::Kind::in_project(path, main);
            // A pinned TeX proof must not remove the open Typst data buffer.
            // Keep these extra inputs out of TeX-only projects.
            if is_tex(main) && matches!(kind, files::Kind::Text | files::Kind::Other) {
                let other = files::Kind::in_project(path, Path::new(""));
                if other != kind {
                    typst_files.push((path.to_owned(), other));
                }
            }
            if kind == files::Kind::Source {
                match files::read_source(item.path()) {
                    Ok(text) => {
                        inputs.texts.insert(path.into(), text);
                        continue;
                    }
                    Err(err) if path == main => {
                        return Err(err)
                            .with_context(|| format!("请使用 UTF-8 编码保存 {}", path.display()));
                    }
                    Err(_) => {}
                }
            }
            if kind == files::Kind::Source
                || kind.is_input()
                || (export && kind == files::Kind::Artwork)
            {
                inputs.assets.insert(
                    path.into(),
                    AssetStamp::read(item.path(), &item.metadata()?),
                );
            }
        }
        if inputs.texts.keys().any(|p| is_typst(p)) {
            for (path, kind) in typst_files {
                let file = root.join(&path);
                if kind == files::Kind::Source
                    && let Ok(text) = files::read_source(&file)
                {
                    inputs.texts.insert(path, text);
                } else {
                    inputs
                        .assets
                        .insert(path, AssetStamp::read(&file, &file.metadata()?));
                }
            }
        }
        inputs.dirs.sort();
        ensure!(
            main.as_os_str().is_empty() || inputs.texts.contains_key(main),
            "主文件已移走或删除"
        );
        Ok(inputs)
    }

    // Text edits use exact content. Report same-size replacements of binary assets.
    pub fn mirror(&self, root: &Path, dest: &Path, old: Option<&Inputs>) -> Result<bool> {
        self.mirror_while(
            root,
            dest,
            old,
            || true,
            |_, src, dst| Self::copy_asset(src, dst),
        )
    }

    pub(crate) fn copy_asset(source: &Path, target: &Path) -> Result<()> {
        fs::copy(source, target)?;
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            // The private copy must remain writable even for a read-only input.
            fs::set_permissions(target, fs::Permissions::from_mode(0o600))?;
        }
        #[cfg(windows)]
        {
            // A read-only attachment must still be replaceable in our private mirror.
            let mut perms = fs::metadata(target)?.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                fs::set_permissions(target, perms)?;
            }
        }
        Ok(())
    }

    pub(crate) fn mirror_while(
        &self,
        root: &Path,
        dest: &Path,
        old: Option<&Inputs>,
        current: impl Fn() -> bool,
        mut asset: impl FnMut(&Path, &Path, &Path) -> Result<()>,
    ) -> Result<bool> {
        let mut replaced = false;
        if let Some(old) = old {
            for path in old.texts.keys().chain(old.assets.keys()) {
                if !self.texts.contains_key(path)
                    && !self.assets.contains_key(path)
                    && dest.join(path).is_file()
                {
                    fs::remove_file(dest.join(path))?;
                }
            }
            // A source file can replace a directory. Only prune empty folders
            // from the previous mirror, starting with the deepest children.
            if old.dirs != self.dirs {
                for path in old.dirs.iter().rev() {
                    if self.dirs.binary_search(path).is_err() {
                        let _ = fs::remove_dir(dest.join(path));
                    }
                }
            }
        }
        for (path, text) in &self.texts {
            ensure!(current(), "superseded");
            let previous = old.and_then(|s| s.texts.get(path));
            if previous == Some(text) {
                continue;
            }
            let target = dest.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::write(&target, text)?;
        }
        for (path, stamp) in &self.assets {
            ensure!(current(), "superseded");
            let previous = old.and_then(|s| s.assets.get(path));
            if previous != Some(stamp) {
                let target = dest.join(path);
                let source = root.join(path);
                // A reopened mirror has its own change time. Compare content only
                // on ambiguous changes, never hash every image on each poll.
                if previous.is_some_and(|p| p.len == stamp.len) && target.is_file() {
                    if fingerprint(&source)? == fingerprint(&target)? {
                        continue;
                    }
                    replaced = true;
                }
                fs::create_dir_all(target.parent().unwrap())?;
                asset(path, &source, &target)?;
            }
        }
        Ok(replaced)
    }
}

#[test]
#[cfg(target_os = "linux")]
fn read_only_figures_can_be_updated_in_the_mirror() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir()?;
    let mirror = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    fs::write(root.path().join(main), "Text")?;
    let figure = root.path().join("图.png");
    fs::write(&figure, "old")?;
    fs::set_permissions(&figure, fs::Permissions::from_mode(0o444))?;
    let old = Inputs::read(root.path(), main)?;
    old.mirror(root.path(), mirror.path(), None)?;
    assert!(figure.metadata()?.permissions().readonly());
    fs::remove_file(&figure)?;
    fs::write(&figure, "updated")?;
    Inputs::read(root.path(), main)?.mirror(root.path(), mirror.path(), Some(&old))?;
    assert_eq!(fs::read(mirror.path().join("图.png"))?, b"updated");
    Ok(())
}

#[test]
fn mirror_follows_a_folder_replaced_by_a_source_file() -> Result<()> {
    let project = tempfile::tempdir()?;
    let mirror = tempfile::tempdir()?;
    let root = project.path();
    let main = Path::new("main.tex");
    fs::write(root.join(main), "Text")?;
    fs::create_dir_all(root.join("notes.tex/sub"))?;
    fs::write(root.join("notes.tex/sub/n.tex"), "First")?;
    let old = Inputs::read(root, main)?;
    old.mirror(root, mirror.path(), None)?;
    fs::rename(root.join("notes.tex"), root.join("notes"))?;
    fs::write(root.join("notes.tex"), "Second")?;
    let current = Inputs::read(root, main)?;
    current.mirror(root, mirror.path(), Some(&old))?;
    assert_eq!(
        fs::read_to_string(mirror.path().join("notes.tex"))?,
        "Second"
    );
    assert_eq!(
        fs::read_to_string(mirror.path().join("notes/sub/n.tex"))?,
        "First"
    );
    Ok(())
}

#[test]
#[cfg(windows)]
fn output_pdf_with_different_case_is_never_an_input() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let main = Path::new("Paper.tex");
    fs::write(root.join(main), "Text")?;
    let before = Inputs::read(root, main)?;
    fs::write(root.join("paper.PDF"), "Export")?;
    let after = Inputs::read(root, main)?;
    assert!(after == before);
    Ok(())
}

#[test]
fn long_graphics_options_and_incomplete_commands() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let main = Path::new("main.tex");
    let source = format!(
        "\\includegraphics[unfinished\n\\includegraphics[alt={{{}}}]{{fig.1}}",
        "实验图像".repeat(2048)
    );
    fs::write(dir.path().join(main), source)?;
    fs::write(dir.path().join("fig.1.png"), [])?;
    let project = Inputs::read(dir.path(), main)?;
    assert_eq!(
        project.graphic_names().collect::<Vec<_>>(),
        [Path::new("fig.1.png")]
    );
    Ok(())
}

pub fn save(path: &Path, previous: &str, next: &str) -> Result<()> {
    let permissions = fs::metadata(path)?.permissions();
    // A writable directory permits renaming over a read-only source on Linux.
    #[cfg(target_os = "linux")]
    ensure!(
        !permissions.readonly() && rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok(),
        crate::i18n::Text::ReadOnlySource.get()
    );
    let mut temp = NamedTempFile::new_in(path.parent().context("缺少工程目录")?)?;
    temp.write_all(next.as_bytes())?;
    temp.as_file().sync_all()?;
    fs::set_permissions(temp.path(), permissions)?;
    ensure!(
        fs::read(path)? == previous.as_bytes(),
        "磁盘内容已改变，已保留你的草稿"
    );
    #[cfg(windows)]
    {
        crate::platform::windows::replace(path, temp, previous)
    }
    #[cfg(not(windows))]
    {
        temp.persist(path)?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
#[test]
fn saving_in_a_writable_directory_respects_source_permissions() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("章节.tex");
    fs::write(&path, "before")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444))?;
    assert!(save(&path, "before", "after").is_err());
    assert_eq!(fs::read_to_string(&path)?, "before");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    save(&path, "before", "after")?;
    assert_eq!(fs::read_to_string(&path)?, "after");
    assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o640);
    Ok(())
}
