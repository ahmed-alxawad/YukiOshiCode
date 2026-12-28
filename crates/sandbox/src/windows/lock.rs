//! A cross-process lock for the grants. Two launchers that change the same access list at once would
//! overwrite each other's entries, and two that change the grant records at once could sweep each
//! other's records. Each such step runs under one named mutex for the whole machine session.
//!
//! A mutex left by a launcher that died is taken over: Windows reports it as abandoned, and the
//! grants that launcher made are taken back by the next sweep. If the lock cannot be taken in time the
//! caller fails, so the job is refused rather than run unprotected.

use std::ptr::null;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// The name of the mutex. `Local` keeps it to the user's session.
const NAME: &str = r"Local\YukiOshi-sandbox-grants";
/// How long a launch waits for another launch's grant step before it is refused. The step writes the
/// access lists of a whole project tree, which takes minutes where `node_modules` is large. A lock
/// per project would not be safe: the sweep and the folders above the projects are shared. A holder
/// that died does not use this time up, since its mutex is taken over at once.
pub(super) const JOB_WAIT: u32 = 10 * 60_000;
/// How long a sweep asked for on its own waits. It may be skipped: every launch sweeps too, and the
/// programs that ask for it wait for the answer.
pub(super) const SWEEP_WAIT: u32 = 30_000;

/// Holds the lock until dropped.
pub(super) struct Guard(HANDLE);

/// Takes the lock, waiting up to `milliseconds`. An error means the lock is not held.
pub(super) fn acquire(milliseconds: u32) -> Result<Guard, String> {
    let name: Vec<u16> = NAME.encode_utf16().chain([0]).collect();
    // SAFETY: the name is NUL terminated and lives across the call; no security attributes are given
    // and the mutex is not created owned, so the caller waits for it like anyone else.
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // SAFETY: reading the calling thread's last error has no preconditions.
        return Err(format!("cannot open the grant lock: error {}", unsafe { GetLastError() }));
    }
    // SAFETY: the handle is a mutex opened above; the wait is bounded.
    let wait = unsafe { WaitForSingleObject(handle, milliseconds) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        return Ok(Guard(handle));
    }
    // SAFETY: the handle is closed once here, since the lock was not taken.
    unsafe { CloseHandle(handle) };
    if wait == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
        Err(format!(
            "another sandboxed job was still setting the file permissions of its project after {} \
             seconds, which takes long for very large folders; try again when that job has started",
            milliseconds / 1000
        ))
    } else {
        // SAFETY: reading the calling thread's last error has no preconditions.
        Err(format!("cannot take the grant lock: error {}", unsafe { GetLastError() }))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: the lock was taken in `acquire`, so this thread owns the mutex; both handles are
        // released exactly once, here.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
