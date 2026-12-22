use crate::app::preferences::Preferences;
use anyhow::Result;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

const MAX_RECENT: usize = 10;

fn read(path: &Path) -> Result<Vec<PathBuf>> {
    match fs::read(path) {
        Ok(data) => {
            // Only canonical paths go into this file. A damaged entry must
            // never reach a native menu as a string with an embedded NUL.
            let mut paths: Vec<PathBuf> = serde_json::from_slice(&data)?;
            paths.retain(|p| p.is_absolute() && !p.as_os_str().as_encoded_bytes().contains(&0));
            paths.truncate(MAX_RECENT);
            Ok(paths)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn load() -> Vec<PathBuf> {
    Preferences::path()
        .and_then(|p| read(&p.with_file_name("recent.json")))
        .unwrap_or_default()
}

// Separate windows share the list; merge under a lock before replacing it.
pub fn update(opened: Option<&Path>) -> Result<Vec<PathBuf>> {
    let path = Preferences::path()?.with_file_name("recent.json");
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("recent.lock"))?;
    lock.lock()?;
    let mut entries = Vec::new();
    if let Some(opened) = opened {
        let opened = opened.canonicalize()?;
        entries = read(&path)?;
        entries.retain(|p| p != &opened);
        entries.insert(0, opened);
        entries.truncate(MAX_RECENT);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(&entries)?)?;
    tmp.persist(path)?;
    Ok(entries)
}
