use crate::protocol::Input;
use std::{
    any::Any,
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use typst::{
    Library, LibraryExt, World,
    diag::{FileError, FileResult},
    foundations::{Bytes, Datetime, Duration},
    syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot},
    text::{Font, FontBook},
    utils::LazyHash,
};
use typst_kit::{
    datetime::Time,
    downloader::{Downloader, SystemDownloader},
    files::{FileLoader, FileStore, FsRoot, SystemFiles},
    fonts::{self, FontStore},
    packages::{FsPackages, SystemPackages, UniversePackages},
};

#[derive(Default)]
struct Network {
    allowed: AtomicBool,
    missing: AtomicBool,
}

impl Downloader for Network {
    fn stream(&self, key: &dyn Any, url: &str) -> io::Result<(Option<usize>, Box<dyn io::Read>)> {
        if !self.allowed.load(Ordering::Relaxed) {
            self.missing.store(true, Ordering::Relaxed);
            return Err(io::Error::other(format!(
                "本地没有该 Typst 包，需下载 {url}"
            )));
        }
        SystemDownloader::new("Lowerleaf/Typst").stream(key, url)
    }
}

pub fn file_id(path: &Path) -> FileId {
    let path = path.to_string_lossy().replace('\\', "/");
    RootedPath::new(VirtualRoot::Project, VirtualPath::new(path).unwrap()).intern()
}

struct Files {
    root: PathBuf,
    disk: SystemFiles,
    inputs: HashMap<FileId, Option<Bytes>>,
    imports: HashMap<FileId, Bytes>,
}

impl FileLoader for Files {
    fn load(&self, id: FileId) -> FileResult<Bytes> {
        if matches!(id.root(), VirtualRoot::Project) {
            let rel = Path::new(id.vpath().get_without_slash());
            match self.inputs.get(&id) {
                Some(Some(bytes)) => return Ok(bytes.clone()),
                Some(None) => {}
                None => return Err(FileError::NotFound(rel.to_owned())),
            }
            let path = self.disk.resolve(id)?;
            if !path.canonicalize().is_ok_and(|p| p.starts_with(&self.root)) {
                return Err(FileError::AccessDenied);
            }
        } else if let Some(bytes) = self.imports.get(&id) {
            return Ok(bytes.clone());
        }
        self.disk.load(id)
    }
}

pub struct Project {
    entry: FileId,
    library: LazyHash<Library>,
    fonts: FontStore,
    font_files: Option<Vec<(PathBuf, u64, Option<std::time::SystemTime>)>>,
    files: FileStore<Files>,
    time: Time,
    network: Arc<Network>,
}

// Initializing a template and compiling it must resolve the same package,
// including when the user has configured custom package directories.
pub fn packages(downloader: impl Downloader) -> SystemPackages {
    SystemPackages::from_parts(
        std::env::var_os("TYPST_PACKAGE_PATH")
            .map(FsPackages::new)
            .or_else(FsPackages::system_data),
        std::env::var_os("TYPST_PACKAGE_CACHE_PATH")
            .map(FsPackages::new)
            .or_else(FsPackages::system_cache),
        UniversePackages::new(downloader),
    )
}

impl Project {
    pub fn new(root: PathBuf, entry: &Path) -> Self {
        let network = Arc::new(Network::default());
        let disk = SystemFiles::new(FsRoot::new(root.clone()), packages(network.clone()));
        Self {
            entry: file_id(entry),
            library: LazyHash::new(Library::default()),
            fonts: FontStore::new(),
            font_files: None,
            files: FileStore::new(Files {
                root,
                disk,
                inputs: HashMap::new(),
                imports: HashMap::new(),
            }),
            time: Time::system(),
            network,
        }
    }
    fn packages(&mut self) -> Vec<FileId> {
        self.files
            .dependencies()
            .1
            .filter(|id| matches!(id.root(), VirtualRoot::Package(_)))
            .collect()
    }

