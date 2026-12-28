// Adapted from herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0),
// crates/herdr-core/src/platform/windows_exec.rs (`join_job`, `resume`,
// `ExecGroup`) at commit b7a5ad18f4c9. Changed: the child is started suspended
// and joins a job that is closed with the backend; the job is the only group,
// and no mark scan is done yet. The start is ours (CreateProcessW with a handle
// list), so that the child inherits exactly its standard handles and the pipe.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io;
use std::mem::{size_of, size_of_val, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use windows_sys::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, STILL_ACTIVE,
    SetHandleInformation,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
    GetProcessTimes, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcess, OpenThread, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW, THREAD_SUSPEND_RESUME, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};
use yukioshi_agent_protocol::{ExitInfo, ProcessId, ProcessSpec};

use super::{Spawned, fill_pipe_names};
use crate::child::ChildPipe;
use crate::env::child_env;
use crate::registry::{Live, Registry, enroll};

/// The child process as the supervisor holds it: its handle, and its id for the thread resume.
pub(crate) struct Process {
    process: OwnedHandle,
    pid: u32,
}

/// Starts the program of `spec` suspended, in a new job object. The child inherits exactly its
/// three standard handles and, with `extra_pipe`, the two pipe ends it reads and writes: the
/// handle list of the process attributes admits no other inheritable handle. The pipe ends are
/// given to the child by their handle values, which the child keeps; the placeholders
/// `{child-read}` and `{child-write}` in the arguments and environment are replaced by them.
pub(crate) fn spawn(
    spec: &ProcessSpec,
    token: &str,
    registry: &Registry,
    monitored: bool,
    extra_pipe: bool,
) -> io::Result<Spawned> {
    // Each pair is (the end the child uses, the end the backend keeps).
    let (stdin_child, stdin_own) = anonymous_pipe()?;
    let (stdout_own, stdout_child) = anonymous_pipe()?;
    let (stderr_own, stderr_child) = anonymous_pipe()?;
    let mut child_ends = vec![stdin_child, stdout_child, stderr_child];
    let mut extra = None;
    let spec = if extra_pipe {
        let (input_child, input_own) = anonymous_pipe()?;
        let (answers_own, answers_child) = anonymous_pipe()?;
        let spec =
            fill_pipe_names(spec, &handle_value(&input_child), &handle_value(&answers_child));
        child_ends.push(input_child);
        child_ends.push(answers_child);
        extra = Some((input_own, answers_own));
        spec
    } else {
        spec.clone()
    };
    let env = child_env(&spec, token);

    // Held from before the start until the group is in the registry (see registry.rs).
    let mut live = registry.lock();
    let process = start_suspended(&spec, &env, &child_ends)?;
    // Closing the child ends here lets the pipes end when the child does.
    drop(child_ends);
    let group = match Group::new(&process, token, &mut live, monitored) {
        Ok(group) => group,
        Err(error) => {
            // Never run uncontained: a child that cannot be grouped is ended at once.
            let _ = unsafe { TerminateProcess(process.process.as_raw_handle() as HANDLE, 1) };
            return Err(error);
        }
    };
    drop(live);
    let extra = extra.map(|(to_child, from_child)| ChildPipe {
        to_child: Box::new(tokio_file(to_child)),
        from_child: Box::new(tokio_file(from_child)),
    });
    let pid = Some(process.pid);
    Ok(Spawned {
        child: process,
        group,
        pid,
        stdin: Box::new(tokio_file(stdin_own)),
        stdout: Box::new(tokio_file(stdout_own)),
        stderr: Box::new(tokio_file(stderr_own)),
        extra,
    })
}

/// An anonymous pipe as (read end, write end). Neither end is inheritable: `start_suspended`
/// makes the child's ends inheritable for the one start.
fn anonymous_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 0,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: both out pointers are valid, and the attributes live for the call.
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe returned two new open handles that nothing else owns.
    unsafe {
        Ok((
            OwnedHandle::from_raw_handle(read as RawHandle),
            OwnedHandle::from_raw_handle(write as RawHandle),
        ))
    }
}

fn handle_value(handle: &OwnedHandle) -> String {
    (handle.as_raw_handle() as usize).to_string()
}

fn tokio_file(handle: OwnedHandle) -> tokio::fs::File {
    tokio::fs::File::from_std(std::fs::File::from(handle))
}

/// Creates the process suspended with exactly `child_ends` inheritable. Its main thread is
/// resumed by `Group::new`, once the process is in its job.
fn start_suspended(
    spec: &ProcessSpec,
    env: &BTreeMap<String, String>,
    child_ends: &[OwnedHandle],
) -> io::Result<Process> {
    let handles: Vec<HANDLE> = child_ends.iter().map(|end| end.as_raw_handle() as HANDLE).collect();
    for end in child_ends {
        set_inherit(end, true)?;
    }
    let attributes = AttributeList::with_handles(&handles)?;
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.as_ptr();
    let mut command_line = command_line(spec);
    let env_block = env_block(env);
    let cwd: Vec<u16> = spec.cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let flags = CREATE_SUSPENDED
        | CREATE_NO_WINDOW
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: every pointer is valid for the call; the handle list makes the inheritance exact,
    // and STARTUPINFOEXW is passed as its base type, as the extended flag requires.
    let created = unsafe {
        CreateProcessW(
            null(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            env_block.as_ptr().cast(),
            cwd.as_ptr(),
            (&raw const startup).cast::<STARTUPINFOW>(),
            &mut info,
        )
    };
    if created == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the two handles are new and open, and nothing else owns them.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(info.hProcess as RawHandle),
            OwnedHandle::from_raw_handle(info.hThread as RawHandle),
        )
    };
    drop(thread);
    Ok(Process { process, pid: info.dwProcessId })
}

