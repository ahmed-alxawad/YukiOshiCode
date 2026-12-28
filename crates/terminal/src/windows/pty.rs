// Adapted from herdr-core (Apache-2.0, github.com/herdrdev/herdr-core at b7a5ad18f4c9), file
// crates/herdr-core/src/platform/windows_pty.rs: loading ConPTY beside the holder, the pseudo
// console, the job object, the command line for .cmd shims, and the environment block. Changed:
// the job does not let the program break away, so closing a terminal ends its whole process tree;
// the program starts from the argv and environment of the spawn request, and every failure is
// returned; the foreground lookup and the shell special case are left out.

//! Pseudo-terminals on Windows: a ConPTY per program, in a job object that ends its processes.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, c_void},
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, zeroed},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr::{null, null_mut},
    sync::{Arc, Mutex},
};

use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Console::{COORD, HPCON, SetConsoleCtrlHandler},
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject, TerminateJobObject,
        },
        Pipes::CreatePipe,
        SystemInformation::GetSystemDirectoryW,
        Threading::{
            CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED,
            CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread,
            STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};

use super::{check, wide};
use crate::{Exit, Size, protocol::Spawn};

type CreatePc = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizePc = unsafe extern "system" fn(HPCON, COORD) -> i32;
type ClosePc = unsafe extern "system" fn(HPCON);

/// The ConPTY functions, loaded when first needed.
struct ConPty {
    create: CreatePc,
    resize: ResizePc,
    close: ClosePc,
}

/// The ConPTY shipped beside the holder (`conpty\conpty.dll`): Windows' own drops the input escape
/// sequences that agents answer with. Windows' own if none is there. A broken or incompatible one
/// fails each start, never the process.
fn conpty() -> io::Result<&'static ConPty> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    static API: std::sync::OnceLock<Result<ConPty, String>> = std::sync::OnceLock::new();
    let api = API.get_or_init(|| {
        let bundled = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join(r"conpty\conpty.dll")))
            .filter(|path| path.is_file());
        let from =
            bundled.as_ref().map_or_else(|| "kernel32.dll".into(), |p| p.display().to_string());
        // SAFETY: the names are NUL-terminated wide strings that outlive the calls; a loaded module
        // stays loaded for the life of the process.
        let module = unsafe {
            match &bundled {
                Some(dll) => LoadLibraryW(wide(dll.as_os_str()).as_ptr()),
                None => GetModuleHandleW(wide(OsStr::new("kernel32.dll")).as_ptr()),
            }
        };
        if module.is_null() {
            return Err(format!("cannot load ConPTY from {from}: {}", io::Error::last_os_error()));
        }
        type Proc = unsafe extern "system" fn() -> isize;
        let get = |name: &std::ffi::CStr| {
            // SAFETY: `module` is loaded and the name is a C string literal.
            unsafe { GetProcAddress(module, name.as_ptr().cast()) }
                .ok_or_else(|| format!("{from} has no {name:?}"))
        };
        // SAFETY: these exports have exactly these signatures (consoleapi.h).
        unsafe {
            Ok(ConPty {
                create: std::mem::transmute::<Proc, CreatePc>(get(c"CreatePseudoConsole")?),
                resize: std::mem::transmute::<Proc, ResizePc>(get(c"ResizePseudoConsole")?),
                close: std::mem::transmute::<Proc, ClosePc>(get(c"ClosePseudoConsole")?),
            })
        }
    });
    api.as_ref().map_err(|error| io::Error::other(error.clone()))
}

/// Closes once: when its program has ended (so the last output arrives and its reader ends), or
/// when the terminal is let go.
struct PseudoConsole(Mutex<Option<HPCON>>);

