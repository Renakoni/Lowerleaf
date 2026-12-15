use crate::platform::command;
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Seek, SeekFrom},
    process::{ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Instant,
};

pub(super) fn stream<T: Send + 'static>(
    cmd: Command,
    stop: &AtomicBool,
    timeout: u64,
    read: impl FnOnce(ChildStdout) -> Result<T> + Send + 'static,
) -> Result<T> {
    run(cmd, Stdio::null(), stop, timeout, || true, Some(read))?.context("没有输出管道")
}

pub(super) fn check_progress(
    cmd: Command,
    stop: &AtomicBool,
    timeout: u64,
    progress: impl FnMut() -> bool,
) -> Result<()> {
    run(
        cmd,
        Stdio::null(),
        stop,
        timeout,
        progress,
        None::<fn(ChildStdout) -> Result<()>>,
    )
    .map(drop)
}

pub(super) fn capture(
    cmd: Command,
    input: Stdio,
    stop: &AtomicBool,
    timeout: u64,
    limit: u64,
) -> Result<Vec<u8>> {
    run(
        cmd,
        input,
        stop,
        timeout,
        || true,
        Some(move |output: ChildStdout| {
            let mut bytes = Vec::new();
            output.take(limit + 1).read_to_end(&mut bytes)?;
            anyhow::ensure!(bytes.len() as u64 <= limit, "输出超出预览范围");
            Ok(bytes)
        }),
    )?
    .context("没有输出管道")
}

fn run<T: Send + 'static>(
    mut cmd: Command,
    input: Stdio,
    stop: &AtomicBool,
    timeout: u64,
    mut progress: impl FnMut() -> bool,
    read: Option<impl FnOnce(ChildStdout) -> Result<T> + Send + 'static>,
) -> Result<Option<T>> {
    let mut log = tempfile::tempfile()?;
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(input)
        .stdout(if read.is_some() {
            Stdio::piped()
        } else {
            log.try_clone()?.into()
        })
        .stderr(log.try_clone()?)
        .spawn()
        .with_context(|| format!("无法启动 {name}，请检查 TeX Live 和 PATH"))?;
    #[cfg(windows)]
    let _job = crate::platform::windows::job(&child).ok();
    // Only latexmk sends stdout to this file. Piped readers retain their wall limit.
    let monitor_log = read.is_none();
    let reader = child
        .stdout
        .take()
        .zip(read)
        .map(|(output, read)| thread::spawn(move || read(output)));
    let start = Instant::now();
    let (mut sampled, mut bytes, mut last_output) = (0, 0, 0);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return reader
                    .map(|reader| reader.join().map_err(|_| anyhow::anyhow!("读取页面失败"))?)
                    .transpose();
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
        let elapsed = start.elapsed().as_secs();
        if monitor_log && elapsed > sampled {
            sampled = elapsed;
            if let Ok(info) = log.metadata()
                && info.len() > bytes
            {
                bytes = info.len();
                last_output = elapsed;
            }
        }
        // Allow a long book to make progress, but bound even a noisy loop.
        let cancelled = stop.load(Ordering::Relaxed);
        if cancelled || elapsed - last_output >= timeout || elapsed >= 2 * timeout {
            #[cfg(windows)]
            if !_job
                .as_ref()
                .is_some_and(|job| crate::platform::windows::interrupt(job).is_ok())
            {
                let _ = command("taskkill")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .output();
            }
            let _ = child.kill();
            let _ = child.wait();
            if cancelled {
                bail!("{name} 已取消");
            }
            bail!("{name} 超时（已等待 {elapsed} 秒）");
        }
        if !progress() {
            #[cfg(windows)]
            if let Some(job) = &_job {
                crate::platform::windows::interrupt(job)?;
                let _ = child.wait();
                bail!("本次排版已被更新的稿件取代");
            }
        }
        #[cfg(windows)]
        crate::platform::windows::wait_for_exit(&child, 25);
        #[cfg(not(windows))]
        thread::sleep(std::time::Duration::from_millis(25));
    }
}