fn set_inherit(handle: &OwnedHandle, inherit: bool) -> io::Result<()> {
    let flag = if inherit { HANDLE_FLAG_INHERIT } else { 0 };
    // SAFETY: the handle is open for the call.
    if unsafe { SetHandleInformation(handle.as_raw_handle() as HANDLE, HANDLE_FLAG_INHERIT, flag) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The process attribute list that admits exactly the given handles to be inherited.
struct AttributeList {
    /// Pointer-aligned storage for the list the system fills in.
    buffer: Vec<usize>,
}

impl AttributeList {
    fn with_handles(handles: &[HANDLE]) -> io::Result<AttributeList> {
        let mut size = 0;
        // SAFETY: a null list asks only for the size; the call fails with it set.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = buffer.as_mut_ptr().cast();
        // SAFETY: the buffer is at least `size` bytes and pointer-aligned.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // From here on the list is initialized, so `Drop` may delete it.
        let attributes = AttributeList { buffer };
        // SAFETY: the list is initialized, and the handle array lives for the call.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                attributes.as_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                null_mut(),
                null_mut(),
            )
        };
        if updated == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(attributes)
    }

    fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_ptr().cast_mut().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialized by `with_handles` and is deleted only once.
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

/// The command line in the form the C runtime reads back (quoted where needed).
fn command_line(spec: &ProcessSpec) -> Vec<u16> {
    let mut line = Vec::new();
    push_arg(&mut line, spec.program.as_os_str());
    for arg in &spec.args {
        line.push(u16::from(b' '));
        push_arg(&mut line, arg);
    }
    line.push(0);
    line
}

fn push_arg(line: &mut Vec<u16>, arg: &OsStr) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let wide: Vec<u16> = arg.encode_wide().collect();
    let needs_quotes = wide.is_empty()
        || wide.iter().any(|&c| c == u16::from(b' ') || c == u16::from(b'\t') || c == QUOTE);
    if !needs_quotes {
        line.extend(wide);
        return;
    }
    line.push(QUOTE);
    let mut backslashes = 0;
    for &c in &wide {
        if c == BACKSLASH {
            backslashes += 1;
            continue;
        }
        // Backslashes before a quote are doubled and the quote itself is escaped.
        let before = if c == QUOTE { backslashes * 2 + 1 } else { backslashes };
        line.extend(std::iter::repeat_n(BACKSLASH, before));
        line.push(c);
        backslashes = 0;
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    line.push(QUOTE);
}

/// The environment block: `NAME=value` items, each ended by a NUL, the block ended by another.
fn env_block(env: &BTreeMap<String, String>) -> Vec<u16> {
    let mut entries: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
    // Windows looks names up ignoring case, and the block is kept in that order.
    entries.sort_by_key(|entry| entry.to_uppercase());
    let mut block = Vec::new();
    for entry in entries {
        block.extend(entry.encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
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
    pub(crate) fn new(
        child: &Process,
        _token: &str,
        live: &mut Live,
        _monitored: bool,
    ) -> io::Result<Group> {
        let job = unsafe { join_job(child.process.as_raw_handle() as HANDLE) }
            .ok_or_else(io::Error::last_os_error)?;
        let job = Arc::new(job);
        enroll(live, &job);
        match unsafe { resume(child.pid) } {
            0 => Err(io::Error::other("its threads could not be resumed")),
            _ => Ok(Group { job }),
        }
    }

    /// No polite signal is sent on Windows. A console break needs the backend to share the child's
    /// console, which a child started without a window does not, so `stop` closes the input first
    /// and then ends the job.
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

/// Returns once the child has exited. The process handle stays open, so `reap` gets the status.
pub(crate) async fn exited(child: &mut Process) {
    let process = child.process.as_raw_handle() as usize;
    let _ = tokio::task::spawn_blocking(move || unsafe {
        WaitForSingleObject(process as HANDLE, INFINITE)
    })
    .await;
}

/// The exit status of a child that has exited (see `exited`).
pub(crate) async fn reap(child: &mut Process) -> io::Result<ExitStatus> {
    let mut code = 0;
    // SAFETY: the handle is open and `code` is a valid place for the answer.
    if unsafe { GetExitCodeProcess(child.process.as_raw_handle() as HANDLE, &mut code) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ExitStatus::from_raw(code))
}

pub(crate) fn exit_info(status: &ExitStatus) -> ExitInfo {
    ExitInfo { code: status.code(), signal: None }
}

/// Leftovers of a backend cannot exist here: their job closed with the backend.
/// Processes that broke out of their job are not found yet.
pub(crate) fn end_marked(_tokens: &[&str]) {}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_the_way_the_c_runtime_reads_them() {
        let mut line = Vec::new();
        push_arg(&mut line, OsStr::new(r#"a b\"c\"#));
        assert_eq!(String::from_utf16(&line).unwrap(), r#""a b\\\"c\\""#);
    }
}
