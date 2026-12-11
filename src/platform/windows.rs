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