impl PseudoConsole {
    fn create(size: Size, input: &OwnedHandle, output: &OwnedHandle) -> io::Result<Arc<Self>> {
        let mut hpc: HPCON = 0;
        // SAFETY: both pipe handles are open for the call; the system keeps its own copies.
        let hr = unsafe {
            (conpty()?.create)(
                coord(size),
                input.as_raw_handle() as HANDLE,
                output.as_raw_handle() as HANDLE,
                0,
                &mut hpc,
            )
        };
        if hr != 0 {
            return Err(io::Error::other(format!("CreatePseudoConsole failed: {hr:#x}")));
        }
        Ok(Arc::new(Self(Mutex::new(Some(hpc)))))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HPCON>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn resize(&self, size: Size) -> io::Result<()> {
        let open = self.lock();
        if let Some(hpc) = *open {
            // SAFETY: the console is open while the lock is held, so `close` cannot end it now.
            unsafe { (conpty()?.resize)(hpc, coord(size)) };
        }
        Ok(())
    }

    fn close(&self) {
        let taken = self.lock().take();
        if let Some(hpc) = taken
            && let Ok(api) = conpty()
        {
            // SAFETY: the console was created by ConPTY, and is taken out here, so closed once.
            unsafe { (api.close)(hpc) };
        }
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        self.close();
    }
}

fn coord(size: Size) -> COORD {
    COORD { X: size.cols as i16, Y: size.rows as i16 }
}

/// The holder's end of a terminal: what the program prints comes out of `output`, and what is
/// typed goes into `input`.
pub struct Master {
    input: File,
    output: File,
    console: Arc<PseudoConsole>,
}

impl Read for &Master {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.output).read(buf)
    }
}

impl Write for &Master {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&self.input).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The program and every process it starts, in one job object.
pub struct Group {
    job: OwnedHandle,
}

impl Group {
    /// Windows has no hang-up for a console program, so the whole tree ends at once.
    pub fn hang_up(&self) -> io::Result<()> {
        self.kill()
    }

    pub fn kill(&self) -> io::Result<()> {
        // SAFETY: the job handle is open while `self` lives.
        check(unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) })
    }
}

/// The program, as the holder waits for it.
pub struct Process {
    pid: u32,
    handle: OwnedHandle,
    console: Arc<PseudoConsole>,
}

impl Process {
    pub fn id(&self) -> u32 {
        self.pid
    }
}

/// Starts the program on a new pseudo console, in a new job object.
pub fn start(spawn: &Spawn) -> io::Result<(Master, Process, Group)> {
    let argv: Vec<String> = std::iter::once(spawn.program.display().to_string())
        .chain(spawn.args.iter().cloned())
        .collect();
    let mut command = command_line(&argv, &spawn.env)?;
    let mut block = env_block(&spawn.env);
    let cwd = wide(spawn.cwd.as_os_str());
    // The holder may have inherited "ignore Ctrl+C" from its starter; the program gets Ctrl+C back.
    // SAFETY: a null handler with `false` only changes the inherited ignore flag.
    unsafe { SetConsoleCtrlHandler(None, 0) };
    let (in_read, in_write, out_read, out_write) = pipes()?;
    let console = PseudoConsole::create(spawn.size, &in_read, &out_write)?;
    let job = kill_on_close_job()?;
    let mut attributes = AttributeList::new()?;
    attributes.set_console(&console)?;
    let started = spawn_suspended(&mut command, &mut block, &cwd, &mut attributes)?;
    // The console holds its own ends now.
    drop((in_read, out_write));
    if let Err(error) = assign_and_resume(&job, &started) {
        // SAFETY: the process is ours and has not run; ending it cannot affect other processes.
        unsafe { TerminateProcess(started.process.as_raw_handle() as HANDLE, 1) };
        return Err(error);
    }
    let master = Master { input: in_write, output: out_read, console: console.clone() };
    let process = Process { pid: started.pid, handle: started.process, console };
    Ok((master, process, Group { job }))
}

