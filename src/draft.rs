use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::{NamedTempFile, TempDir};
use walkdir::WalkDir;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Blank,
    Article,
    Notes,
}

impl Template {
    pub fn source(self) -> &'static str {
        match self {
            Self::Blank => include_str!("../templates/blank.tex"),
            Self::Article => include_str!("../templates/article.tex"),
            Self::Notes => include_str!("../templates/notes.tex"),
        }
    }
}

// The compiler can use a real directory before the author has named their document.
pub struct Draft {
    _storage: TempDir,
    pub root: PathBuf,
    pub entry: PathBuf,
    pub project_name: Option<String>,
    pub blank: bool,
}

impl Draft {
    pub fn new(template: Template) -> Result<Self> {
        let storage = tempfile::tempdir()?;
        let root = storage.path().canonicalize()?;
        let entry = root.join("main.tex");
        fs::write(&entry, template.source())?;
        Ok(Self {
            _storage: storage,
            root,
            entry,
            project_name: None,
            blank: template == Template::Blank,
        })
    }

    pub fn from_archive(path: &Path) -> Result<Option<Self>> {
        let storage = tempfile::tempdir()?;
        unpack(path, storage.path())?;
        let mut root = storage.path().canonicalize()?;
        // Repositories and downloaded templates often wrap the entire project in a folder.
        loop {
            let entries = fs::read_dir(&root)?.collect::<io::Result<Vec<_>>>()?;
            if entries.len() == 1 && entries[0].file_type()?.is_dir() {
                root = entries[0].path();
            } else {
                break;
            }
        }
        let mut mains = Vec::new();
        for entry in WalkDir::new(&root) {
            let entry = entry?;
            let p = entry.path();
            if entry.file_type().is_file()
                && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tex"))
                && fs::read_to_string(p).is_ok_and(|s| {
                    s.lines()
                        .any(|l| l.trim_start().starts_with("\\documentclass"))
                })
            {
                mains.push(p.to_owned());
            }
        }
        let conventional = root.join("main.tex");
        let entry = if mains.contains(&conventional) {
            conventional
        } else if mains.len() == 1 {
            mains.remove(0)
        } else {
            ensure!(
                !mains.is_empty(),
                "模板中没有找到带有 \\documentclass 的 UTF-8 主文件"
            );
            let Some(p) = rfd::FileDialog::new()
                .set_title("选择模板的主文件")
                .set_directory(&root)
                .add_filter("LaTeX", &["tex"])
                .pick_file()
            else {
                return Ok(None);
            };
            let p = p.canonicalize()?;
            ensure!(mains.contains(&p), "请选择此模板内的主文件");
            p
        };
        Ok(Some(Self {
            _storage: storage,
            root,
            entry,
            project_name: Some(
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            ),
            blank: false,
        }))
    }

    pub fn save_project(&self, to: &Path) -> Result<PathBuf> {
        ensure!(!to.exists(), "请选择新的文件夹名称，已有文件夹会保留");
        let parent = to.parent().context("缺少目标目录")?.canonicalize()?;
        ensure!(
            !parent.starts_with(&self.root),
            "请选择模板工作区以外的位置"
        );
        let staging = tempfile::tempdir_in(parent)?;
        for e in WalkDir::new(&self.root).min_depth(1) {
            let e = e?;
            let dest = staging.path().join(e.path().strip_prefix(&self.root)?);
            if e.file_type().is_dir() {
                fs::create_dir(&dest)?;
            } else if e.file_type().is_file() {
                fs::copy(e.path(), dest)?;
            }
        }
        fs::rename(staging.path(), to).context("无法保存模板工程")?;
        Ok(to.join(self.entry.strip_prefix(&self.root)?))
    }
}

pub fn write_source(path: &Path, source: &str) -> Result<()> {
    if path.exists() {
        let previous = fs::read_to_string(path).context("已有文件不是可覆盖的 UTF-8 源稿")?;
        return crate::project::save(path, &previous, source);
    }
    let mut temp = NamedTempFile::new_in(path.parent().context("缺少保存目录")?)?;
    temp.write_all(source.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path).context("无法保存源稿")?;
    Ok(())
}

fn unpack(path: &Path, root: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path)?).context("无法读取 ZIP 模板")?;
    ensure!(archive.len() <= 10_000, "模板文件数超过 10000");
    let mut remaining = 256_u64 << 20;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let relative = entry.enclosed_name().context("ZIP 中含有不安全的路径")?;
        if relative
            .components()
            .any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "__MACOSX")))
        {
            continue;
        }
        for c in relative.components() {
            let Component::Normal(name) = c else {
                bail!("无效的模板文件名")
            };
            let name = name.to_string_lossy();
            let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
            ensure!(
                !name.contains(':')
                    && !name.ends_with(['.', ' '])
                    && !matches!(
                        stem.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                    )
                    && !((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4),
                "模板文件名无法安全保存"
            );
        }
        ensure!(!entry.is_symlink(), "模板中含有符号链接");
        let target = root.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        ensure!(entry.size() <= remaining, "模板解压后超过 256 MiB");
        fs::create_dir_all(target.parent().context("缺少文件夹")?)?;
        let mut out = fs::File::create_new(&target)?;
        let size = io::copy(&mut (&mut entry).take(remaining + 1), &mut out)?;
        remaining = remaining
            .checked_sub(size)
            .context("模板解压后超过 256 MiB")?;
    }
    Ok(())
}
