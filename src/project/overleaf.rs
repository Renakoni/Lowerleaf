//! Each download is a new draft. The only link to the server is the project ID.
//! Sign-in and the project list belong to the browser.
use super::files;
#[cfg(windows)]
use super::{Inputs, draft::Draft};
use crate::i18n::Text;
use anyhow::{Context, Result, ensure};
#[cfg(windows)]
use std::io::{self, Read};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[cfg(windows)]
pub const DASHBOARD: &str = "https://www.overleaf.com/project";
pub(super) const MARKER: &str = "overleaf-id";

pub fn valid_id(id: &str) -> bool {
    id.len() == 24 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

pub fn origin(root: &Path) -> Result<Option<String>> {
    let path = root.join(".lowerleaf").join(MARKER);
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(
        path.canonicalize()? == path && path.metadata()?.len() == 24,
        Text::InvalidOrigin.get()
    );
    let id = fs::read_to_string(path)?;
    ensure!(valid_id(&id), Text::InvalidOrigin.get());
    Ok(Some(id))
}

pub fn remember(root: &Path, id: &str) -> Result<()> {
    ensure!(valid_id(id), Text::InvalidOrigin.get());
    let dir = root.join(".lowerleaf");
    fs::create_dir_all(&dir)?;
    ensure!(dir.canonicalize()? == dir, Text::InvalidOrigin.get());
    let mut temp = NamedTempFile::new_in(&dir)?;
    temp.write_all(id.as_bytes())?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dir.join(MARKER))?;
    Ok(())
}

pub(super) fn check_size(zip: &mut zip::ZipArchive<fs::File>) -> Result<()> {
    ensure!(zip.len() <= 50_000, Text::ArchiveLimit.get());
    // Streamed downloads may use data descriptors. The central directory
    // still records the uncompressed size of each member.
    let mut remaining = 2_u64 << 30;
    for i in 0..zip.len() {
        remaining = remaining
            .checked_sub(zip.by_index_raw(i)?.size())
            .context(Text::ArchiveLimit.get())?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn download(path: &Path, id: &str, name: &str) -> Result<Draft> {
    ensure!(valid_id(id), Text::InvalidOrigin.get());
    let mut draft = Draft::read_archive(path, true)?;
    ensure!(
        draft.entry != draft.root
            || walkdir::WalkDir::new(&draft.root)
                .into_iter()
                .flatten()
                .any(|e| super::targets::manuscript(e.path())),
        Text::NoManuscript.get()
    );
    draft.project_name = Some(folder_name(name));
    remember(&draft.root, id)?;
    Ok(draft)
}

pub fn folder_name(name: &str) -> String {
    let name = name
        .trim()
        .trim_end_matches('.')
        .chars()
        .take(100)
        .map(|c| {
            if c.is_control() || r#"\/:*?"<>|"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect::<String>();
    if files::valid_name(name.trim()) {
        name.trim().to_owned()
    } else {
        "Overleaf".into()
    }
}

pub fn available_folder(parent: &Path, name: &str) -> Result<PathBuf> {
    ensure!(
        files::valid_name(name) && !name.contains(['/', '\\']),
        Text::InvalidProjectName.get()
    );
    let mut candidate = parent.join(name);
    for i in 1.. {
        if !candidate.try_exists()? {
            break;
        }
        candidate = parent.join(format!("{name} ({i})"));
    }
    Ok(candidate)
}

#[cfg(windows)]
pub struct Upload {
    pub id: Option<String>,
    pub title: String,
    pub files: Vec<PathBuf>,
    pub stage: tempfile::TempDir,
}

// Overleaf accepts one ZIP for new projects and a selection of files for
// existing ones. Never include lowerleaf settings, comments or build products.
#[cfg(windows)]
pub fn prepare(root: &Path, main: &Path, title: String) -> Result<Upload> {
    let id = origin(root)?;
    let inputs = Inputs::scan(root, main, true)?;
    let extras = files::extra(root, main, &inputs)?;
    let companions = extras.iter().filter(|p| {
        matches!(
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase()
                .as_str(),
            "makefile" | "latexmkrc" | "readme" | "license" | "copying"
        )
    });
    let mut files = Vec::new();
    let stage = tempfile::tempdir()?;
    let mut total = 0;
    let mut archive = if id.is_none() {
        Some(zip::ZipWriter::new(fs::File::create_new(
            stage.path().join("source.zip"),
        )?))
    } else {
        None
    };
    const LIMIT: u64 = 50 * 1024 * 1024;
    for rel in inputs.paths().chain(companions) {
        if rel
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
        {
            continue;
        }
        let path = root.join(rel);
        ensure!(
            path.canonicalize()? == path && path.is_file(),
            Text::FilesChanged.get()
        );
        let name = rel
            .to_str()
            .context(Text::InvalidProjectName.get())?
            .replace('\\', "/");
        let src = fs::File::open(path)?;
        let size = src.metadata()?.len();
        let mut src = src.take(size.saturating_add(1));
        let written = if let Some(zip) = &mut archive {
            ensure!(size <= LIMIT, Text::UploadLimit.get());
            zip.start_file(&name, zip::write::SimpleFileOptions::default())?;
            if let Some(writer) = zip.get_ref() {
                ensure!(writer.metadata()?.len() <= LIMIT, Text::UploadLimit.get());
            }
            io::copy(&mut src, zip)?
        } else {
            ensure!(
                files.len() < 180 && size <= LIMIT - total,
                Text::UploadLimit.get()
            );
            total += size;
            let target = stage.path().join(rel);
            fs::create_dir_all(target.parent().unwrap())?;
            io::copy(&mut src, &mut fs::File::create_new(target)?)?
        };
        ensure!(written == size, Text::FilesChanged.get());
        files.push(rel.clone());
    }
    ensure!(
        files.iter().any(|file| super::targets::manuscript(file)),
        Text::NoManuscript.get()
    );
    if let Some(zip) = archive {
        ensure!(
            zip.finish()?.metadata()?.len() <= LIMIT,
            Text::UploadLimit.get()
        );
    }
    Ok(Upload {
        id,
        title,
        files,
        stage,
    })
}
