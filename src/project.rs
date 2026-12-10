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
    pub texts: BTreeMap<PathBuf, String>,
    assets: BTreeMap<PathBuf, (u64, Option<SystemTime>)>,
}

impl Inputs {
    pub fn same_dependencies(&self, other: &Self) -> bool {
        self.assets == other.assets && self.texts.keys().eq(other.texts.keys())
    }
    pub fn read(root: &Path, main: &Path) -> Result<Self> {
        let mut inputs = Self {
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
            if !item.file_type().is_file() {
                continue;
            }
            let path = item.path().strip_prefix(root)?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if path == main.with_extension("pdf") {
                continue;
            }
            if matches!(ext.as_str(), "tex" | "ltx") {
                let text = fs::read_to_string(item.path())
                    .with_context(|| format!("请使用 UTF-8 编码保存 {}", path.display()))?;
                inputs.texts.insert(path.into(), text);
            } else if matches!(
                ext.as_str(),
                "bib"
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
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "pdf"
                    | "eps"
                    | "svg"
                    | "lua"
                    | "otf"
                    | "ttf"
                    | "ttc"
                    | "csv"
                    | "dat"
                    | "tikz"
                    | "pgf"
                    | "txt"
                    | "bbl"
            ) {
                let m = item.metadata()?;
                inputs
                    .assets
                    .insert(path.into(), (m.len(), m.modified().ok()));
            }
        }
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
                fs::copy(root.join(path), target)?;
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
        crate::windows::replace(path, temp, previous)
    }
    #[cfg(not(windows))]
    {
        temp.persist(path)?;
        Ok(())
    }
}

pub const ARTICLE: &str = include_str!("../templates/article.tex");
pub const CHINESE: &str = include_str!("../templates/chinese.tex");
