// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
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
use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    OpenThread, PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, THREAD_SUSPEND_RESUME,
};
use yukioshi_agent_protocol::{ExitInfo, ProcessId};

use crate::child::ChildPipe;
use crate::registry::{Live, enroll};

pub(crate) fn configure(cmd: &mut Command) {
    cmd.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
}

/// Not built yet: a child that needs the extra pipe cannot be started on Windows.
pub(crate) fn attach_extra_pipe(_cmd: &mut Command) -> io::Result<ChildPipe> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "a child with an extra pipe is not supported on Windows yet",
    ))
}

/// The job object of one child. Closing the last handle ends everything in it.
pub(crate) type Handle = OwnedHandle;

/// The job object of one child, as a group.
#[derive(Clone)]
pub(crate) struct Group {
    job: Arc<Handle>,
}

impl Group {
    /// Puts the suspended child in a new job, then lets it run. The child stays suspended on error,
    /// so the caller ends it.
    pub(crate) fn new(child: &Child, _token: &str, live: &mut Live) -> io::Result<Group> {
        let (Some(process), Some(pid)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the child is gone already"));
        };
        let job = unsafe { join_job(process as HANDLE) }.ok_or_else(io::Error::last_os_error)?;
        let job = Arc::new(job);
        enroll(live, &job);
        match unsafe { resume(pid) } {
            0 => Err(io::Error::other("its threads could not be resumed")),
            _ => Ok(Group { job }),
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

/// Whether the process is in one of the `jobs`. The process is opened once, and that handle is held
/// until the last job has been asked. Its start time must match `process.started`, so a reused
/// process id is refused rather than answered for.
pub(crate) fn any_member(jobs: &[Arc<Handle>], process: ProcessId) -> io::Result<bool> {
    if jobs.is_empty() {
        return Ok(false);
    }
    let held = open_process(process)?;
    for job in jobs {
        let mut inside = 0;
        // SAFETY: both handles are open for the duration of the call.
        if unsafe {
            IsProcessInJob(
                held.as_raw_handle() as HANDLE,
                job.as_raw_handle() as HANDLE,
                &mut inside,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if inside != 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Opens the process for querying, and checks that it is the one `process` describes and that it
/// has not ended.
fn open_process(process: ProcessId) -> io::Result<OwnedHandle> {
    // SAFETY: OpenProcess returns a new handle or null.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process.pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is new and open, and nothing else owns it.
    let held = unsafe { OwnedHandle::from_raw_handle(raw as RawHandle) };
    if creation_time(&held)? != process.started {
        return Err(io::Error::other("the process id was used by another process"));
    }
    let mut code = 0;
    // SAFETY: the handle is open and `code` is a valid place for the answer.
    if unsafe { GetExitCodeProcess(held.as_raw_handle() as HANDLE, &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if code != STILL_ACTIVE as u32 {
        return Err(io::Error::other("the process has ended"));
    }
    Ok(held)
}

/// The creation time of the process as a FILETIME, in 100 ns units since 1601.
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
