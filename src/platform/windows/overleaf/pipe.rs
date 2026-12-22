//! Edge's pipe transport is private to this process and its child. The
//! interactive sign-in window is launched separately, without these handles.
use crate::i18n::Text;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    os::windows::io::AsRawHandle,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

pub(super) type Cancel = Arc<AtomicBool>;
const POLL: Duration = Duration::from_millis(100);

fn disconnected() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, Text::BrowserDisconnected.get())
}

fn profile(cancel: &Cancel) -> Result<(Command, fs::File)> {
    let exe = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(env::var_os)
        .map(|d| PathBuf::from(d).join("Microsoft/Edge/Application/msedge.exe"))
        .find(|p| p.is_file())
        .context(Text::EdgeMissing.get())?;
    let dir = crate::platform::cache_dir()
        .context(Text::SettingsFolderMissing.get())?
        .join("Overleaf");
    fs::create_dir_all(&dir)?;
    // One owner at a time. Edge otherwise forwards a launch to an existing
    // browser process, potentially opening a visible tab in a sign-in window.
    let lock = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("request.lock"))?;
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock)
                if Instant::now() < until && !cancel.load(Ordering::Relaxed) =>
            {
                thread::sleep(POLL)
            }
            Err(_) => bail!(Text::BrowserBusy.get()),
        }
    }
    ensure!(!cancel.load(Ordering::Relaxed), Text::Cancel.get());
    Ok((edge_command(exe, dir.join("Browser")), lock))
}

fn edge_command(exe: PathBuf, profile: PathBuf) -> Command {
    let mut cmd = crate::platform::command(exe);
    // Explorer can apply DetectorsAppHealth to Lowerleaf. Inheriting that
    // layer makes Edge relaunch, losing both the pipe and the child we wait on.
    cmd.env_remove("__COMPAT_LAYER")
        .arg(format!("--user-data-dir={}", profile.display()))
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
        ]);
    cmd
}

pub(super) fn sign_in(cancel: &Cancel) -> Result<()> {
    let (mut cmd, _lock) = profile(cancel)?;
    let mut child = cmd
        .arg(format!("--app={}", super::DASHBOARD))
        .spawn()
        .context(Text::EdgeMissing.get())?;
    while child.try_wait()?.is_none() {
        thread::sleep(Duration::from_millis(300));
    }
    Ok(())
}

pub(super) struct Browser {
    child: Child,
    _lock: fs::File,
    commands: io::PipeWriter,
    replies: mpsc::Receiver<Value>,
    next: u64,
    page: String,
    download: Option<Value>,
    cancel: Cancel,
}

impl Browser {
    pub(super) fn start(cancel: Cancel) -> Result<Self> {
        let (mut cmd, lock) = profile(&cancel)?;
        let (input, commands) = io::pipe()?;
        let (output, replies) = io::pipe()?;
        let read = input.as_raw_handle();
        let write = replies.as_raw_handle();
        for handle in [read, write] {
            // The two newly created pipe ends remain alive through spawn.
            if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) }
                == 0
            {
                return Err(io::Error::last_os_error().into());
            }
        }
        let child = cmd
            .args(["--headless=new", "--remote-debugging-pipe"])
            .arg(format!(
                "--remote-debugging-io-pipes={},{}",
                read as usize, write as usize
            ))
            // The connection creates its own target. Never forward a blank
            // tab to the sign-in window if Edge is still shutting down.
            .arg("--no-startup-window")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context(Text::EdgeMissing.get())?;
        drop((input, replies));
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            // Chromium frames pipe messages with a zero byte.
            for message in BufReader::new(output).split(0) {
                let Ok(data) = message else { break };
                let Ok(value) = serde_json::from_slice::<Value>(&data) else {
                    break;
                };
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let mut browser = Self {
            child,
            _lock: lock,
            commands,
            replies: rx,
            next: 0,
            page: String::new(),
            download: None,
            cancel,
        };
        let target = browser.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let session = browser.call(
            "Target.attachToTarget",
            json!({"targetId":target["targetId"],"flatten":true}),
        )?;
        browser.page = session["sessionId"]
            .as_str()
            .context(Text::BrowserRejected.get())?
            .to_owned();
        Ok(browser)
    }

    fn receive(&mut self, deadline: Instant) -> Result<Value> {
        loop {
            ensure!(!self.cancel.load(Ordering::Relaxed), Text::Cancel.get());
            ensure!(Instant::now() < deadline, Text::BrowserTimeout.get());
            match self.replies.recv_timeout(POLL) {
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return Err(disconnected().into()),
                Ok(mut value) => {
                    if value["method"] == "Browser.downloadProgress" {
                        let event = value["params"].take();
                        ensure!(
                            event["receivedBytes"].as_f64().unwrap_or_default()
                                <= (2u64 << 30) as f64,
                            Text::ArchiveLimit.get()
                        );
                        // The first progress event can precede the Page.navigate reply.
                        self.download = Some(event);
                    }
                    return Ok(value);
                }
            }
        }
    }

    pub(super) fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        ensure!(!self.cancel.load(Ordering::Relaxed), Text::Cancel.get());
        self.next += 1;
        let mut req = json!({"id":self.next,"method":method,"params":params});
        if !method.starts_with("Browser.") && !method.starts_with("Target.") {
            req["sessionId"] = self.page.clone().into();
        }
        let mut bytes = serde_json::to_vec(&req)?;
        bytes.push(0);
        self.commands
            .write_all(&bytes)
            .map_err(|_| disconnected())?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let mut reply = self.receive(deadline)?;
            if reply["id"] == self.next {
                ensure!(reply["error"].is_null(), Text::BrowserRejected.get());
                return Ok(reply["result"].take());
            }
        }
    }

    pub(super) fn downloaded(&mut self, progress: &impl Fn(u64, u64)) -> Result<uuid::Uuid> {
        let deadline = Instant::now() + Duration::from_secs(300);
        let event = loop {
            if let Some(event) = self.download.take() {
                if event["state"] != "inProgress" {
                    break event;
                }
                if let Some(received) = event["receivedBytes"].as_f64() {
                    progress(
                        received as u64,
                        event["totalBytes"].as_f64().unwrap_or_default() as u64,
                    );
                }
            }
            self.receive(deadline)?;
        };
        ensure!(event["state"] == "completed", Text::BrowserRejected.get());
        let id = event["guid"]
            .as_str()
            .context(Text::BrowserRejected.get())?;
        uuid::Uuid::parse_str(id).context(Text::BrowserRejected.get())
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Closing the browser normally lets Edge commit its own profile.
        let _ = self
            .commands
            .write_all(b"{\"id\":0,\"method\":\"Browser.close\"}\0");
        let until = Instant::now() + Duration::from_secs(4);
        while matches!(self.child.try_wait(), Ok(None)) {
            if Instant::now() > until {
                let _ = self.child.kill();
                let _ = self.child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
}