    // Reuse just the package files read by the previous layout. Project
    // sources and assets always go through the current snapshot.
    pub fn reset(&mut self, files: Vec<(PathBuf, Input)>, download: bool, draft: bool) {
        self.network.allowed.store(download, Ordering::Relaxed);
        self.network.missing.store(false, Ordering::Relaxed);
        self.time.reset();
        self.files.loader_mut().imports.clear();
        if draft {
            for id in self.packages() {
                if let Ok(bytes) = self.files.file(id) {
                    self.files.loader_mut().imports.insert(id, bytes);
                }
            }
        }
        self.files.reset();
        let loader = self.files.loader_mut();
        let font_files: Vec<_> = files
            .iter()
            .filter(|(p, _)| {
                p.extension().is_some_and(|ext| {
                    matches!(
                        ext.to_string_lossy().to_ascii_lowercase().as_str(),
                        "ttf" | "otf" | "ttc"
                    )
                })
            })
            .filter_map(|(rel, _)| {
                let path = loader.root.join(rel);
                let meta = path.metadata().ok()?;
                Some((path, meta.len(), meta.modified().ok()))
            })
            .collect();
        if self.font_files.as_ref() != Some(&font_files) {
            self.fonts = FontStore::new();
            for (path, _, _) in &font_files {
                if path
                    .canonicalize()
                    .is_ok_and(|p| p.starts_with(&loader.root))
                    && let Ok(data) = std::fs::read(path)
                {
                    for font in Font::iter(Bytes::new(data)) {
                        let info = font.info().clone();
                        self.fonts.push((font, info));
                    }
                }
            }
            self.font_files = Some(font_files);
            if let Some(paths) = std::env::var_os("TYPST_FONT_PATHS") {
                for path in std::env::split_paths(&paths) {
                    self.fonts.extend(fonts::scan(&path));
                }
            }
            self.fonts.extend(fonts::system());
            #[cfg(target_os = "macos")]
            if self
                .fonts
                .book()
                .select_family("pingfang sc")
                .next()
                .is_none()
                && let Some((bytes, index)) = crate::mac_font::ping_fang()
                && let Some(font) = Font::new(Bytes::new(bytes), index)
            {
                let info = font.info().clone();
                self.fonts.push((font, info));
            }
            self.fonts.extend(fonts::embedded());
        }
        let mut previous = std::mem::take(&mut loader.inputs);
        for (path, input) in files {
            let id = file_id(&path);
            let data = match input {
                Input::Asset => None,
                Input::Text(text) => Some(Bytes::new(text.into_bytes())),
                Input::Unchanged => previous.remove(&id).unwrap(),
            };
            loader.inputs.insert(id, data);
        }
    }

    // Do not publish dependencies or missing-package flags from a speculative pass.
    pub fn restart(&mut self, reload_packages: bool) {
        if reload_packages {
            self.files.loader_mut().imports.clear();
        }
        self.files.reset();
        self.network.missing.store(false, Ordering::Relaxed);
    }

    // A local package may have changed in place since the last good layout.
    pub fn refresh_packages(&mut self) -> bool {
        let changed = self
            .packages()
            .into_iter()
            .any(|id| self.files.file(id).ok() != self.files.loader().disk.load(id).ok());
        if changed {
            self.restart(true);
        }
        changed
    }

    pub fn sources(&mut self) -> Vec<PathBuf> {
        self.files
            .dependencies()
            .1
            .filter(|id| matches!(id.root(), VirtualRoot::Project))
            .map(|id| PathBuf::from(id.vpath().get_without_slash()))
            .collect()
    }

    pub fn missing(&self) -> bool {
        self.network.missing.load(Ordering::Relaxed)
    }
}

impl World for Project {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }
    fn font(&self, i: usize) -> Option<Font> {
        self.fonts.font(i)
    }
    fn main(&self) -> FileId {
        self.entry
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        self.files.source(id)
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files.file(id)
    }
    fn today(&self, offset: Option<Duration>) -> Option<Datetime> {
        self.time.today(offset)
    }
}
impl typst_ide::IdeWorld for Project {
    fn upcast(&self) -> &dyn World {
        self
    }
}
