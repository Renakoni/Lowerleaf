//! Windows TeX Live startup. All changes are scoped to a child process.
use crate::platform::command;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{OnceLock, atomic::AtomicBool},
};

struct Paths {
    fonts: String,
    dist: Option<PathBuf>,
    kpsewhich: PathBuf,
}

fn paths() -> Option<&'static Paths> {
    static PATHS: OnceLock<Option<Paths>> = OnceLock::new();
    PATHS
        .get_or_init(|| {
            let defaults = ["TEXMF", "TEXMFDBS", "TEXMFSCRIPTS", "TEXMFCNF", "TEXMFDIST"]
                .iter()
                .all(|key| env::var_os(key).is_none());
            let mut lookup = command("kpsewhich");
            // Expanding installation variables does not require a file search.
            if defaults {
                lookup.env("TEXMFDBS", "$SELFAUTOLOC");
            }
            lookup.arg("-expand-var=$SELFAUTOLOC|$TEXMFDIST|$XE_FONTCONFIG_PATH|$XE_FC_CACHEDIR|$FONTCONFIG_FILE");
            let info = super::process::capture(lookup, Stdio::null(), &AtomicBool::new(false), 10).ok()?;
            let (bin, rest) = std::str::from_utf8(&info).ok()?.trim_end().split_once('|')?;
            let (dist, fonts) = rest.split_once('|')?;
            let dist = Path::new(dist);
            Some(Paths {
                fonts: fonts.into(),
                dist: (defaults && Path::new(bin).ends_with("bin/windows") && dist.is_absolute()).then(|| dist.to_owned()),
                kpsewhich: Path::new(bin).join("kpsewhich.exe"),
            })
        })
        .as_ref()
}

fn script_directory(bin: &Path, script: &str, name: &str, relative: &str) -> Option<PathBuf> {
    let exe = env::split_paths(&env::var_os("PATH")?)
        .map(|p| p.join(name))
        .find(|p| p.is_file())?;
    let root = bin.parent()?.parent()?;
    let installed = root.join("texmf-dist/scripts").join(relative);
    if !bin.is_absolute()
        || !bin.ends_with("bin/windows")
        || exe.canonicalize().ok()? != bin.join(name).canonicalize().ok()?
        || fs::read(exe).ok()? != fs::read(bin.join("runscript.exe")).ok()?
        || installed.canonicalize().ok()? != Path::new(script).canonicalize().ok()?
    {
        return None;
    }
    Some(installed.parent()?.into())
}

// xdvipdfmx starts rungs once per EPS. Check the distribution's own
// resolution once, then restrict only that launcher's script search.
fn rungs_directory() -> Option<PathBuf> {
    paths()?.dist.as_ref()?;
    for key in ["TEXMF", "TEXMFDBS", "TEXMFSCRIPTS", "TEXMFCNF", "TEXMFDIST"] {
        if env::var_os(format!("{key}.rungs")).is_some()
            || env::var_os(format!("{key}_rungs")).is_some()
        {
            return None;
        }
    }
    let mut lookup = lookup();
    lookup.env("TEXMF", "$TEXMFDIST").args([
        "-progname=rungs",
        "-format=texmfscripts",
        "-expand-var=$SELFAUTOLOC",
        "rungs.lua",
    ]);
    let info = super::process::capture(lookup, Stdio::null(), &AtomicBool::new(false), 10).ok()?;
    let mut lines = std::str::from_utf8(&info).ok()?.lines();
    script_directory(
        Path::new(lines.next()?),
        lines.next()?,
        "rungs.exe",
        "texlive/rungs.lua",
    )
}

fn xetex() -> Option<&'static (String, PathBuf)> {
    static ENGINE: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            matching_engine("llxetex.exe", "xelatex.exe", "XeTeX ", "LOWERLEAF_XELATEX")
        })
        .as_ref()
}

