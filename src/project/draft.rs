use crate::i18n::Text;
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
    Typst,
}

impl Template {
    pub fn source(self) -> std::borrow::Cow<'static, str> {
        let source = match self {
            Self::Typst => Text::TypstSource.get(),
            Self::Blank => include_str!("blank.tex"),
        };
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if self == Self::Blank {
            // Use ctex's native fonts even on TeX Live without Fandol.
            return source.replace(",fontset=fandol", "").into();
        }
        #[cfg(target_os = "linux")]
        if let Some(font) = crate::platform::linux::chinese_font() {
            let name = serde_json::to_string(&font.family).unwrap();
            return source.replace(r#""Microsoft YaHei""#, &name).into();
        }
        #[cfg(target_os = "macos")]
        if self == Self::Typst {
            static FAMILY: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
            let family = FAMILY.get_or_init(|| {
                if crate::platform::mac_font::ping_fang().is_some() {
                    "PingFang SC"
                } else {
                    "Heiti SC"
                }
            });
            return source.replace("Microsoft YaHei", family).into();
        }
        source.into()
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
        let entry = root.join(if template == Template::Typst {
            "main.typ"
        } else {
            "main.tex"
        });
        fs::write(&entry, template.source().as_bytes())?;
        Ok(Self {
            _storage: storage,
            root,
            entry,
            project_name: None,
            blank: template == Template::Blank,
        })
    }

    pub fn from_archive(path: &Path) -> Result<Self> {
        Self::read_archive(path, false)
    }

    pub(super) fn from_template(source: &Path, main: &Path, title: &str) -> Result<Self> {
        let storage = tempfile::tempdir()?;
        let root = storage.path().canonicalize()?;
        copy_tree(source, &root, true)?;
        let entry = root.join(main).canonicalize()?;
        ensure!(
            entry.starts_with(&root) && entry.is_file(),
            Text::NoManuscript.get()
        );
        Ok(Self {
            _storage: storage,
            root,
            entry,
            project_name: Some(super::overleaf::folder_name(title)),
            blank: false,
        })
    }

    pub(super) fn read_archive(path: &Path, overleaf: bool) -> Result<Self> {
        let storage = tempfile::tempdir()?;
        unpack(path, storage.path(), overleaf)?;
        let mut root = storage.path().canonicalize()?;
        // Template repositories may wrap their contents. Overleaf paths are
        // already relative to the project root, even for a single subfolder.
        if !overleaf {
            loop {
                let entries = fs::read_dir(&root)?.collect::<io::Result<Vec<_>>>()?;
                if entries.len() == 1 && entries[0].file_type()?.is_dir() {
                    root = entries[0].path();
                } else {
                    break;
                }
            }
        }
        let entry = choose_main(&root)?;
        Ok(Self {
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
        })
    }

    pub fn save_project(&self, to: &Path) -> Result<PathBuf> {
        ensure!(!to.exists(), "请选择新的文件夹名称，已有文件夹会保留");
        let parent = to.parent().context("缺少目标目录")?.canonicalize()?;
        ensure!(
            !parent.starts_with(&self.root),
            "请选择模板工作区以外的位置"
        );
        let staging = tempfile::tempdir_in(parent)?;
        copy_tree(&self.root, staging.path(), false)?;
        fs::rename(staging.path(), to).context("无法保存模板工程")?;
        Ok(to.join(self.entry.strip_prefix(&self.root)?))
    }
}

pub(super) fn copy_tree(root: &Path, dest: &Path, template: bool) -> Result<()> {
    for entry in WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            !template
                || ![".lowerleaf", ".git"].iter().any(|name| {
                    e.file_name()
                        .eq_ignore_ascii_case(std::ffi::OsStr::new(name))
                })
        })
    {
        let entry = entry?;
        let path = dest.join(entry.path().strip_prefix(root)?);
        if entry.file_type().is_dir() {
            fs::create_dir(&path)?;
        } else if entry.file_type().is_file() {
            fs::copy(entry.path(), path)?;
        }
    }
    Ok(())
}

