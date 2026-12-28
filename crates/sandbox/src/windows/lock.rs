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
/// How long a launch waits for another launch's grant step before it is refused.
const WAIT_MILLISECONDS: u32 = 30_000;

/// Holds the lock until dropped.
pub(super) struct Guard(HANDLE);

/// Takes the lock, waiting up to `WAIT_MILLISECONDS`. An error means the lock is not held.
pub(super) fn acquire() -> Result<Guard, String> {
    let name: Vec<u16> = NAME.encode_utf16().chain([0]).collect();
    // SAFETY: the name is NUL terminated and lives across the call; no security attributes are given
    // and the mutex is not created owned, so the caller waits for it like anyone else.
    let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if handle.is_null() {
        // SAFETY: reading the calling thread's last error has no preconditions.
        return Err(format!("cannot open the grant lock: error {}", unsafe { GetLastError() }));
    }
    // SAFETY: the handle is a mutex opened above; the wait is bounded.
    let wait = unsafe { WaitForSingleObject(handle, WAIT_MILLISECONDS) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        return Ok(Guard(handle));
    }
    // SAFETY: the handle is closed once here, since the lock was not taken.
    unsafe { CloseHandle(handle) };
    if wait == windows_sys::Win32::Foundation::WAIT_TIMEOUT {
        Err("the grant lock is held by another job; the job is not started".to_owned())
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
