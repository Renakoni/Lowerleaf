pub mod draft;
pub mod git;
pub mod revisions;

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;

#[derive(Clone, PartialEq, Eq)]
pub struct Inputs {
    pub dirs: Vec<PathBuf>,
    pub texts: BTreeMap<PathBuf, String>,
    assets: BTreeMap<PathBuf, (u64, Option<SystemTime>)>,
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
            | "bib"
            | "bst"
            | "cls"
            | "sty"
            | "clo"
            | "cfg"
            | "def"
            | "fd"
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
        "png" | "jpg" | "jpeg" | "pdf" | "eps" | "svg" | "otf" | "ttf" | "ttc" | "webp" | "gif"
    )
}
impl Inputs {
    pub fn paths(&self) -> impl Iterator<Item = &PathBuf> {
        self.texts.keys().chain(self.assets.keys())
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
                let m = item.metadata()?;
                inputs
                    .assets
                    .insert(path.into(), (m.len(), m.modified().ok()));
            }
        }
        inputs.dirs.sort();
        ensure!(inputs.texts.contains_key(main), "主文件已移走或删除");
        Ok(inputs)
    }

    pub fn mirror(&self, root: &Path, dest: &Path, old: Option<&Inputs>) -> Result<()> {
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
            if old.and_then(|s| s.texts.get(path)) != Some(text) {
                let target = dest.join(path);
                fs::create_dir_all(target.parent().unwrap())?;
                fs::write(target, text)?;
            }
        }
        for (path, stamp) in &self.assets {
            if old.and_then(|s| s.assets.get(path)) != Some(stamp) {
                let target = dest.join(path);
                fs::create_dir_all(target.parent().unwrap())?;
                fs::copy(root.join(path), &target)?;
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
        Ok(())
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
