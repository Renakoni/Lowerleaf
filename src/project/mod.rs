pub mod draft;
pub mod git;
pub mod revisions;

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
            change: crate::platform::windows::change_time(_path),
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
    matches!(
        path.extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "tex"
            | "ltx"
            | "eps_tex"
            | "pdf_tex"
            | "bib"
            | "bst"
            | "cls"
            | "sty"
            | "clo"
            | "cfg"
            | "def"
            | "fd"
            | "ldf"
            | "bbx"
            | "cbx"
            | "lbx"
            | "lua"
            | "csv"
            | "dat"
            | "tikz"
            | "pgf"
            | "txt"
            | "bbl"
            | "md"
            | "ist"
            | "glsdefs"
            | "asy"
    )
}
pub fn asset(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "pdf"
            | "eps"
            | "svg"
            | "otf"
            | "ttf"
            | "ttc"
            | "tfm"
            | "pfb"
            | "map"
            | "webp"
            | "gif"
    )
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
                    // Bound rescanning if an optional argument never closes.
                    let tail = &tail[..tail.floor_char_boundary(4096)];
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
    pub(crate) fn proof_key(&self, driver: &str, pdf: &Path, index: &Path) -> Result<[u8; 32]> {
        use sha2::{Digest, Sha256};
        let mut key = Sha256::new();
        // Old cached PDFs may precede the final update to their cross-references.
        key.update(b"checked-aux-v1");
        // An updated engine choice can change the cover for identical sources.
        serde_json::to_writer(&mut key, &(driver, &self.texts, &self.assets))?;
        key.update(fingerprint(pdf)?);
        key.update(fingerprint(index)?);
        Ok(key.finalize().into())
    }

    // A background preview can still finish after the editor has saved
    // its own draft. No other source or project asset may have changed.
    pub(crate) fn matches_edit(&self, other: &Self, file: &Path, draft: &str) -> bool {
        self.dirs == other.dirs
            && self.same_dependencies(other)
            && other
                .texts
                .iter()
                .all(|(p, v)| self.texts.get(p) == Some(v) || (p == file && v == draft))
    }

    pub fn same_dependencies(&self, other: &Self) -> bool {
        self.assets == other.assets
            && self.texts.keys().eq(other.texts.keys())
            && self
                .texts
                .iter()
                .filter(|(p, _)| !is_tex(p))
                .all(|(p, v)| other.texts.get(p) == Some(v))
    }
    pub fn read(root: &Path, main: &Path) -> Result<Self> {
        let mut inputs = Self {
            dirs: Vec::new(),
            texts: BTreeMap::new(),
            assets: BTreeMap::new(),
        };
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
            if path == main.with_extension("pdf") {
                continue;
            }
            if path == Path::new(draft::ARXIV) {
                if let Some(data) = draft::manifest(root) {
                    inputs.texts.insert(path.into(), data);
                }
                continue;
            }
            if editable(path) {
                match fs::read_to_string(item.path()) {
                    Ok(text) => {
                        inputs.texts.insert(path.into(), text);
                        continue;
                    }
                    Err(err) if is_tex(path) => {
                        return Err(err)
                            .with_context(|| format!("请使用 UTF-8 编码保存 {}", path.display()));
                    }
                    Err(_) => {}
                }
            }
            if editable(path) || asset(path) {
                inputs.assets.insert(
                    path.into(),
                    AssetStamp::read(item.path(), &item.metadata()?),
                );
            }
        }
        inputs.dirs.sort();
        ensure!(inputs.texts.contains_key(main), "主文件已移走或删除");
        Ok(inputs)
    }

    // Return true when latexmk's timestamp and size check could miss a replacement.
    pub fn mirror(&self, root: &Path, dest: &Path, old: Option<&Inputs>) -> Result<bool> {
        let mut force = false;
        if let Some(old) = old {
            for path in old.texts.keys().chain(old.assets.keys()) {
                if !self.texts.contains_key(path)
                    && !self.assets.contains_key(path)
                    && dest.join(path).is_file()
                {
                    fs::remove_file(dest.join(path))?;
                }
            }
        }
        for (path, text) in &self.texts {
            let previous = old.and_then(|s| s.texts.get(path));
            if previous == Some(text) {
                continue;
            }
            let target = dest.join(path);
            fs::create_dir_all(target.parent().unwrap())?;
            // Some Perl builds report only whole seconds even on NTFS.
            let second = || {
                target
                    .metadata()
                    .ok()?
                    .modified()
                    .ok()?
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .ok()
                    .map(|t| t.as_secs())
            };
            let ambiguous = previous.is_some_and(|s| s.len() == text.len());
            let before = ambiguous.then(second).flatten();
            fs::write(&target, text)?;
            if ambiguous {
                force |= before.is_none() || second().is_none_or(|s| Some(s) == before);
            }
        }
        for (path, stamp) in &self.assets {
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
                    force = true;
                }
                fs::create_dir_all(target.parent().unwrap())?;
                fs::copy(source, &target)?;
                #[cfg(windows)]
                {
                    // A read-only attachment must still be replaceable in our private mirror.
                    let mut perms = fs::metadata(&target)?.permissions();
                    if perms.readonly() {
                        perms.set_readonly(false);
                        fs::set_permissions(target, perms)?;
                    }
                }
            }
        }
        Ok(force)
    }
}

pub fn save(path: &Path, previous: &str, next: &str) -> Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().context("缺少工程目录")?)?;
    temp.write_all(next.as_bytes())?;
    temp.as_file().sync_all()?;
    fs::set_permissions(temp.path(), fs::metadata(path)?.permissions())?;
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