pub fn export_project(root: &Path, main: &Path, target: &Path, archive: bool) -> Result<()> {
    use zip::write::SimpleFileOptions;
    let parent = target.parent().context("缺少目标目录")?.canonicalize()?;
    if archive {
        ensure!(
            target
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("zip")),
            "请选择 .zip 文件"
        );
    } else {
        ensure!(
            !target.exists() && !parent.starts_with(root),
            "请选择工程外尚不存在的文件夹"
        );
    }
    let entries = crate::project::Inputs::scan(root, main, true)?;
    let files: Vec<_> = entries.paths().cloned().collect();
    let mut metadata = Vec::new();
    for reviews in [
        PathBuf::from(".lowerleaf/reviews.json"),
        PathBuf::from(crate::project::revisions::FILE),
    ] {
        if root.join(&reviews).is_file() {
            ensure!(
                root.join(&reviews).canonicalize()?.starts_with(root),
                "批注位于工程外"
            );
            let data = fs::read(root.join(&reviews))?;
            metadata.push((reviews, Some(data)));
        } else {
            metadata.push((reviews, None));
        }
    }
    let unchanged = || -> Result<()> {
        ensure!(
            crate::project::Inputs::scan(root, main, true)? == entries,
            "工程在导出期间已更新，请重试"
        );
        for (file, data) in &metadata {
            let now = match fs::read(root.join(file)) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            ensure!(&now == data, "审阅意见在导出期间已更新，请重试");
        }
        Ok(())
    };
    let identity = match project_id(root) {
        Ok(id) => id,
        Err(err)
            if err
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::PermissionDenied) =>
        {
            uuid::Uuid::new_v4().to_string()
        }
        Err(err) => return Err(err),
    };
    let main_text = main.to_string_lossy().replace('\\', "/");
    let meta = ".lowerleaf/main";
    if archive {
        let mut tmp = NamedTempFile::new_in(parent)?;
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let options = |size: u64| opts.large_file(size >= u64::from(u32::MAX));
        let mut zip = zip::ZipWriter::new(&mut tmp);
        for p in &entries.dirs {
            zip.add_directory(format!("{}/", p.to_string_lossy().replace('\\', "/")), opts)?;
        }
        for p in files {
            let name = p.to_string_lossy().replace('\\', "/");
            if let Some(text) = entries.texts.get(&p) {
                zip.start_file(name, options(text.len() as u64))?;
                zip.write_all(text.as_bytes())?;
            } else {
                let mut input = fs::File::open(root.join(p))?;
                zip.start_file(name, options(input.metadata()?.len()))?;
                io::copy(&mut input, &mut zip)?;
            }
        }
        for (p, data) in &metadata {
            if let Some(data) = data {
                zip.start_file(
                    p.to_string_lossy().replace('\\', "/"),
                    options(data.len() as u64),
                )?;
                zip.write_all(data)?;
            }
        }
        zip.start_file(".lowerleaf/project-id", opts)?;
        zip.write_all(identity.as_bytes())?;
        zip.start_file(meta, opts)?;
        zip.write_all(main_text.as_bytes())?;
        zip.finish()?;
        unchanged()?;
        tmp.persist(target)?;
    } else {
        let stage = tempfile::tempdir_in(parent)?;
        for p in &entries.dirs {
            fs::create_dir_all(stage.path().join(p))?;
        }
        fs::create_dir_all(stage.path().join(".lowerleaf"))?;
        for p in files {
            if let Some(text) = entries.texts.get(&p) {
                fs::write(stage.path().join(p), text)?;
            } else {
                fs::copy(root.join(&p), stage.path().join(p))?;
            }
        }
        for (p, data) in &metadata {
            if let Some(data) = data {
                fs::write(stage.path().join(p), data)?;
            }
        }
        fs::write(
            stage.path().join(".lowerleaf/project-id"),
            identity.as_bytes(),
        )?;
        fs::write(stage.path().join(meta), main_text.as_bytes())?;
        unchanged()?;
        fs::rename(stage.path(), target)?;
    }
    Ok(())
}
pub fn project_id(root: &Path) -> Result<String> {
    let dir = root.join(".lowerleaf");
    fs::create_dir_all(&dir)?;
    ensure!(dir.canonicalize()?.starts_with(root), "工程标识位于工程外");
    let path = dir.join("project-id");
    if !path.try_exists()? {
        let mut tmp = NamedTempFile::new_in(&dir)?;
        tmp.write_all(uuid::Uuid::new_v4().to_string().as_bytes())?;
        tmp.as_file().sync_all()?;
        if let Err(err) = tmp.persist_noclobber(&path)
            && err.error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(err.into());
        }
    }
    ensure!(path.canonicalize()?.starts_with(root), "工程标识位于工程外");
    Ok(uuid::Uuid::parse_str(fs::read_to_string(path)?.trim())?.to_string())
}
pub(crate) const ARXIV: &str = "00README.json";

