use crate::platform::command;
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Seek, SeekFrom},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub(super) fn check(cmd: Command, stop: &AtomicBool, timeout: u64) -> Result<()> {
    check_progress(cmd, stop, timeout, || {})
}

pub(super) fn check_progress(
    mut cmd: Command,
    stop: &AtomicBool,
    timeout: u64,
    mut progress: impl FnMut(),
) -> Result<()> {
    let mut log = tempfile::tempfile()?;
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .spawn()
        .with_context(|| format!("无法启动 {name}，请检查 TeX Live 和 PATH"))?;
    #[cfg(windows)]
    let _job = crate::platform::windows::job(&child).ok();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            let tail = log.metadata()?.len().saturating_sub(16384);
            log.seek(SeekFrom::Start(tail))?;
            let mut bytes = Vec::new();
            log.read_to_end(&mut bytes)?;
            let log = String::from_utf8_lossy(&bytes);
            let reason = log
                .lines()
                .map(str::trim)
                .find(|line| {
                    line.starts_with('!')
                        || line.split_once(": ").is_some_and(|(location, _)| {
                            location
                                .rsplit_once(':')
                                .is_some_and(|(_, n)| n.parse::<usize>().is_ok())
                        })
                })
                .unwrap_or("详见编译日志");
            bail!("{name}：{reason}\n\n{}", log.trim());
        }
        if stop.load(Ordering::Relaxed) || start.elapsed().as_secs() >= timeout {
            #[cfg(windows)]
            {
                let _ = command("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .output();
            }
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} 已取消或超时");
        }
        progress();
        thread::sleep(Duration::from_millis(25));
    }
}