fn luahbtex() -> Option<&'static (String, PathBuf)> {
    static ENGINE: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            matching_engine(
                "llluahbtex.exe",
                "lualatex.exe",
                "This is LuaHBTeX, Version ",
                "LOWERLEAF_LUALATEX",
            )
        })
        .as_ref()
}

fn xdvipdfmx() -> Option<&'static (String, PathBuf)> {
    static ENGINE: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            matching_engine(
                "llxdvipdfmx.exe",
                "xdvipdfmx.exe",
                "This is xdvipdfmx Version ",
                "LOWERLEAF_XDVIPDFMX",
            )
        })
        .as_ref()
}

fn preview(engine: Option<&(String, PathBuf)>, installed: &str, variable: &str) -> Command {
    let mut cmd = if let Some((program, native)) = engine {
        let mut cmd = command(program);
        cmd.env(variable, native);
        cmd
    } else {
        command(installed)
    };
    font_cache(&mut cmd);
    cmd
}

pub(super) fn can_pause_chapter(driver: &str) -> bool {
    match driver {
        "-pdf" => pdftex().is_some_and(|t| t.has_session()),
        "-xelatex" => xetex().is_some(),
        "-lualatex" => luahbtex().is_some(),
        _ => false,
    }
}

pub(super) fn preview_command(program: &str) -> Command {
    if program == "pdflatex"
        && let Some(engine) = pdftex()
    {
        return engine.preview(false);
    }
    if program == "xelatex" {
        return preview(xetex(), program, "LOWERLEAF_XELATEX");
    }
    if program == "lualatex"
        && let Some((exe, native)) = luahbtex()
    {
        let mut cmd = command(exe);
        cmd.env("LOWERLEAF_LUALATEX", native);
        return cmd;
    }
    command(program)
}

pub(super) fn xdv_preview() -> Command {
    preview(xdvipdfmx(), "xdvipdfmx", "LOWERLEAF_XDVIPDFMX")
}

pub(super) fn rasterizer() -> Option<Command> {
    static RASTER: OnceLock<Option<(PathBuf, PathBuf)>> = OnceLock::new();
    poppler("pdftoppm", &[], &RASTER)
}

pub(super) fn text_extractor() -> Option<Command> {
    static TEXT: OnceLock<Option<(PathBuf, PathBuf)>> = OnceLock::new();
    poppler("pdftotext", &["-ll-text"], &TEXT)
}

// Keep only successful comparisons. The paths are always resolved anew.
// TeX Live front ends such as lualatex.exe load the engine from a DLL.
fn version_stamp(tool: &Path, native: &Path) -> Option<Vec<u8>> {
    let mut files = vec![tool.to_owned(), native.to_owned()];
    for entry in fs::read_dir(native.parent()?).ok()? {
        let path = entry.ok()?.path();
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("dll"))
        {
            files.push(path);
        }
    }
    files[2..].sort_unstable();
    let mut key = Sha256::new();
    for path in files {
        let file = crate::platform::windows::attributes(&path).ok()?;
        let meta = file.metadata().ok()?;
        let changed = crate::platform::windows::change_time(&file)?;
        serde_json::to_writer(
            &mut key,
            &(path, meta.len(), meta.modified().ok()?, changed),
        )
        .ok()?;
    }
    Some(key.finalize().to_vec())
}

fn compatible(tool: &Path, native: &Path, compare: impl FnOnce() -> Option<bool>) -> Option<()> {
    let cache = env::var_os("LOCALAPPDATA").and_then(|home| {
        let path = PathBuf::from(home)
            .join("Lowerleaf/versions-v1")
            .join(native.file_name()?)
            .with_extension("stamp");
        Some((path, version_stamp(tool, native)?))
    });
    if let Some((path, key)) = &cache
        && fs::read(path).ok().as_ref() == Some(key)
    {
        return Some(());
    }
    compare()?.then_some(())?;
    if let Some((path, key)) = cache {
        let _ = fs::create_dir_all(path.parent()?);
        let _ = fs::write(path, key);
    }
    Some(())
}