pub(crate) fn manifest(root: &Path) -> Option<String> {
    let path = root.join(ARXIV);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    fs::read_to_string(path).ok().filter(|s| !s.contains('\0'))
}

// Only a single top-level manuscript can identify the active program.
// Filenames in the submission metadata are matched against known files.
pub(crate) fn submission(text: &str) -> Option<(PathBuf, String)> {
    #[derive(serde::Deserialize)]
    struct Source {
        filename: PathBuf,
        usage: Option<String>,
    }
    #[derive(serde::Deserialize)]
    struct Process {
        compiler: serde_json::Value,
    }
    #[derive(serde::Deserialize)]
    struct Submission {
        spec_version: Option<u32>,
        process: Process,
        sources: Vec<Source>,
    }
    let data: Submission = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    if data.spec_version.is_some_and(|n| n != 1) {
        return None;
    }
    let compiler = data.process.compiler;
    let program = match compiler.as_str() {
        Some(command) => command,
        None if compiler["lang"] == "latex"
            && compiler["output"] == "pdf"
            && compiler["postp"] == "none" =>
        {
            match compiler["engine"].as_str()? {
                "etex" => "pdflatex",
                "xetex" => "xelatex",
                _ => return None,
            }
        }
        None => return None,
    };
    let mut roots = data
        .sources
        .into_iter()
        .filter(|s| match s.usage.as_deref() {
            Some(usage) => usage == "toplevel",
            None => super::is_tex(&s.filename),
        });
    let file = roots.next()?.filename;
    (roots.next().is_none()
        && super::is_tex(&file)
        && file.components().all(|c| matches!(c, Component::Normal(_))))
    .then(|| (file, program.to_owned()))
}

// Package authors put the library in [package] and the author manuscript
// under [template]. Only accept an entry discovered by the project walk.
fn template_entry(source: &str) -> Option<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        template: Entry,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        path: PathBuf,
        entrypoint: PathBuf,
    }
    let entry = toml::from_str::<Manifest>(source).ok()?.template;
    let path = entry.path.join(entry.entrypoint);
    Some(path.strip_prefix(".").unwrap_or(&path).to_owned())
}

