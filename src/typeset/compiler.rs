use super::{Edition, process::check_progress};
use crate::{platform::command, project::Inputs};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
use tempfile::{TempDir, tempdir};

pub fn engine(source: &str) -> &'static str {
    for line in source.trim_start_matches('\u{feff}').lines().take(12) {
        let line = line.trim().to_ascii_lowercase();
        if let Some((key, value)) = line.split_once('=') {
            let key = key.replace([' ', '\t'], "");
            if matches!(
                key.as_str(),
                "%!texprogram" | "%!ts-program" | "%!texengine"
            ) {
                return match value.trim() {
                    "xelatex" => "-xelatex",
                    "pdflatex" => "-pdf",
                    _ => "-lualatex",
                };
            }
        }
    }
    "-lualatex"
}

pub struct Compiler {
    _scratch: Option<TempDir>,
    _lease: Option<fs::File>,
    mirror: PathBuf,
    output: PathBuf,
    previous: Option<Arc<Inputs>>,
}

impl Compiler {
    pub fn new() -> Result<Self> {
        let scratch = tempdir()?;
        let mirror = scratch.path().join("source");
        let output = mirror.join(".lowerleaf");
        fs::create_dir(&mirror)?;
        fs::create_dir(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: None,
            _scratch: Some(scratch),
            _lease: None,
        })
    }
    // Keep one ordinary project warm across launches. latexmk owns its dependency
    // database; it still checks the mirrored sources, figures and bibliography.
    // An overlapping window or temporary manuscript gets its own workspace.
    pub(super) fn last_project(root: &Path, main: &Path) -> Result<Self> {
        ensure!(
            !root.starts_with(std::env::temp_dir().canonicalize()?),
            "临时工程"
        );
        let local = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("XDG_CACHE_HOME"))
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache")))
            .context("找不到本地缓存目录")?;
        let cache = local.join("Lowerleaf/tex-work-v1");
        fs::create_dir_all(&cache)?;
        let cache = cache.canonicalize()?;
        ensure!(
            !cache.starts_with(root) && !root.starts_with(&cache),
            "工程与缓存目录重叠"
        );
        let lease = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(cache.join("lock"))?;
        lease.try_lock()?;
        let identity = serde_json::to_vec(&(root, main))?;
        let owner = cache.join("project.json");
        let mirror = cache.join("source");
        let output = mirror.join(".lowerleaf");
        let same = fs::read(&owner).ok().as_ref() == Some(&identity);
        let mut previous = same.then(|| Inputs::read(&mirror, main).ok()).flatten();
        if previous.is_none() || cache.join("building").exists() {
            previous = None;
            if mirror.exists() {
                ensure!(
                    mirror.canonicalize()?.parent() == Some(cache.as_path()),
                    "缓存目录位置已改变"
                );
                fs::remove_dir_all(&mirror)?;
            }
            fs::write(owner, identity)?;
        }
        fs::create_dir_all(&output)?;
        Ok(Self {
            mirror: mirror.canonicalize()?,
            output,
            previous: previous.map(Arc::new),
            _scratch: None,
            _lease: Some(lease),
        })
    }
    pub fn compile(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
    ) -> Result<Edition> {
        self.compile_with_preview(root, main, inputs, stop, None)
    }
    pub(super) fn compile_with_preview(
        &mut self,
        root: &Path,
        main: &Path,
        inputs: Arc<Inputs>,
        stop: &AtomicBool,
        mut preview: Option<&dyn Fn(eframe::egui::ColorImage)>,
    ) -> Result<Edition> {
        let building = self
            ._lease
            .as_ref()
            .map(|_| self.mirror.with_file_name("building"));
        if let Some(path) = &building {
            fs::write(path, [])?;
        }
        inputs
            .mirror(root, &self.mirror, self.previous.as_deref())
            .context("无法准备排版工作目录")?;
        // Added files can shadow system packages or change \IfFileExists branches
        // that were absent from the previous recorder file.
        let changed_paths = self
            .previous
            .as_ref()
            .is_some_and(|old| !old.paths().eq(inputs.paths()));
        self.previous = Some(inputs.clone());
        let stem = main.file_stem().context("无主文件名")?;
        let artifact = |ext: &str| {
            let mut name = stem.to_os_string();
            name.push(".");
            name.push(ext);
            self.output.join(name)
        };
        let mut cmd = command("latexmk");
        cmd.current_dir(&self.mirror).arg("-norc");
        if changed_paths {
            cmd.arg("-g");
        }
        let preview_dir = preview
            .filter(|_| !artifact("pdf").exists())
            .and_then(|_| tempdir().ok());
        if let Some(dir) = &preview_dir {
            let rc = dir.path().join("cover.latexmkrc");
            if fs::write(&rc, include_bytes!("first_page.latexmkrc")).is_ok() {
                cmd.arg("-r")
                    .arg(rc)
                    .env("LOWERLEAF_PASS_PDF", artifact("pdf"))
                    .env("LOWERLEAF_COVER", dir.path().join("cover"));
            }
        }
        cmd.args([
            engine(&inputs.texts[main]),
            "-synctex=1",
            "-file-line-error",
            "-interaction=nonstopmode",
            "-halt-on-error",
            "-no-shell-escape",
        ])
        .arg("-outdir=.lowerleaf")
        .arg(Path::new(".").join(main));
        let cover = preview_dir.as_ref().map(|d| d.path().join("cover.png"));
        check_progress(cmd, stop, 120, || {
            if preview.is_some()
                && let Some(path) = &cover
                && path.is_file()
                && let Some(send) = preview.take()
                && let Ok(image) = image::open(path)
            {
                let image = image.into_rgba8();
                send(eframe::egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    &image,
                ));
            }
        })
        .context("TeX 排版未完成")?;
        let edition = Edition::read(
            &artifact("pdf"),
            &artifact("synctex.gz"),
            &self.mirror,
            inputs,
            stop,
        )?;
        if let Some(path) = building {
            fs::remove_file(path)?;
        }
        Ok(edition)
    }
}
