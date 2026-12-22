#[cfg(windows)]
use crate::platform::command;
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    process::{Child, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Instant,
};

pub(super) fn stream<T: Send + 'static>(
    cmd: Command,
    input: Stdio,
    stop: &AtomicBool,
    timeout: u64,
    read: impl FnOnce(ChildStdout) -> Result<T> + Send + 'static,
) -> Result<T> {
    monitor(
        launch(cmd, input, None, true)?,
        stop,
        (timeout, None),
        || true,
        Some(read),
    )?
    .0
    .context("没有输出管道")
}

pub(super) fn check_progress(
    cmd: Command,
    stop: &AtomicBool,
    timeout: u64,
    diagnostics: Option<&std::fs::File>,
    progress: impl FnMut() -> bool,
) -> Result<u64> {
    launch(cmd, Stdio::null(), diagnostics, false)?.finish(stop, timeout, progress)
}

pub(crate) fn capture(
    cmd: Command,
    input: Stdio,
    stop: &AtomicBool,
    timeout: u64,
) -> Result<Vec<u8>> {
    stream(cmd, input, stop, timeout, |mut output| {
        let mut bytes = Vec::new();
        output.read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

// For native passes that write their result to a file, drain the console
// as it arrives without retaining it or closing a verbose engine's pipe.
pub(super) fn drain(cmd: Command, input: Stdio, stop: &AtomicBool, timeout: u64) -> Result<()> {
    stream(cmd, input, stop, timeout, |mut output| {
        std::io::copy(&mut output, &mut std::io::sink())?;
        Ok(())
    })
}

pub(super) fn dialogue(
    cmd: Command,
    input: Stdio,
    stop: &AtomicBool,
    idle: &AtomicBool,
    read: impl FnOnce(ChildStdout) -> Result<()> + Send + 'static,
) -> Result<()> {
    monitor(
        launch(cmd, input, None, true)?,
        stop,
        (90, Some(idle)),
        || true,
        Some(read),
    )?;
    Ok(())
}

pub(super) struct Running {
    log: std::fs::File,
    name: String,
    child: Child,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

fn launch(
    mut cmd: Command,
    input: Stdio,
    diagnostics: Option<&std::fs::File>,
    piped: bool,
) -> Result<Running> {
    let log = tempfile::tempfile()?;
    let name = cmd.get_program().to_string_lossy().into_owned();
    // A converter spawned by TeX can keep the output pipe or workspace open.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd
        .stdin(input)
        .stdout(if piped {
            Stdio::piped()
        } else {
            log.try_clone()?.into()
        })
        .stderr(diagnostics.unwrap_or(&log).try_clone()?)
        .spawn()
        .with_context(|| format!("无法启动 {name}，请检查 TeX Live 和 PATH"))?;
    #[cfg(windows)]
    let _job = crate::platform::windows::job(&child).ok();
    Ok(Running {
        log,
        name,
        child,
        #[cfg(windows)]
        job: _job,
    })
}

impl Running {
    #[cfg(windows)]
    pub(super) fn cpu_time(&self) -> Option<std::time::Duration> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::*;
        let mut times = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // Paused time and time spent reading the page carry no restart cost.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_ref()?.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut times).cast(),
                std::mem::size_of_val(&times) as u32,
                std::ptr::null_mut(),
            )
        };
        let ticks = times.TotalUserTime + times.TotalKernelTime;
        (ok != 0).then(|| std::time::Duration::from_nanos(ticks as u64 * 100))
    }

    #[cfg(windows)]
    pub(super) fn advance(&mut self, lines: usize) -> Result<()> {
        writeln!(
            self.child.stdin.as_mut().context("prefix reader")?,
            "+{lines}"
        )?;
        Ok(())
    }

    #[cfg(windows)]
    pub(super) fn active(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) fn prepare(cmd: Command, diagnostics: Option<&std::fs::File>) -> Result<Self> {
        launch(cmd, Stdio::piped(), diagnostics, false)
    }

    pub(super) fn finish(
        mut self,
        stop: &AtomicBool,
        timeout: u64,
        progress: impl FnMut() -> bool,
    ) -> Result<u64> {
        if let Some(mut input) = self.child.stdin.take() {
            // A failed preamble may have closed the pipe already. Collect
            // its actual TeX diagnostic below.
            let _ = input.write_all(b"1");
        }
        monitor(
            self,
            stop,
            (timeout, None),
            progress,
            None::<fn(ChildStdout) -> Result<()>>,
        )
        .map(|(_, peak)| peak)
    }
}

fn terminate(child: &mut Child) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::process::{Pid, Signal, kill_process_group};
        let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Running {
    fn drop(&mut self) {
        // A prepared pass still has its private input pipe. If the tool
        // failed or the revision changed, release the workspace first.
        if self.child.stdin.is_some() {
            terminate(&mut self.child);
        }
    }
}

fn monitor<T: Send + 'static>(
    mut task: Running,
    stop: &AtomicBool,
    (timeout, idle): (u64, Option<&AtomicBool>),
    mut progress: impl FnMut() -> bool,
    read: Option<impl FnOnce(ChildStdout) -> Result<T> + Send + 'static>,
) -> Result<(Option<T>, u64)> {
    let Running {
        log,
        name,
        child,
        #[cfg(windows)]
            job: _job,
    } = &mut task;
    // File-producing TeX jobs report progress on stdout. Piped readers retain their wall limit.
    let monitor_log = read.is_none();
    let reader = child
        .stdout
        .take()
        .zip(read)
        .map(|(output, read)| thread::spawn(move || read(output)));
    let mut start = Instant::now();
    let (mut sampled, mut bytes, mut last_output) = (0, 0, 0);
    #[cfg(target_os = "linux")]
    let exit = {
        use rustix::process::{Pid, PidfdFlags, pidfd_open};
        pidfd_open(Pid::from_child(child), PidfdFlags::empty()).ok()
    };
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                let output = reader
                    .map(|reader| reader.join().map_err(|_| anyhow::anyhow!("读取页面失败"))?)
                    .transpose()?;
                #[cfg(windows)]
                let peak = _job
                    .as_ref()
                    .filter(|_| monitor_log)
                    .and_then(crate::platform::windows::job_peak)
                    .unwrap_or_default();
                #[cfg(not(windows))]
                let peak = 0;
                return Ok((output, peak));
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
        // Time spent waiting for the writer to type is unlimited. The
        // usual compilation timeout applies again when TeX is running.
        if idle.is_some_and(|i| i.load(Ordering::Acquire)) {
            start = Instant::now();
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
            terminate(child);
            if cancelled {
                bail!("{name} 已取消");
            }
            bail!("{name} 超时（已等待 {elapsed} 秒）");
        }
        if !progress() {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                terminate(child);
                bail!("本次排版已被更新的稿件取代");
            }
            #[cfg(windows)]
            if let Some(job) = _job.as_ref() {
                crate::platform::windows::interrupt(job)?;
                let _ = child.wait();
                bail!("本次排版已被更新的稿件取代");
            }
        }
        #[cfg(windows)]
        crate::platform::windows::wait_for_exit(child, 25);
        // Wake on exit even for sub-frame tools. Older kernels may lack pidfds.
        #[cfg(target_os = "linux")]
        if let Some(fd) = &exit {
            use rustix::event::{PollFd, PollFlags, poll};
            let timeout = std::time::Duration::from_millis(25).try_into().unwrap();
            if poll(&mut [PollFd::new(fd, PollFlags::IN)], Some(&timeout)).is_ok() {
                continue;
            }
        }
        #[cfg(not(windows))]
        thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn cancelling_a_pass_closes_the_helpers_output_pipe() -> Result<()> {
    use std::{io::BufRead, sync::mpsc, time::Duration};
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "sleep 3 & echo ready; wait"]);
    let mut task = launch(cmd, Stdio::null(), None, true)?;
    let mut output = std::io::BufReader::new(task.child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line)?;
    assert_eq!(line, "ready\n");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(output.read_line(&mut line));
    });
    assert!(task.finish(&AtomicBool::new(true), 10, || true).is_err());
    assert_eq!(rx.recv_timeout(Duration::from_secs(1))??, 0);
    Ok(())
}
