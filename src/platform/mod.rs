#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod mac_font;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::available_memory;
#[cfg(windows)]
pub mod windows;

use std::{env, path::PathBuf, process::Command};

fn user_dir(windows: &str, xdg: &str, fallback: &str) -> Option<PathBuf> {
    // WSL may inherit Windows paths. A relative XDG value would write into the project.
    let base = if cfg!(any(target_os = "linux", target_os = "macos")) {
        env::var_os(xdg)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    } else {
        env::var_os(windows)
            .or_else(|| env::var_os(xdg))
            .map(PathBuf::from)
    };
    let base = base.or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(fallback)))?;
    if cfg!(any(target_os = "linux", target_os = "macos")) && !base.is_absolute() {
        return None;
    }
    Some(base.join("Lowerleaf"))
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    user_dir(
        "APPDATA",
        "XDG_CONFIG_HOME",
        if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else {
            ".config"
        },
    )
}

pub(crate) fn cache_dir() -> Option<PathBuf> {
    user_dir(
        "LOCALAPPDATA",
        "XDG_CACHE_HOME",
        if cfg!(target_os = "macos") {
            "Library/Caches"
        } else {
            ".cache"
        },
    )
}

pub(crate) fn program_location() -> std::io::Result<PathBuf> {
    let exe = env::current_exe()?;
    // In Finder the movable application is the bundle, not the Mach-O
    // inside Contents/MacOS. Keep a standalone Cargo executable selectable.
    #[cfg(target_os = "macos")]
    if let Some(bin) = exe.parent()
        && bin.ends_with("Contents/MacOS")
        && let Some(bundle) = bin.ancestors().nth(2)
        && bundle
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return Ok(bundle.to_owned());
    }
    Ok(exe)
}

#[cfg(windows)]
pub(crate) use windows::{available_memory, free_space};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn free_space(path: &std::path::Path) -> Option<u64> {
    let stat = rustix::fs::statvfs(path).ok()?;
    stat.f_bavail.checked_mul(stat.f_frsize)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn free_space(_: &std::path::Path) -> Option<u64> {
    None
}

#[cfg(target_os = "linux")]
pub(crate) fn available_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let value = info
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?;
    value
        .strip_suffix(" kB")?
        .trim()
        .parse::<u64>()
        .ok()?
        .checked_mul(1024)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn available_memory() -> Option<u64> {
    None
}

// Leave room for the editor when the process has more than one CPU.
pub(crate) fn background_parallelism() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1))
}

// Scientific images can exceed the decoders' fixed allocation defaults.
pub fn image_limits() -> image::Limits {
    let mut limits = image::Limits::no_limits();
    limits.max_alloc = available_memory();
    limits
}

pub(crate) fn curl() -> Option<Command> {
    #[cfg(windows)]
    let path = PathBuf::from(env::var_os("SystemRoot")?).join("System32/curl.exe");
    #[cfg(not(windows))]
    let path = "curl";
    Some(command(path))
}

pub(crate) fn new_window(args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    launch(Command::new(env::current_exe()?).args(args))
}

// Finder and new windows outlive the initiating command. Reap their
// processes without blocking the event loop.
pub(crate) fn launch(cmd: &mut Command) -> std::io::Result<()> {
    let child = cmd.spawn()?;
    #[cfg(unix)]
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    #[cfg(not(unix))]
    drop(child);
    Ok(())
}

pub fn command(name: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new(name);
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(windows))]
    Command::new(name)
}
