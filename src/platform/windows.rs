use std::{
    ffi::OsStr,
    fs, io,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    process::Child,
};
use windows_sys::Win32::{Storage::FileSystem::ReplaceFileW, System::JobObjects::*};

// File timestamps in a directory listing don't include ChangeTime. An editor
// or sync tool can replace an image and restore its original LastWriteTime.
pub fn change_time(path: &Path) -> Option<i64> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandleEx,
    };
    let file = fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(path)
        .ok()?;
    let mut info = FILE_BASIC_INFO::default();
    // The file remains open and the buffer is a complete FILE_BASIC_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    (ok != 0).then_some(info.ChangeTime)
}

pub fn wait_for_exit(child: &Child, milliseconds: u32) {
    // The borrow keeps the process handle alive for the duration of the wait.
    unsafe {
        windows_sys::Win32::System::Threading::WaitForSingleObject(
            child.as_raw_handle(),
            milliseconds,
        );
    }
}

// TeX can spawn helpers. Closing the application's last handle terminates the whole job
// even when its original child has already exited.
pub fn job(child: &Child) -> io::Result<OwnedHandle> {
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(handle)
    }
}

// Cancel only a job owned by this compiler. Wait for tools holding auxiliary
// files to finish before the next revision reuses the directory.
pub fn interrupt(job: &OwnedHandle) -> io::Result<()> {
    let start = std::time::Instant::now();
    unsafe {
        if TerminateJobObject(job.as_raw_handle(), 1) == 0 {
            return Err(io::Error::last_os_error());
        }
        loop {
            let mut stats = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            if QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut stats).cast(),
                std::mem::size_of_val(&stats) as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if stats.ActiveProcesses == 0 {
                return Ok(());
            }
            if start.elapsed().as_secs() >= 2 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
}

// ReplaceFile captures the actual displaced file in the same operation as the rename.
// Preserve it if another editor won the race after our last comparison.
pub fn replace(path: &Path, temp: tempfile::NamedTempFile, expected: &str) -> anyhow::Result<()> {
    let backup = tempfile::Builder::new()
        .prefix(".lowerleaf-conflict-")
        .suffix(".bak")
        .tempfile_in(path.parent().unwrap())?
        .into_temp_path();
    let next = temp.into_temp_path();
    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }
    let ok = unsafe {
        ReplaceFileW(
            wide(path.as_os_str()).as_ptr(),
            wide(next.as_os_str()).as_ptr(),
            wide(backup.as_os_str()).as_ptr(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    if fs::read(&backup).ok().as_deref() != Some(expected.as_bytes()) {
        let saved = backup.keep()?;
        anyhow::bail!(
            "两次保存同时发生。你的修改已保存，另一版本保存在 {}",
            saved.display()
        );
    }
    Ok(())
}

// The worker still reads and compares a complete snapshot on every wake.
// Notifications just shorten the delay after a plot is regenerated.
pub fn watch(
    root: &Path,
    wake: std::sync::mpsc::SyncSender<()>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use windows_sys::Win32::{
        Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
            FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
        },
        System::Threading::WaitForSingleObject,
    };
    let dir: Vec<u16> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    std::thread::spawn(move || {
        // This thread owns the notification from creation to close. A timed
        // out wait must retry without rearming the pending notification.
        let flags =
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        let handle = unsafe { FindFirstChangeNotificationW(dir.as_ptr(), 1, flags) };
        if handle == INVALID_HANDLE_VALUE {
            return;
        }
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            match unsafe { WaitForSingleObject(handle, 550) } {
                WAIT_TIMEOUT => continue,
                WAIT_OBJECT_0 => {
                    // Coalesce a create/write/rename burst before reading it.
                    std::thread::sleep(std::time::Duration::from_millis(18));
                    if unsafe { FindNextChangeNotification(handle) } == 0 {
                        break;
                    }
                    let _ = wake.try_send(());
                }
                _ => break,
            }
        }
        unsafe {
            FindCloseChangeNotification(handle);
        }
    });
}