/// The pipes of a console: the console reads `in_read` and writes `out_write`; the holder writes
/// `in_write` and reads `out_read`.
fn pipes() -> io::Result<(OwnedHandle, File, File, OwnedHandle)> {
    let (mut in_read, mut in_write, mut out_read, mut out_write) =
        (null_mut(), null_mut(), null_mut(), null_mut());
    // SAFETY: the out pointers are valid locals; no security attributes are needed.
    check(unsafe { CreatePipe(&mut in_read, &mut in_write, null(), 0) })?;
    // SAFETY: as above.
    check(unsafe { CreatePipe(&mut out_read, &mut out_write, null(), 0) })?;
    // SAFETY: each handle was just created by CreatePipe, and nothing else owns it.
    unsafe {
        Ok((
            OwnedHandle::from_raw_handle(in_read as RawHandle),
            File::from_raw_handle(in_write as RawHandle),
            File::from_raw_handle(out_read as RawHandle),
            OwnedHandle::from_raw_handle(out_write as RawHandle),
        ))
    }
}

/// A job object that ends every process in it when its last handle closes. The program may not
/// break away from it, so closing a terminal ends its whole tree.
fn kill_on_close_job() -> io::Result<OwnedHandle> {
    // SAFETY: no security attributes and no name.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    let job = unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) };
    // SAFETY: a zeroed limit structure is valid; only the flag is set.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: `limits` is valid for the size passed.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    })?;
    Ok(job)
}

/// The attribute list that hands a console to a new process. Deleted when dropped.
struct AttributeList {
    buffer: Vec<u8>,
}

impl AttributeList {
    /// A list with room for one attribute.
    fn new() -> io::Result<Self> {
        let mut size = 0usize;
        // SAFETY: a null list only asks for the size; the call fails by design.
        unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        let mut buffer = vec![0u8; size];
        let list = buffer.as_mut_ptr().cast();
        // SAFETY: the buffer is as large as the system asked for.
        check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) })?;
        Ok(Self { buffer })
    }

    fn as_list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }

    fn set_console(&mut self, console: &PseudoConsole) -> io::Result<()> {
        let hpc =
            console.lock().ok_or_else(|| io::Error::other("the console is already closed"))?;
        // SAFETY: the list is initialised, and `hpc` is a live console for the call.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.as_list(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                hpc as *const c_void,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialised in `new` and is deleted once.
        unsafe { DeleteProcThreadAttributeList(self.as_list()) };
    }
}

/// A program created suspended, with its first thread.
struct Started {
    process: OwnedHandle,
    thread: OwnedHandle,
    pid: u32,
}

