// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/process.rs and
// proc_thread_attr.rs), Apache License 2.0. Changes: standard pipes only, the environment and
// folder of the caller, and all processes end when the command does.

//! Starts the command inside the job and relays its input and output.
//!
//! The command gets pipes and a hidden console of its own, never the caller's console: with it,
//! the command could type into the shell that started the sandbox.

use super::desktop::PrivateDesktop;
use super::job::Job;
use super::token::check;
use super::token::wide;
use anyhow::Context;
use anyhow::Result;
use std::fs::File;
use std::io::PipeReader;
use std::io::PipeWriter;
use std::os::windows::io::AsHandle;
use std::os::windows::io::AsRawHandle;
use std::os::windows::io::BorrowedHandle;
use std::os::windows::io::FromRawHandle;
use std::os::windows::io::OwnedHandle;
use std::thread;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Foundation::HANDLE_FLAG_INHERIT;
use windows_sys::Win32::Foundation::SetHandleInformation;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::JobObjects::TerminateJobObject;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::System::Threading::CreateProcessAsUserW;
use windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList;
use windows_sys::Win32::System::Threading::EXTENDED_STARTUPINFO_PRESENT;
use windows_sys::Win32::System::Threading::GetExitCodeProcess;
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::System::Threading::InitializeProcThreadAttributeList;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_HANDLE_LIST;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_JOB_LIST;
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;
use windows_sys::Win32::System::Threading::STARTF_USESTDHANDLES;
use windows_sys::Win32::System::Threading::STARTUPINFOEXW;
use windows_sys::Win32::System::Threading::UpdateProcThreadAttribute;
use windows_sys::Win32::System::Threading::WaitForSingleObject;

/// The command's ends of the three pipes.
struct ChildEnds {
    stdin: PipeReader,
    stdout: PipeWriter,
    stderr: PipeWriter,
}

pub fn run(token: &OwnedHandle, desktop: &PrivateDesktop, command_line: &str) -> Result<i32> {
    let (child_stdin, stdin) = std::io::pipe()?;
    let (stdout, child_stdout) = std::io::pipe()?;
    let (stderr, child_stderr) = std::io::pipe()?;
    let job = Job::create()?;
    let ends = ChildEnds { stdin: child_stdin, stdout: child_stdout, stderr: child_stderr };
    // `spawn` consumes and closes the command's ends, so the pipes end when its processes do.
    let process = spawn(token, desktop, command_line, &job, ends)?;

    // Not joined: it may stay blocked on input that never ends, and ends with this program.
    relay_input(stdin);
    let output = [
        relay_output(stdout, std::io::stdout().as_handle()),
        relay_output(stderr, std::io::stderr().as_handle()),
    ];

    let exit_code = wait(&process)?;
    // Background processes must not outlive the command, and they hold the output pipes open.
    // SAFETY: the job handle is open.
    check(unsafe { TerminateJobObject(job.0.as_raw_handle(), 1) }, "TerminateJobObject")?;
    for relay in output.into_iter().flatten() {
        // A failed relay means the reader of our output went away; the exit code still counts.
        let _ = relay.join();
    }
    Ok(exit_code)
}

fn relay_input(mut to_command: PipeWriter) {
    // Without a standard input the pipe is closed here, and the command reads end of file.
    let Ok(ours) = std::io::stdin().as_handle().try_clone_to_owned() else {
        return;
    };
    thread::spawn(move || {
        // Fails when the command exits without reading everything, which is its right.
        let _ = std::io::copy(&mut File::from(ours), &mut to_command);
    });
}

/// Writes through the raw handle: no buffering and no text conversion. Without a handle to
/// write to, the pipe is closed and the command sees a broken pipe.
fn relay_output(
    mut from_command: PipeReader,
    ours: BorrowedHandle,
) -> Option<thread::JoinHandle<()>> {
    let mut ours = File::from(ours.try_clone_to_owned().ok()?);
    Some(thread::spawn(move || {
        let _ = std::io::copy(&mut from_command, &mut ours);
    }))
}

fn spawn(
    token: &OwnedHandle,
    desktop: &PrivateDesktop,
    command_line: &str,
    job: &Job,
    ends: ChildEnds,
) -> Result<OwnedHandle> {
    let stdio: [HANDLE; 3] =
        [ends.stdin.as_raw_handle(), ends.stdout.as_raw_handle(), ends.stderr.as_raw_handle()];
    for handle in stdio {
        // SAFETY: the handle is open. Only one thread runs, so nothing else can inherit it.
        let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        check(ok, "SetHandleInformation")?;
    }
    let jobs: [HANDLE; 1] = [job.0.as_raw_handle()];
    let mut attributes = Attributes::new(2)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &stdio)?;
    // The process starts inside the job, so it never runs uncontained.
    attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;

    // SAFETY: zero is a valid value of these plain C structs.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.lpDesktop = desktop.startup_name.as_ptr().cast_mut();
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        startup.StartupInfo.hStdInput,
        startup.StartupInfo.hStdOutput,
        startup.StartupInfo.hStdError,
    ] = stdio;
    startup.lpAttributeList = attributes.as_mut_ptr();
    let mut command_line = wide(command_line.as_ref());
    // SAFETY: all pointers refer to live, NUL terminated or initialised data. A null
    // environment and folder mean those of this process.
    let ok = unsafe {
        CreateProcessAsUserW(
            token.as_raw_handle(),
            std::ptr::null(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
            CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            std::ptr::null(),
            &startup.StartupInfo,
            &mut process,
        )
    };
    check(ok, "CreateProcessAsUserW").context("cannot start the command")?;
    // SAFETY: both handles are ours after a successful start.
    unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        Ok(OwnedHandle::from_raw_handle(process.hProcess))
    }
}

fn wait(process: &OwnedHandle) -> Result<i32> {
    // SAFETY: the process handle is open.
    let waited = unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    check(i32::from(waited == WAIT_OBJECT_0), "WaitForSingleObject")?;
    let mut code = 0;
    // SAFETY: as above, with a valid out pointer.
    check(unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) }, "GetExitCodeProcess")?;
    Ok(code as i32)
}

/// The list of extra process start attributes. The values it points to must outlive it.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> Result<Self> {
        let mut size = 0;
        // SAFETY: a null list only asks for the size.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };
        // usize gives the alignment the list needs.
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the buffer holds at least `size` bytes.
        let ok = unsafe {
            InitializeProcThreadAttributeList(list.as_mut_ptr().cast(), count, 0, &mut size)
        };
        check(ok, "InitializeProcThreadAttributeList")?;
        Ok(Self(list))
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.0.as_mut_ptr().cast()
    }

    fn set(&mut self, attribute: u32, handles: &[HANDLE]) -> Result<()> {
        // SAFETY: `handles` outlives the process start, as the caller keeps it on its stack.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.as_mut_ptr(),
                0,
                attribute as usize,
                handles.as_ptr().cast(),
                size_of_val(handles),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        check(ok, "UpdateProcThreadAttribute")
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: only constructed after a successful initialisation.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}
