//! Starts the program inside its AppContainer, in a job that ends the whole tree when the launcher
//! ends, and waits for it. Not yet run on a Windows computer (tasks/windows-sandbox-design.md).

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_CAPABILITIES;
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::appcontainer::Container;

/// The launcher's standard handles are given to the program, so that its output goes where the
/// backend reads it. No other handle is inherited: with the handle list below, a handle the
/// launcher holds as inheritable (for example a pipe or a file) does not leak into the program.
pub fn run(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    container: &Container,
) -> Result<u32, String> {
    let mut command_line = command_line(program, args);
    let job = Job::create()?;
    let standard = [
        standard_handle(STD_INPUT_HANDLE),
        standard_handle(STD_OUTPUT_HANDLE),
        standard_handle(STD_ERROR_HANDLE),
    ];
    let handles = inheritable_handles(&standard);
    let mut attributes = AttributeList::with_capabilities(container, &handles)?;
    // SAFETY: the startup record is plain data; zero is a valid value for every field.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = standard[0];
    startup.StartupInfo.hStdOutput = standard[1];
    startup.StartupInfo.hStdError = standard[2];
    startup.lpAttributeList = attributes.list();
    let program_wide: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
    let cwd_wide: Vec<u16> = cwd.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a zeroed record holds PROCESS_INFORMATION; CreateProcessW fills it on success.
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: every pointer is valid for the call: the buffers are NUL terminated and owned here,
    // the attribute list and the container's SID outlive the call, and a null environment means the
    // program inherits the launcher's, which the backend has already set up.
    let ok = unsafe {
        CreateProcessW(
            program_wide.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            // A handle list is only read when inheritance is on; with no standard handle there is
            // nothing to pass, so inheritance is off.
            i32::from(!handles.is_empty()),
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
            null(),
            cwd_wide.as_ptr(),
            (&startup as *const STARTUPINFOEXW).cast(),
            &mut info,
        )
    };
    if ok == 0 {
        return Err(format!("cannot start {}: error {}", program.display(), last_error()));
    }
    // The program is held suspended until it is in the job, so that it cannot start a child that
    // escapes the job first.
    let started = Started { process: info.hProcess, thread: info.hThread };
    // Nothing that failed here may leave the suspended program running outside its job.
    if let Err(error) = job.assign(started.process) {
        started.kill();
        return Err(error);
    }
    // SAFETY: the thread handle belongs to the suspended program started above.
    if unsafe { ResumeThread(started.thread) } == u32::MAX {
        let error = format!("cannot resume {}: error {}", program.display(), last_error());
        started.kill();
        return Err(error);
    }
    // SAFETY: the process handle is valid until `started` is dropped below.
    let wait = unsafe { WaitForSingleObject(started.process, INFINITE) };
    if wait != WAIT_OBJECT_0 {
        return Err(format!("cannot wait for {}: error {}", program.display(), last_error()));
    }
    let mut code = 0u32;
    // SAFETY: the process has ended, so its exit code is set.
    if unsafe { GetExitCodeProcess(started.process, &mut code) } == 0 {
        return Err(format!("cannot read the exit code: error {}", last_error()));
    }
    Ok(code)
}

/// The standard handles that can be passed on: null and invalid ones are left out, since Windows
/// refuses a handle list that names them, and a repeated handle is listed once.
fn inheritable_handles(standard: &[HANDLE]) -> Vec<HANDLE> {
    let mut handles: Vec<HANDLE> = Vec::new();
    for &handle in standard {
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE && !handles.contains(&handle) {
            handles.push(handle);
        }
    }
    handles
}

fn standard_handle(which: u32) -> HANDLE {
    // SAFETY: GetStdHandle has no preconditions; a null or invalid result is passed on as it is.
    unsafe { GetStdHandle(which) }
}

/// The program and its arguments as one command line, quoted the way the Windows C runtime reads them.
pub fn command_line(program: &Path, args: &[OsString]) -> Vec<u16> {
    if let Some(script) = crate::cmd_script::line(program, args) {
        return script.encode_wide().chain([0]).collect();
    }
    let mut line: Vec<u16> = Vec::new();
    push_quoted(&mut line, program.as_os_str().encode_wide().collect::<Vec<u16>>().as_slice());
    for arg in args {
        line.push(b' ' as u16);
        push_quoted(&mut line, arg.encode_wide().collect::<Vec<u16>>().as_slice());
    }
    line.push(0);
    line
}