/// Creates the program suspended, on the console. Its standard handles are unset, so it writes to
/// the console and not to the holder's own output.
fn spawn_suspended(
    command: &mut [u16],
    block: &mut [u16],
    cwd: &[u16],
    attributes: &mut AttributeList,
) -> io::Result<Started> {
    // SAFETY: a zeroed startup structure is valid; its fields are set below.
    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = attributes.as_list();
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    // SAFETY: a zeroed process information structure is valid; CreateProcessW fills it.
    let mut info: PROCESS_INFORMATION = unsafe { zeroed() };
    let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED;
    // SAFETY: the buffers are NUL-terminated or sized as the call needs, and live for the call.
    check(unsafe {
        CreateProcessW(
            null(),
            command.as_mut_ptr(),
            null(),
            null(),
            0,
            flags,
            block.as_mut_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    })?;
    // SAFETY: the handles were just returned to us, and nothing else owns them.
    unsafe {
        Ok(Started {
            process: OwnedHandle::from_raw_handle(info.hProcess as RawHandle),
            thread: OwnedHandle::from_raw_handle(info.hThread as RawHandle),
            pid: info.dwProcessId,
        })
    }
}

/// Puts the program in its job, then lets its first thread run.
fn assign_and_resume(job: &OwnedHandle, started: &Started) -> io::Result<()> {
    // SAFETY: both handles are open while `started` and `job` live.
    check(unsafe {
        AssignProcessToJobObject(
            job.as_raw_handle() as HANDLE,
            started.process.as_raw_handle() as HANDLE,
        )
    })?;
    // SAFETY: the thread handle is open while `started` lives.
    if unsafe { ResumeThread(started.thread.as_raw_handle() as HANDLE) } == u32::MAX {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Resizes the program's pseudo console.
pub fn set_size(master: &Master, size: Size) -> io::Result<()> {
    master.console.resize(size)
}

/// Pause between the one-row-less size and the wanted size in `redraw`.
const NUDGE_WAIT: std::time::Duration = std::time::Duration::from_millis(30);

/// Makes the program redraw at the size it has. A console has no change signal to send, and a
/// resize to the size it has is not a change, so the size goes one row less first. The console
/// queues its resize events, so the program sees both changes in order and ends at the wanted
/// size; the caller sets that size after this returns.
pub fn redraw(master: &Master, _group: &Group, size: Size) -> io::Result<()> {
    let rows = if size.rows > 1 { size.rows - 1 } else { size.rows + 1 };
    set_size(master, Size { cols: size.cols, rows })?;
    std::thread::sleep(NUDGE_WAIT);
    Ok(())
}

/// Reads from a console wait until there is data or the end, so there is nothing to poll: the
/// reader ends when the console closes after the program's end.
pub fn poll_readable(_master: &Master, _timeout_ms: i32) -> io::Result<bool> {
    Ok(true)
}

/// Writes all of `bytes` to the program. The write waits until the program reads, and nothing
/// stops it early on Windows, so a program that never reads holds the caller until its console
/// closes. The holder calls this from its writer thread only, never from a client's thread.
pub fn write_input(master: &Master, bytes: &[u8], _stop: &dyn Fn() -> bool) -> io::Result<()> {
    let mut input = master;
    input.write_all(bytes)
}

/// Waits for the program to end and reads its exit code. Then closes its console, so that the
/// last output arrives and the reader ends.
pub fn wait(process: &mut Process) -> io::Result<Exit> {
    // SAFETY: the process handle is open while `process` lives.
    unsafe { WaitForSingleObject(process.handle.as_raw_handle() as HANDLE, INFINITE) };
    let mut code = 0u32;
    // SAFETY: `code` is a valid out pointer for the call.
    let read =
        check(unsafe { GetExitCodeProcess(process.handle.as_raw_handle() as HANDLE, &mut code) });
    process.console.close();
    read?;
    Ok(Exit { code: Some(code as i32), signal: None })
}

/// Windows keeps the holder's standard handles as they are: the holder writes nothing to them
/// after its reply, so there is nothing to redirect.
pub fn detach_stdio() -> io::Result<()> {
    Ok(())
}

/// Starts a holder without a console window, and outside its starter's job object when the job
/// allows it. A job that does not allow it keeps the holder inside, and it ends with that job.
pub fn spawn_holder(command: &mut Command) -> io::Result<Child> {
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
    match command.spawn() {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
            command.spawn()
        }
        started => started,
    }
}

/// `program` as Windows starts it: found on PATH with PATHEXT, batch files through cmd (npm
/// installs agents as `.cmd` shims).
fn command_line(argv: &[String], env: &BTreeMap<String, String>) -> io::Result<Vec<u16>> {
    let program = argv.first().ok_or_else(|| io::Error::other("empty argv"))?;
    let path = env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let exts = env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("PATHEXT"))
        .map_or(".COM;.EXE;.BAT;.CMD".into(), |(_, v)| v.clone());
    let found = resolve(program, &path, &exts).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("{program}: not found on PATH"))
    })?;
    let name = found.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if yukioshi_agent_resolve::is_refused_name(&name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{program}: a name with a trailing dot or space, or a stream, is refused"),
        ));
    }
    if yukioshi_agent_resolve::is_batch_file(&found) {
        return Ok(wide_line(&batch_line(&found, &argv[1..])?));
    }
    let line: Vec<String> = std::iter::once(found.display().to_string())
        .chain(argv[1..].iter().cloned())
        .map(|a| quote(&a))
        .collect();
    Ok(wide_line(&line.join(" ")))
}