#[test]
fn engine_version_tracks_the_selected_binary_and_its_dlls() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let bundled = dir.path().join("engine.exe");
    let native = dir.path().join("lualatex.exe");
    let module = dir.path().join("luahbtex.DLL");
    fs::write(&bundled, "tool")?;
    fs::write(&native, "launcher")?;
    fs::write(&module, "version")?;
    let stamp = || version_stamp(&bundled, &native).unwrap();
    let first = stamp();
    fs::write(dir.path().join("temporary.log"), "unrelated")?;
    assert_eq!(stamp(), first);
    fs::write(&module, "updated library")?;
    let next = stamp();
    assert_ne!(first, next);
    fs::write(&bundled, "updated tool")?;
    assert_ne!(stamp(), next);
    fs::remove_file(&native)?;
    assert!(version_stamp(&bundled, &native).is_none());
    Ok(())
}

fn poppler(
    program: &str,
    args: &[&str],
    cached: &OnceLock<Option<(PathBuf, PathBuf)>>,
) -> Option<Command> {
    let (tool, data) = cached
        .get_or_init(|| {
            let tool = env::current_exe()
                .ok()?
                .parent()?
                .join("engine/pdf/llpdftoppm.exe");
            if !tool.is_file() {
                return None;
            }
            let name = format!("{program}.exe");
            let native = env::split_paths(&env::var_os("PATH")?)
                .map(|p| p.join(&name))
                .find(|p| p.is_file())?;
            let data = native
                .parent()?
                .parent()?
                .parent()?
                .join("tlpkg/texworks/share/poppler");
            if !data.join("cidToUnicode").is_dir() {
                return None;
            }
            // Use the same Poppler version and character mappings as TeX Live.
            let prefix = format!("{program} version ");
            let banner = |path: &Path, args: &[&str]| {
                let output = command(path.to_str()?).args(args).arg("-v").output().ok()?;
                let line = std::str::from_utf8(&output.stderr).ok()?.lines().next()?;
                line.strip_prefix(&prefix).map(str::to_owned)
            };
            compatible(&tool, &native, || {
                Some(banner(&tool, args)? == banner(&native, &[])?)
            })?;
            Some((tool, data))
        })
        .as_ref()?;
    let mut cmd = command(tool.to_str()?);
    cmd.args(args).env("LOWERLEAF_POPPLER_DATA", data);
    Some(cmd)
}

pub(super) fn rungs(cmd: &mut Command, inputs: &crate::project::Inputs) {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    if inputs
        .paths()
        .any(|p| p.extension().is_some_and(|s| s.eq_ignore_ascii_case("eps")))
        && let Some(dir) = DIR.get_or_init(rungs_directory)
        && dir.join("rungs.lua").is_file()
    {
        cmd.env("TEXMFDBS.rungs", dir)
            .env("TEXMFSCRIPTS.rungs", dir);
    }
}

fn image_config(work: &Path) -> Option<PathBuf> {
    let mut lookup = lookup();
    lookup.current_dir(work).args([
        "-progname=dvipdfmx",
        "-format=other text files",
        "dvipdfmx.cfg",
    ]);
    let data = super::process::capture(lookup, Stdio::null(), &AtomicBool::new(false), 10).ok()?;
    let config = PathBuf::from(std::str::from_utf8(&data).ok()?.trim());
    config.is_absolute().then_some(config)
}

