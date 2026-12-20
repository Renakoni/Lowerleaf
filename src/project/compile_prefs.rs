//! Per-machine choices. No editor preferences are written into a submission.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
pub struct CompilePrefs {
    pub last: Option<PathBuf>,
    pub manual: BTreeSet<PathBuf>,
}
impl CompilePrefs {
    fn path(root: &Path) -> Option<PathBuf> {
        let folder = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))?;
        let key = Sha256::digest(root.as_os_str().as_encoded_bytes());
        Some(
            folder
                .join("Lowerleaf/compilation")
                .join(format!("{key:x}.json")),
        )
    }
    pub fn load(root: &Path) -> Self {
        Self::path(root)
            .and_then(|p| fs::read(p).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(&self, root: &Path) -> anyhow::Result<()> {
        let Some(path) = Self::path(root) else {
            return Ok(());
        };
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.persist(path)?;
        Ok(())
    }
}