/// Appends one argument, in double quotes when it needs them, with backslashes before a quote doubled.
fn push_quoted(line: &mut Vec<u16>, arg: &[u16]) {
    let quote = b'"' as u16;
    let backslash = b'\\' as u16;
    let needs_quotes = arg.is_empty()
        || arg.iter().any(|&unit| unit == b' ' as u16 || unit == b'\t' as u16 || unit == quote);
    if !needs_quotes {
        line.extend_from_slice(arg);
        return;
    }
    line.push(quote);
    let mut pending_backslashes = 0usize;
    for &unit in arg {
        if unit == backslash {
            pending_backslashes += 1;
            continue;
        }
        if unit == quote {
            line.extend(std::iter::repeat_n(backslash, pending_backslashes * 2 + 1));
        } else {
            line.extend(std::iter::repeat_n(backslash, pending_backslashes));
        }
        pending_backslashes = 0;
        line.push(unit);
    }
    line.extend(std::iter::repeat_n(backslash, pending_backslashes * 2));
    line.push(quote);
}

/// The process and thread handles of the suspended program, closed when dropped.
struct Started {
    process: HANDLE,
    thread: HANDLE,
}

impl Started {
    /// Ends the program at once; used when it cannot be put in its job or resumed.
    fn kill(&self) {
        // SAFETY: the process handle is valid until this value is dropped.
        unsafe { TerminateProcess(self.process, 1) };
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // SAFETY: both handles come from CreateProcessW and are closed exactly once.
        unsafe {
            CloseHandle(self.thread);
            CloseHandle(self.process);
        }
    }
}

/// A job that ends every process in it when its last handle closes. The launcher holds the only
/// handle, so a launcher that dies ends the program's whole tree.
struct Job {
    handle: HANDLE,
}

impl Job {
    fn create() -> Result<Job, String> {
        // SAFETY: no attributes and no name are passed.
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(format!("cannot make a job: error {}", last_error()));
        }
        let job = Job { handle };
        // SAFETY: the record is plain data; zero is valid and only the kill flag is set below.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the record has the size passed.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(format!("cannot set the job limits: error {}", last_error()));
        }
        Ok(job)
    }

    fn assign(&self, process: HANDLE) -> Result<(), String> {
        // SAFETY: both handles are valid for the call.
        if unsafe { AssignProcessToJobObject(self.handle, process) } == 0 {
            return Err(format!("cannot put the program in its job: error {}", last_error()));
        }
        Ok(())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle comes from CreateJobObjectW and is closed once. Closing the last handle
        // ends the processes still in the job.
        unsafe { CloseHandle(self.handle) };
    }
}

/// The attribute list that gives the program its AppContainer and the handles it may inherit.
struct AttributeList {
    storage: Vec<usize>,
    /// Boxed so that its address stays the same when the list is moved; Windows keeps the pointer.
    capabilities: Box<SECURITY_CAPABILITIES>,
    /// Read by CreateProcessW through the list, so it must outlive the call.
    handles: Vec<HANDLE>,
}

impl AttributeList {
    fn with_capabilities(
        container: &Container,
        handles: &[HANDLE],
    ) -> Result<AttributeList, String> {
        // The handle list is an attribute of its own, only when there is a handle to pass.
        let count = if handles.is_empty() { 1 } else { 2 };
        let mut size = 0usize;
        // SAFETY: a null list only asks for the size, and the call fails with it set.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut list = AttributeList {
            storage: vec![0usize; size.div_ceil(size_of::<usize>())],
            capabilities: Box::new(SECURITY_CAPABILITIES {
                AppContainerSid: container.sid(),
                Capabilities: null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            }),
            handles: handles.to_vec(),
        };
        // SAFETY: the storage has the size asked for above.
        let ok = unsafe { InitializeProcThreadAttributeList(list.list(), count, 0, &mut size) };
        if ok == 0 {
            return Err(format!("cannot make the attribute list: error {}", last_error()));
        }
        // SAFETY: the capabilities record lives in `list` as long as the list is used.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list.list(),
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                (list.capabilities.as_ref() as *const SECURITY_CAPABILITIES).cast(),
                size_of::<SECURITY_CAPABILITIES>(),
                null_mut(),
                null_mut(),
            )
        };
        if ok == 0 {
            // SAFETY: the list was initialised above and is deleted once.
            unsafe { DeleteProcThreadAttributeList(list.list()) };
            return Err(format!("cannot set the AppContainer: error {}", last_error()));
        }
        if !list.handles.is_empty() {
            // SAFETY: the handle array lives in `list` as long as the list is used, and its size is given.
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list.list(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    list.handles.as_ptr().cast(),
                    list.handles.len() * size_of::<HANDLE>(),
                    null_mut(),
                    null_mut(),
                )
            };
            if ok == 0 {
                // SAFETY: the list was initialised above and is deleted once.
                unsafe { DeleteProcThreadAttributeList(list.list()) };
                return Err(format!("cannot set the inherited handles: error {}", last_error()));
            }
        }
        Ok(list)
    }

    fn list(&mut self) -> *mut c_void {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list is initialised by `with_capabilities` before this value exists.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

fn last_error() -> u32 {
    // SAFETY: reading the calling thread's last error has no preconditions.
    unsafe { GetLastError() }
}