// A command-line -z would also override the author's XDV compression
// special. Set the lossless default before the installed configuration so
// either the site or the manuscript can still choose a different level.
pub(super) fn image_defaults(dir: &Path, work: &Path) -> Option<std::ffi::OsString> {
    // Reuse only the installation path. A custom search may be relative
    // to the project, and the configuration itself can change at any time.
    static CONFIG: OnceLock<PathBuf> = OnceLock::new();
    let custom = [
        "DVIPDFMXINPUTS",
        "DVIPDFMXINPUTS.dvipdfmx",
        "DVIPDFMXINPUTS_dvipdfmx",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some());
    let local = custom || work.join("dvipdfmx.cfg").is_file();
    let config = if !local && let Some(path) = CONFIG.get() {
        path.clone()
    } else {
        let path = image_config(work)?;
        if !local && path.starts_with(paths()?.dist.as_ref()?) {
            let _ = CONFIG.set(path.clone());
        }
        path
    };
    let mut bytes = b"z 6\n".to_vec();
    bytes.extend(fs::read(config).ok()?);
    fs::write(dir.join("dvipdfmx.cfg"), bytes).ok()?;
    let mut inputs = env::join_paths([dir, Path::new("")]).ok()?;
    inputs.push(env::var_os("DVIPDFMXINPUTS").unwrap_or_default());
    Some(inputs)
}

pub(super) fn type_one() -> Option<PathBuf> {
    Some(paths()?.dist.as_ref()?.join("fonts/type1"))
}

// The compiler and its previews keep one named, pagefile-backed mapping
// alive for their pdfTeX passes. The engine commits pages only on demand.
pub(super) struct GroupCache {
    name: String,
    _handle: std::os::windows::io::OwnedHandle,
}

impl GroupCache {
    pub(super) fn new() -> Option<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::INVALID_HANDLE_VALUE,
            System::Memory::{CreateFileMappingA, PAGE_READWRITE, SEC_RESERVE},
        };
        let name = format!("Lowerleaf-groups-{}", uuid::Uuid::new_v4());
        let key = std::ffi::CString::new(name.as_bytes()).ok()?;
        // Reserve virtual addresses for TeX state and compressed PNG streams.
        // The engine commits only the pages it fills.
        let space = crate::platform::windows::available_memory()? / 8;
        let handle = unsafe {
            CreateFileMappingA(
                INVALID_HANDLE_VALUE,
                std::ptr::null(),
                PAGE_READWRITE | SEC_RESERVE,
                (space >> 32) as u32,
                space as u32,
                key.as_ptr().cast(),
            )
        };
        (!handle.is_null()).then(|| Self {
            name,
            _handle: unsafe { OwnedHandle::from_raw_handle(handle) },
        })
    }

    pub(super) fn attach(&self, cmd: &mut Command) {
        cmd.env("LOWERLEAF_PASS", &self.name);
    }
}

pub(super) struct PdfTex {
    program: String,
    session: Option<String>,
    native: PathBuf,
}

fn matching_version(banner: &str, tool: &str, native: &str) -> bool {
    let mut bundled = tool.lines();
    let mut installed = native.lines();
    let Some(first) = bundled.next() else {
        return false;
    };
    if !first.starts_with(banner)
        || !first.contains("/Lowerleaf")
        || installed.next() != Some(first.replacen("/Lowerleaf", "", 1).as_str())
    {
        return false;
    }
    // Only the library updates tested against TeX Live 2026 may differ.
    // Keep every other line, including the runtime versions, in lockstep.
    bundled.all(|line| {
        let Some(system) = installed.next() else {
            return false;
        };
        line == system
            || matches!(
                (banner, line, system),
                (
                    "pdfTeX ",
                    "Compiled with libpng 1.6.59; using libpng 1.6.59",
                    "Compiled with libpng 1.6.55; using libpng 1.6.55"
                ) | (
                    "XeTeX ",
                    "Compiled with libpng version 1.6.59; using 1.6.59",
                    "Compiled with libpng version 1.6.55; using 1.6.55"
                ) | (
                    "XeTeX ",
                    "Compiled with FreeType2 version 2.15.0; using 2.15.0",
                    "Compiled with FreeType2 version 2.14.1; using 2.14.1"
                )
            )
    }) && installed.next().is_none()
}

