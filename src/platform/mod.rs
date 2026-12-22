#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(windows)]
pub mod windows;

use std::{env, path::PathBuf, process::Command};

fn user_dir(windows: &str, xdg: &str, fallback: &str) -> Option<PathBuf> {
    // WSL may inherit Windows paths. A relative XDG value would write into the project.
    let base = if cfg!(target_os = "linux") {
        env::var_os(xdg)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    } else {
        env::var_os(windows)
            .or_else(|| env::var_os(xdg))
            .map(PathBuf::from)
    };
    let base = base.or_else(|| env::var_os("HOME").map(|p| PathBuf::from(p).join(fallback)))?;
    if cfg!(target_os = "linux") && !base.is_absolute() {
        return None;
    }
    Some(base.join("Lowerleaf"))
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    user_dir("APPDATA", "XDG_CONFIG_HOME", ".config")
}

pub(crate) fn cache_dir() -> Option<PathBuf> {
    user_dir("LOCALAPPDATA", "XDG_CACHE_HOME", ".cache")
}

#[cfg(windows)]
pub(crate) use windows::available_memory;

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

#[cfg(not(any(windows, target_os = "linux")))]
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
