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
    launcher: Option<PathBuf>,
}

fn paths() -> Option<&'static Paths> {
    static PATHS: OnceLock<Option<Paths>> = OnceLock::new();
    PATHS
        .get_or_init(|| {
            let defaults = ["TEXMF", "TEXMFDBS", "TEXMFSCRIPTS", "TEXMFCNF", "TEXMFDIST"]
                .iter()
                .all(|key| env::var_os(key).is_none());
            let mut lookup = command("kpsewhich");
            if defaults {
                // Match runscript's first search in the distribution scripts tree.
                // Directory lookup avoids parsing the same index just for discovery.
                lookup
                    .env("TEXMF", "$TEXMFDIST")
                    .env("TEXMFDBS", "$SELFAUTOLOC");
            }
            lookup.args([
                "-progname=runscript",
                "-format=texmfscripts",
                "-expand-var=$SELFAUTOLOC|$XE_FONTCONFIG_PATH|$XE_FC_CACHEDIR|$FONTCONFIG_FILE",
                "latexmk.pl",
            ]);
            let info = super::process::capture(
                lookup,
                Stdio::null(),
                &AtomicBool::new(false),
                10,
                64 * 1024,
            )
            .ok()?;
            let mut data = std::str::from_utf8(&info).ok()?.lines();
            let (bin, fonts) = data.next()?.split_once('|')?;
            let launcher = data
                .next()
                .filter(|_| defaults)
                .and_then(|s| script_directory(Path::new(bin), Path::new(s)));
            Some(Paths {
                fonts: fonts.into(),
                launcher,
            })
        })
        .as_ref()
}

fn script_directory(bin: &Path, script: &Path) -> Option<PathBuf> {
    let exe = env::split_paths(&env::var_os("PATH")?)
        .map(|p| p.join("latexmk.exe"))
        .find(|p| p.is_file())?;
    let root = bin.parent()?.parent()?;
    let installed = root.join("texmf-dist/scripts/latexmk/latexmk.pl");
    if !bin.is_absolute()
        || !bin.ends_with("bin/windows")
        || exe.canonicalize().ok()? != bin.join("latexmk.exe").canonicalize().ok()?
        || fs::read(exe).ok()? != fs::read(bin.join("runscript.exe")).ok()?
        || installed.canonicalize().ok()? != script.canonicalize().ok()?
    {
        return None;
    }
    Some(installed.parent()?.into())
}

pub(super) fn type_one() -> Option<PathBuf> {
    Some(
        paths()?
            .launcher
            .as_deref()?
            .parent()?
            .parent()?
            .join("fonts/type1"),
    )
}

pub(super) fn launcher(cmd: &mut Command) -> bool {
    // The stock launcher otherwise reads the entire ls-R just to locate one
    // Perl script. Restore the normal search before latexmk invokes ANY tools.
    if let Some(dir) = paths().and_then(|p| p.launcher.as_ref())
        && dir.join("latexmk.pl").is_file()
    {
        cmd.env("TEXMFDBS", dir)
            .env("TEXMFSCRIPTS", dir)
            .args(["-e", "delete $ENV{TEXMFDBS};delete $ENV{TEXMFSCRIPTS};"]);
        return true;
    }
    false
}

// Keep the original search path, matching rules and valid indexes. A user
// may not have permission to refresh an outdated system-wide font index.
pub(super) fn font_cache(cmd: &mut Command) {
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