#[test]
fn engine_accepts_only_verified_build_differences() {
    let xe = "XeTeX 3.141592653-2.6-0.999998 (TeX Live 2026)\n\
              Compiled with FreeType2 version 2.14.1; using 2.14.1\n\
              Compiled with libpng version 1.6.55; using 1.6.55\n";
    let tool = xe
        .replace("2026", "2026/Lowerleaf")
        .replace("2.14.1", "2.15.0")
        .replace("1.6.55", "1.6.59");
    assert!(matching_version("XeTeX ", &tool, xe));
    assert!(!matching_version("pdfTeX ", &tool, xe));
    assert!(!matching_version("XeTeX ", xe, xe));
    for mismatch in [
        xe.replace("2026", "2025"),
        xe.replace("2.14.1", "2.14.0"),
        xe.replace("using 1.6.55", "using 1.6.56"),
        format!("{xe}extra library\n"),
    ] {
        assert!(!matching_version("XeTeX ", &tool, &mismatch));
    }
    let pdf = "pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026)\n\
               Compiled with libpng 1.6.55; using libpng 1.6.55";
    let tool = pdf
        .replace("2026", "2026/Lowerleaf")
        .replace("1.6.55", "1.6.59");
    assert!(matching_version("pdfTeX ", &tool, pdf));
    assert!(matching_version(
        "pdfTeX ",
        &tool,
        &pdf.replace("1.6.55", "1.6.59")
    ));
    assert!(!matching_version(
        "pdfTeX ",
        &tool,
        pdf.lines().next().unwrap()
    ));
}

fn matching_engine(
    file: &str,
    installed: &str,
    banner: &str,
    variable: &str,
) -> Option<(String, PathBuf)> {
    let program = env::current_exe()
        .ok()?
        .parent()?
        .join("engine/pdf")
        .join(file);
    if !program.is_file() || program.to_str()?.contains(['"', '%', '!', '\r', '\n']) {
        return None;
    }
    paths()?.dist.as_ref()?;
    let native = paths()?.kpsewhich.with_file_name(installed);
    let selected = env::split_paths(&env::var_os("PATH")?)
        .map(|p| p.join(installed))
        .find(|p| p.is_file())?;
    if selected.canonicalize().ok()? != native.canonicalize().ok()? {
        return None;
    }
    let version = |path: &Path| {
        let mut cmd = command(path.to_str()?);
        // Neither version query needs a scan of the TeX file index.
        cmd.arg("--version")
            .env("TEXMFDBS", "$SELFAUTOLOC")
            .env(variable, &native);
        let raw = super::process::capture(cmd, Stdio::null(), &AtomicBool::new(false), 10).ok()?;
        String::from_utf8(raw).ok()
    };
    compatible(&program, &native, || {
        Some(matching_version(
            banner,
            &version(&program)?,
            &version(&native)?,
        ))
    })?;
    Some((program.to_str()?.to_owned(), native))
}

pub(super) fn pdftex() -> Option<&'static PdfTex> {
    static ENGINE: OnceLock<Option<PdfTex>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let (program, native) = matching_engine(
                "llpdftex.exe",
                "pdflatex.exe",
                "pdfTeX ",
                "LOWERLEAF_PDFLATEX",
            )?;
            let path = Path::new(&program).with_file_name("llpreview.exe");
            let session = path.is_file().then(|| path.to_string_lossy().into_owned());
            Some(PdfTex {
                program,
                native,
                session,
            })
        })
        .as_ref()
}

impl PdfTex {
    pub(super) fn has_session(&self) -> bool {
        self.session.is_some()
    }

    pub(super) fn preview(&self, session: bool) -> Command {
        let program = if session {
            self.session.as_deref().unwrap_or(&self.program)
        } else {
            &self.program
        };
        let mut cmd = command(program);
        self.configure(&mut cmd);
        cmd.env_remove("LOWERLEAF_BLOCK_OUTPUT");
        cmd
    }