/// The cmd of the system folder, by its full path. A bare name would be looked up in the
/// program's folder, the current folder and PATH first, where a planted cmd.exe would run.
fn system_cmd() -> io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    const FOLDER_CHARS: usize = 260;
    let mut folder = vec![0u16; FOLDER_CHARS];
    // SAFETY: the buffer is as long as the length passed with it.
    let len = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), FOLDER_CHARS as u32) } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    if len >= FOLDER_CHARS {
        return Err(io::Error::other("the system folder path is too long"));
    }
    folder.truncate(len);
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&folder)).join("cmd.exe"))
}

fn wide_line(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A .cmd/.bat runs through cmd, which reads `& | < > ^ %` itself: each argument is quoted, `"`
/// doubled and `%` defused, so a prompt arrives as one literal argument (the scheme Rust's std
/// uses since BatBadBut). cmd cannot carry a line break in an argument, so one is refused.
fn batch_line(script: &Path, args: &[String]) -> io::Result<String> {
    let mut line =
        format!("\"{}\" /e:ON /v:OFF /d /c \"\"{}\"", system_cmd()?.display(), script.display());
    for arg in args {
        if arg.contains(['\r', '\n', '\0']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} is a batch file: it can't take an argument with a line break",
                    script.display()
                ),
            ));
        }
        let plain = |c: char| {
            c.is_ascii_alphanumeric()
                || r"#$*+-./:?@\_".contains(c)
                || !c.is_ascii() && !c.is_control()
        };
        let quoted = arg.is_empty() || arg.ends_with('\\') || !arg.chars().all(plain);
        line.push(' ');
        if quoted {
            line.push('"');
        }
        let mut slashes = 0;
        for c in arg.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    line.push_str(&"\\".repeat(slashes));
                    line.push('"'); // doubled
                    slashes = 0;
                }
                // `%cd:~,%` expands to nothing, so `%VAR%` cannot pair up.
                '%' => {
                    line.push_str("%%cd:~,");
                    slashes = 0;
                }
                _ => slashes = 0,
            }
            line.push(c);
        }
        if quoted {
            line.push_str(&"\\".repeat(slashes));
            line.push('"');
        }
    }
    line.push('"');
    Ok(line)
}

/// The file a program name starts, found on PATH: a name with its own folder is used as it is.
/// The working folder is never searched, so a file planted in a project cannot stand in.
fn resolve(program: &str, path: &str, exts: &str) -> Option<PathBuf> {
    let with_exts = |base: PathBuf| -> Option<PathBuf> {
        if base.extension().is_some() && base.is_file() {
            return Some(base);
        }
        exts.split(';')
            .filter(|e| !e.is_empty())
            .map(|e| PathBuf::from(format!("{}{e}", base.display())))
            .find(|p| p.is_file())
    };
    let p = Path::new(program);
    if p.components().count() > 1 || p.is_absolute() {
        return with_exts(p.to_path_buf());
    }
    // Relative and empty PATH entries are skipped by the shared search.
    yukioshi_agent_resolve::find_in(
        program,
        std::ffi::OsStr::new(path),
        None,
        &yukioshi_agent_resolve::pathext_list(exts),
    )
}

/// One argument as Windows' command line parsing reads it back.
fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.into();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// The environment as Windows reads it: `NAME=value` entries, each NUL-terminated, and an extra
/// NUL at the end.
fn env_block(env: &BTreeMap<String, String>) -> Vec<u16> {
    let mut block: Vec<u16> = Vec::new();
    for (k, v) in env {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_file_runs_through_cmd_by_its_full_path() {
        let line = batch_line(Path::new(r"C:\tools\run.cmd"), &[]).expect("a command line");
        // The program is the first quoted part; a bare `cmd.exe` would be searched for first.
        let program = line.split('"').nth(1).unwrap_or_default();
        assert!(Path::new(program).is_absolute(), "got {line}");
        assert!(program.to_ascii_lowercase().ends_with(r"\system32\cmd.exe"), "got {line}");
    }
}
