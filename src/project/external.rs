//! One accepted set of source texts for all visible proofs. Only an editor
//! write or an explicit reload advances it. Never hold the lock during a scan.
use super::Inputs;
use anyhow::Result;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub(crate) struct External(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    texts: BTreeMap<PathBuf, String>,
    initialized: bool,
    generation: u64,
    pending: Option<PathBuf>,
}

impl External {
    pub fn pending(&self) -> bool {
        self.0.lock().unwrap().pending.is_some()
    }

    pub fn file(&self) -> Option<PathBuf> {
        self.0.lock().unwrap().pending.clone()
    }

    pub fn notice(&self, file: &Path) {
        self.0
            .lock()
            .unwrap()
            .pending
            .get_or_insert_with(|| file.to_owned());
    }

    pub fn adopt(&self, texts: BTreeMap<PathBuf, String>) {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        state.texts = texts;
        state.initialized = true;
        state.pending = None;
    }

    pub fn local(&self, path: &Path, text: &str) {
        let mut state = self.0.lock().unwrap();
        state.generation += 1;
        state.texts.insert(path.into(), text.into());
        if state.pending.as_deref() == Some(path) {
            state.pending = None;
        }
    }

    pub fn save(&self, root: &Path, path: &Path, previous: &str, text: &str) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        super::save(&root.join(path), previous, text)?;
        state.generation += 1;
        state.texts.insert(path.into(), text.into());
        Ok(())
    }

    // The watch notification can arrive after the user switches tabs.
    pub fn accepted(&self, root: &Path, file: &Path) -> Result<String> {
        if let Some(text) = self.0.lock().unwrap().texts.get(file) {
            return Ok(text.clone());
        }
        Ok(std::fs::read_to_string(root.join(file))?)
    }

    pub fn read(&self, root: &Path, main: &Path, notify: impl FnOnce()) -> Result<Option<Inputs>> {
        let generation = {
            let state = self.0.lock().unwrap();
            if state.pending.is_some() {
                return Ok(None);
            }
            state.generation
        };
        let result = Inputs::read(root, main);
        let mut state = self.0.lock().unwrap();
        if state.generation != generation || state.pending.is_some() {
            return Ok(None);
        }
        let file = match result {
            Err(_) if state.texts.contains_key(main) && !root.join(main).is_file() => {
                main.to_owned()
            }
            Err(err) => return Err(err),
            Ok(inputs) => {
                if state.initialized && state.texts == inputs.texts {
                    return Ok(Some(inputs));
                }
                let change = state
                    .texts
                    .iter()
                    .find(|(path, text)| inputs.texts.get(*path) != Some(*text))
                    .map(|(path, _)| path)
                    .or_else(|| {
                        inputs
                            .texts
                            .keys()
                            .find(|p| state.initialized && !state.texts.contains_key(*p))
                    });
                let Some(file) = change else {
                    state.texts.clone_from(&inputs.texts);
                    state.initialized = true;
                    return Ok(Some(inputs));
                };
                file.clone()
            }
        };
        // An external writer can truncate, replace and restore a file in
        // a single save. Recheck just that file, without holding the editor
        // lock or delaying image refreshes and local builds.
        drop(state);
        std::thread::sleep(std::time::Duration::from_millis(75));
        let latest = super::files::read_source(&root.join(&file)).ok();
        let mut state = self.0.lock().unwrap();
        if state.generation == generation
            && state.pending.is_none()
            && latest.as_ref() != state.texts.get(&file)
        {
            state.pending = Some(file);
            drop(state);
            notify();
        }
        Ok(None)
    }
}
