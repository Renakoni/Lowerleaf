#[cfg(windows)]
pub mod windows;

use std::process::Command;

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

pub fn command(name: &str) -> Command {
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