    pub(super) fn configure(&self, cmd: &mut Command) {
        let lanes = crate::platform::background_parallelism();
        cmd.env("LOWERLEAF_PDFLATEX", &self.native)
            .env_remove("LOWERLEAF_POINTS")
            .env_remove("LOWERLEAF_STANDBY")
            .env_remove("LOWERLEAF_PASS")
            .env("LOWERLEAF_BLOCKS", lanes.to_string());
    }
}

fn kpsewhich() -> Option<&'static (String, PathBuf)> {
    static ENGINE: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            matching_engine(
                "lookup/kpsewhich.exe",
                "kpsewhich.exe",
                "kpathsea version ",
                "LOWERLEAF_KPSEWHICH",
            )
        })
        .as_ref()
}

pub(crate) fn lookup() -> Command {
    if let Some((program, native)) = kpsewhich() {
        let mut cmd = command(program);
        cmd.env("LOWERLEAF_KPSEWHICH", native);
        cmd
    } else {
        command("kpsewhich")
    }
}

pub(super) fn bibtex() -> Command {
    static BIBTEX: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    if let Some((program, native)) = BIBTEX.get_or_init(|| {
        matching_engine("llbibtex.exe", "bibtex.exe", "BibTeX ", "LOWERLEAF_BIBTEX")
    }) {
        let mut cmd = command(program);
        cmd.env("LOWERLEAF_BIBTEX", native);
        return cmd;
    }
    command("bibtex")
}

pub(super) fn biber() -> Command {
    // Biber itself calls kpsewhich for its configuration and data files.
    let mut cmd = command("biber");
    if let Some((program, native)) = kpsewhich()
        && let Some(dir) = Path::new(program).parent()
        && let Some(path) = env::var_os("PATH")
        && let Ok(search) =
            env::join_paths(std::iter::once(dir.to_owned()).chain(env::split_paths(&path)))
    {
        cmd.env("PATH", search).env("LOWERLEAF_KPSEWHICH", native);
    }
    cmd
}

// Keep the original search path, matching rules and valid indexes. A user
// may not have permission to refresh an outdated system-wide font index.
fn font_cache(cmd: &mut Command) {
    static FILE: OnceLock<Option<PathBuf>> = OnceLock::new();
    if let Some(path) = FILE.get_or_init(prepare) {
        cmd.env("FONTCONFIG_FILE", path);
    }
}

fn prepare() -> Option<PathBuf> {
    if [
        "FONTCONFIG_FILE",
        "FONTCONFIG_PATH",
        "FC_CACHEDIR",
        "XE_FC_CACHEDIR",
        "XE_FONTCONFIG_PATH",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
    {
        return None;
    }
    let info = &paths()?.fonts;
    let (conf, cache) = info.strip_suffix("|fonts.conf")?.split_once('|')?;
    let conf = Path::new(conf).join("fonts.conf");
    if !conf.is_absolute()
        || !conf.is_file()
        || !Path::new(cache).is_absolute()
        || !Path::new(cache).is_dir()
    {
        return None;
    }
    #[cfg(not(test))]
    let dir = PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Lowerleaf/fontconfig");
    #[cfg(test)]
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/research/fontconfig");
    fs::create_dir_all(&dir).ok()?;
    let xml = |s: &str| s.replace('\\', "/").replace('&', "&amp;");
    let text = format!(
        r#"<?xml version="1.0"?>
<fontconfig>
  <cachedir>{}</cachedir>
  <cachedir>{}</cachedir>
  <include>{}</include>
</fontconfig>
"#,
        xml(dir.to_str()?),
        xml(cache),
        xml(conf.to_str()?)
    );
    let file = dir.join(format!("{:x}.conf", Sha256::digest(&text)));
    if !file.exists() {
        let temp = tempfile::NamedTempFile::new_in(&dir).ok()?;
        fs::write(temp.path(), &text).ok()?;
        let _ = temp.persist_noclobber(&file);
    }
    (fs::read_to_string(&file).ok()? == text).then_some(file)
}
