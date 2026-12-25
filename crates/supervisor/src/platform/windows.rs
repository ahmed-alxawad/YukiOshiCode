// Adapted from herdr-core (https://github.com/ogulcancelik/herdr, Apache-2.0),
// crates/herdr-core/src/platform/windows_exec.rs (`join_job`, `resume`,
// `ExecGroup`) at commit b7a5ad18f4c9. Changed: the child is started suspended
// and joins a job that is closed with the backend; the job is the only group,
// and no mark scan is done yet.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::process::ExitStatus;
use std::ptr::null;
use std::sync::Arc;

use tokio::process::{Child, Command};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
};
use yukioshi_agent_protocol::ExitInfo;

pub(crate) fn configure(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

/// The job object of one child. Closing the last handle ends everything in it.
#[derive(Clone)]
pub(crate) struct Group {
    job: Arc<OwnedHandle>,
}

impl Group {
    /// Puts the suspended child in a new job, then lets it run. The child stays suspended on error,
    /// so the caller ends it.
    pub(crate) fn new(child: &Child, _token: &str) -> io::Result<Group> {
        let (Some(process), Some(pid)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the child is gone already"));
        };
        let job = unsafe { join_job(process as HANDLE) }.ok_or_else(io::Error::last_os_error)?;
        match unsafe { resume(pid) } {
            0 => Err(io::Error::other("its threads could not be resumed")),
            _ => Ok(Group { job: Arc::new(job) }),
        }
    }

    /// Windows gives a process without a console no polite request, so the grace
    /// period passes without a signal and `force` ends the job.
    pub(crate) fn signal_polite(&self) {}

    pub(crate) fn force(&self) {
        let _ = unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) };
    }

    /// A job id is not reused while its handle is open, so nothing needs closing.
    pub(crate) fn close(&self) {}
}

/// Returns once the child has exited. The status is kept by the child, so the
/// later wait gets it again.
pub(crate) async fn exited(child: &mut Child) {
    let _ = child.wait().await;
}

pub(crate) fn exit_info(status: &ExitStatus) -> ExitInfo {
    ExitInfo { code: status.code(), signal: None }
}

/// Leftovers of a backend cannot exist here: their job closed with the backend.
/// Processes that broke out of their job are not found yet.
pub(crate) fn end_marked(_token: &str) {}

unsafe fn join_job(process: HANDLE) -> Option<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(job as RawHandle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        (set != 0 && AssignProcessToJobObject(job.as_raw_handle() as HANDLE, process) != 0)
            .then_some(job)
    }
}

/// Resumes the threads of a process started suspended (std keeps its main thread's
/// handle to itself); returns how many were resumed.
unsafe fn resume(pid: u32) -> usize {
    let mut resumed = 0;
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return 0;
        }
        let snapshot = OwnedHandle::from_raw_handle(snapshot as RawHandle);
        let mut entry: THREADENTRY32 = zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot.as_raw_handle() as HANDLE, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    resumed += usize::from(ResumeThread(thread) != u32::MAX);
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot.as_raw_handle() as HANDLE, &mut entry);
        }
    }
    resumed
}
