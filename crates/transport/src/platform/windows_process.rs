//! Facts about other processes on Windows. Their memory is never read, so marks are not seen
//! here: the supervisor's job check is the only evidence. The status is read with a handle that
//! is held while the start time is read, and the parent comes from a process snapshot.

use std::io;
use std::mem::zeroed;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

/// What the walk needs to know about a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Status {
    pub ppid: u32,
    /// Not read here: marks are not read on Windows, so no user is compared.
    pub uid: u32,
    /// Creation time as a FILETIME, in 100 ns units since 1601.
    pub started: u64,
}

/// Marks are not read on Windows.
pub(crate) const MARKS_READABLE: bool = false;

/// `None` when the process is gone or its status cannot be read.
pub(crate) fn status(pid: u32) -> Option<Status> {
    let process = open_query(pid)?;
    Some(Status { ppid: parent_of(pid)?, uid: 0, started: creation_time(&process).ok()? })
}

/// Marks live in the memory of the process, which is not read. Nothing is known here.
pub(crate) fn environ_has(_pid: u32, _key: &str) -> Option<bool> {
    None
}

fn open_query(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: OpenProcess returns a new handle, or null.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    // SAFETY: the handle is new and open, and nothing else owns it.
    Some(unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) })
}

fn creation_time(process: &OwnedHandle) -> io::Result<u64> {
    let mut created: FILETIME = unsafe { zeroed() };
    let mut exited: FILETIME = unsafe { zeroed() };
    let mut kernel: FILETIME = unsafe { zeroed() };
    let mut user: FILETIME = unsafe { zeroed() };
    // SAFETY: the handle is open and the four times are valid places for the answers.
    let ok = unsafe {
        GetProcessTimes(
            process.as_raw_handle() as HANDLE,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

/// The parent of a process, from a snapshot of all processes. `None` when it is not listed.
fn parent_of(pid: u32) -> Option<u32> {
    // SAFETY: CreateToolhelp32Snapshot takes plain flags and a process id.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: the handle is new and open, and nothing else owns it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let snapshot_handle = snapshot.as_raw_handle() as HANDLE;
    // SAFETY: the snapshot is open and the entry is sized as the call expects.
    let mut more = unsafe { Process32FirstW(snapshot_handle, &mut entry) } != 0;
    while more {
        if entry.th32ProcessID == pid {
            return Some(entry.th32ParentProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot_handle, &mut entry) } != 0;
    }
    None
}
