//! Each library entry is an immutable project snapshot. Edits and any
//! Overleaf link belong to the new draft, never to the stored files.
use super::{
    Inputs,
    draft::{self, Draft},
    overleaf, targets,
};
use crate::{i18n::Text, platform};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub key: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub main: PathBuf,
}

fn library() -> Result<PathBuf> {
    Ok(platform::config_dir()
        .context(Text::SettingsFolderMissing.get())?
        .join("Templates"))
}

fn directory(key: &str) -> Result<PathBuf> {
    ensure!(
        ["local-", "overleaf-", "typst-"]
            .iter()
            .any(|s| key.starts_with(s))
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
        Text::InvalidProjectName.get()
    );
    Ok(library()?.join(key))
}

fn read(dir: &Path) -> Result<Entry> {
    let item: Entry = serde_json::from_slice(&fs::read(dir.join("template.json"))?)?;
    ensure!(
        dir == directory(&item.key)?
            && targets::manuscript(&item.main)
            && item
                .main
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
            && dir.join("files").join(&item.main).is_file(),
        Text::NoManuscript.get()
    );
    Ok(item)
}

pub(crate) fn list() -> Result<Vec<Entry>> {
    let base = library()?;
    if !base.try_exists()? {
        return Ok(Vec::new());
    }
    let mut rows = Vec::new();
    for dir in fs::read_dir(base)? {
        let dir = dir?;
        if dir.file_type()?.is_dir()
            && let Ok(entry) = read(&dir.path())
        {
            rows.push(entry);
        }
    }
    rows.sort_by_cached_key(|entry| entry.title.to_lowercase());
    Ok(rows)
}

pub(crate) fn open(key: &str, origin: Option<&str>) -> Result<Draft> {
    let dir = directory(key)?;
    let entry = read(&dir)?;
    let draft = Draft::from_template(&dir.join("files"), &entry.main, &entry.title)?;
    if let Some(id) = origin {
        ensure!(key.starts_with("overleaf-"), Text::InvalidOrigin.get());
        overleaf::remember(&draft.root, id)?;
    }
    Ok(draft)
}

impl Entry {
    pub fn local(title: String, main: PathBuf) -> Self {
        Self {
            key: format!("local-{}", uuid::Uuid::new_v4()),
            title,
            main,
            ..Default::default()
        }
    }

    pub fn stored(&self) -> bool {
        directory(&self.key).and_then(|dir| read(&dir)).is_ok()
    }

    pub fn folder(&self) -> Result<PathBuf> {
        directory(&self.key)
    }

    pub fn remove(&self) -> Result<()> {
        let dir = self.folder()?;
        read(&dir)?;
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    pub fn save(
        &self,
        root: &Path,
        cover: Option<&Path>,
        edit: Option<(PathBuf, String)>,
    ) -> Result<()> {
        let dir = self.folder()?;
        let parent = dir.parent().unwrap();
        fs::create_dir_all(parent)?;
        let stage = tempfile::tempdir_in(parent)?;
        let files = stage.path().join("files");
        fs::create_dir(&files)?;
        ensure!(
            targets::manuscript(&self.main)
                && self
                    .main
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))),
            Text::NoManuscript.get()
        );
        if self.key.starts_with("local-") {
            let mut inputs = Inputs::scan(root, &self.main, true)?;
            // Snapshot the current buffer without forcing a save to the source project.
            if let Some((file, text)) = edit {
                *inputs
                    .texts
                    .get_mut(&file)
                    .context(Text::NoManuscript.get())? = text;
            }
            inputs.mirror(root, &files, None)?;
        } else {
            // Preserve all files supplied by the publisher, including licenses.
            draft::copy_tree(root, &files, true)?;
        }
        ensure!(files.join(&self.main).is_file(), Text::NoManuscript.get());
        if let Some(src) = cover {
            let _ = fs::copy(src, stage.path().join("cover.png"));
        }
        fs::write(
            stage.path().join("template.json"),
            serde_json::to_vec(self)?,
        )?;
        fs::rename(stage.path(), &dir)?;
        Ok(())
    }

    pub fn import(path: &Path) -> Result<Self> {
        let draft = Draft::from_archive(path)?;
        let main = draft.entry.strip_prefix(&draft.root)?.to_owned();
        let entry = Self::local(draft.project_name.unwrap_or_default(), main);
        entry.save(&draft.root, None, None)?;
        Ok(entry)
    }

    #[cfg(windows)]
    pub fn save_overleaf(
        &mut self,
        zip: &Path,
        main: &str,
        engine: &str,
        cover: &Path,
    ) -> Result<()> {
        let draft = Draft::read_archive(zip, true)?;
        let main = draft
            .root
            .join(main)
            .canonicalize()
            .ok()
            .filter(|p| p.starts_with(&draft.root) && p.is_file() && super::is_tex(p))
            .unwrap_or(draft.entry);
        self.main = main.strip_prefix(&draft.root)?.to_path_buf();
        ensure!(super::is_tex(&main), Text::NoManuscript.get());
        // Overleaf keeps the compiler in project settings, outside the ZIP.
        if matches!(engine, "pdflatex" | "xelatex" | "lualatex")
            && let Ok(text) = fs::read_to_string(&main)
            && crate::typeset::directive(&text).is_none()
        {
            fs::write(
                &main,
                format!(
                    "% !TeX program = {engine}\n{}",
                    text.trim_start_matches('\u{feff}')
                ),
            )?;
        }
        self.save(&draft.root, Some(cover), None)
    }
}