pub fn choose_main(root: &Path) -> Result<PathBuf> {
    let local = super::compile_prefs::CompilePrefs::load(root);
    let default = fs::read_to_string(root.join(".lowerleaf/main"))
        .ok()
        .map(|s| PathBuf::from(s.trim()));
    for rel in local.last.iter().chain(default.iter()) {
        if rel.components().all(|c| matches!(c, Component::Normal(_)))
            && (super::is_tex(rel) || super::is_typst(rel))
            && let Ok(p) = root.join(rel).canonicalize()
            && p.starts_with(root)
            && p.is_file()
        {
            return Ok(p);
        }
    }
    let inputs = super::Inputs::read(root, Path::new(""))?;
    let allowed = |path: &Path| super::targets::manuscript(path) && inputs.texts.contains_key(path);
    if let Some((entry, _)) = inputs
        .texts
        .get(Path::new(ARXIV))
        .and_then(|s| submission(s))
        && allowed(&entry)
    {
        return Ok(root.join(entry));
    }
    if let Some(path) = inputs
        .texts
        .get(Path::new("typst.toml"))
        .and_then(|s| template_entry(s))
        && allowed(&path)
    {
        return Ok(root.join(path));
    }
    // A directory with only modules or assets opens in browse mode.
    let catalog = super::targets::Catalog::read(&inputs);
    Ok(catalog
        .recommended()
        .map_or_else(|| root.to_owned(), |p| root.join(p)))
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

// Some publisher templates have an ASCII document with legacy punctuation
// or Chinese instructions in comments. Restrict conversion to the disposable
// ZIP copy, never an open project, and require byte-for-byte reversibility.
fn utf8_comments(data: &[u8]) -> Option<String> {
    if std::str::from_utf8(data).is_ok() {
        return None;
    }
    let last = data.iter().rposition(|b| !b.is_ascii())?;
    let head = String::from_utf8_lossy(&data[..=last]);
    if [
        r"\catcode",
        r"\verb",
        r"\lstinline",
        r"\begin{Verbatim",
        r"\begin{lstlisting",
        r"\begin{minted",
        r"\begin{filecontents",
        r"\begin{verbatim",
        "^^",
    ]
    .iter()
    .any(|s| head.contains(s))
    {
        return None;
    }
    for line in data
        .split(|b| *b == b'\n' || *b == b'\r')
        .filter(|s| !s.is_ascii())
    {
        let comment = line.iter().position(|b| *b == b'%')?;
        let code = &line[..comment];
        if !code.is_ascii() || code.ends_with(b"\\") {
            return None;
        }
    }
    let quotes = data
        .iter()
        .copied()
        .filter(|b| !b.is_ascii())
        .collect::<Vec<_>>();
    let encoding = if quotes
        .chunks(2)
        .all(|pair| matches!(pair, [0x91, 0x92] | [0x93, 0x94]))
    {
        encoding_rs::WINDOWS_1252
    } else if data.split(u8::is_ascii).all(|run| {
        run.chunks(2)
            .all(|pair| matches!(pair, [0xa1..=0xa9 | 0xb0..=0xf7, 0xa1..=0xfe]))
    }) {
        encoding_rs::GBK
    } else {
        return None;
    };
    let text = encoding.decode_without_bom_handling_and_without_replacement(data)?;
    if encoding == encoding_rs::GBK && !text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
    {
        return None;
    }
    let (back, _, loss) = encoding.encode(&text);
    if loss || back.as_ref() != data {
        return None;
    }
    Some(text.into_owned())
}

fn unpack(path: &Path, root: &Path, overleaf: bool) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path)?).context("无法读取 ZIP 模板")?;
    if overleaf {
        super::overleaf::check_size(&mut archive)?;
    }
    let mut available = crate::platform::free_space(root);
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let relative = entry.enclosed_name().context("ZIP 中含有不安全的路径")?;
        // A plain ZIP never establishes authority to update a web project,
        // even when a user zipped a previously linked folder by hand.
        if relative
            .file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(super::overleaf::MARKER)))
            && relative
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|s| s.eq_ignore_ascii_case(std::ffi::OsStr::new(".lowerleaf")))
        {
            continue;
        }
        if relative.components().any(|c| {
            c.as_os_str()
                .eq_ignore_ascii_case(std::ffi::OsStr::new(".git"))
                || c.as_os_str() == "__MACOSX"
                || overleaf
                    && c.as_os_str()
                        .eq_ignore_ascii_case(std::ffi::OsStr::new(".lowerleaf"))
        }) {
            continue;
        }
        for c in relative.components() {
            let Component::Normal(name) = c else {
                bail!("无效的模板文件名")
            };
            ensure!(
                name.to_str().is_some_and(super::files::valid_name),
                "模板文件名无法安全保存"
            );
        }
        ensure!(!entry.is_symlink(), "模板中含有符号链接");
        let target = root.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(target)?;
            continue;
        }
        let expected = entry.size();
        if let Some(space) = &mut available {
            *space = space
                .checked_sub(expected)
                .context("无法解压工程，临时目录可用空间不足")?;
        }
        fs::create_dir_all(target.parent().context("缺少文件夹")?)?;
        let mut out = fs::File::create_new(&target)?;
        // Check the member against its own ZIP record while streaming it.
        let written = io::copy(&mut entry.take(expected.saturating_add(1)), &mut out)?;
        ensure!(written == expected, "ZIP 中的文件长度与目录记录不符");
        drop(out);
        // Keep the original encoding of files that may be saved back to Overleaf.
        if !overleaf
            && crate::project::is_tex(&target)
            && let Some(text) = utf8_comments(&fs::read(&target)?)
        {
            fs::write(&target, text)?;
        }
    }
    Ok(())
}
