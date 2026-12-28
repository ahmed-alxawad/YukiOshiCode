// Parts of this file are adapted from herdr-core (Apache-2.0, github.com/herdrdev/herdr-core at
// b7a5ad18f4c9), file crates/herdr-core/src/platform/windows.rs: the overlapped named pipe
// (`Pipe`, `Stream`, `connect`, `Listener`). Changed: read and write timeouts; the pipe and the
// holder folder grant this account only (no SYSTEM, no integrity label); a listener waits with a
// timeout, so the holder can notice when it should end; the pipe is refused for remote clients.

//! Connections to holders over named pipes, and the holder folder on Windows.
//!
//! A terminal's pipe is named after its id, and a marker file of the same name in the holder
//! folder says that the terminal exists. Only this account can open the pipe or the folder.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::Shutdown,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ALREADY_EXISTS, ERROR_BROKEN_PIPE,
        ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE,
        GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
        },
        DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
        FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            WaitNamedPipeW,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, SetEvent, WaitForMultipleObjects,
            WaitForSingleObject,
        },
    },
};
use yukioshi_agent_transport::integrity::MEDIUM_NO_READ_UP_SDDL;
use yukioshi_agent_transport::windows_security::{
    AccountSecurity, client_pid, current_user_sid, process_may_talk, require_own_pipe,
};

use crate::util::remove_if_exists;

/// The pipe a terminal listens on: named after the terminal, which is the marker file's name.
const PIPE_PREFIX: &str = r"\\.\pipe\yukioshi-terminal-";
/// How long a connection may take to get a free instance of the pipe.
const CONNECT_RETRY: u32 = 100;
/// How long a shutdown waits for a client to read what was written, before it disconnects anyway.
const FLUSH_WAIT: Duration = Duration::from_secs(5);

/// An overlapped pipe handle. Calls wait in their own thread, so a read and a write can run at
/// once. `stopped` ends every call on it, now and later.
struct Pipe {
    handle: OwnedHandle,
    /// Whether this is the server's end. Only the server's end flushes before it disconnects.
    server: bool,
    /// Set when a write waited out its limit; the client is then not reading, so no flush waits.
    write_timed_out: AtomicBool,
    stopped: OwnedHandle,
    /// Milliseconds a read or write may wait, or `INFINITE`.
    read_wait: AtomicU32,
    write_wait: AtomicU32,
}

/// How a pending operation ended when it was waited for.
enum Settled {
    Done,
    /// The pipe was shut down while the operation waited.
    Stopped,
}

impl Pipe {
    fn new(handle: HANDLE, server: bool) -> io::Result<Self> {
        // SAFETY: `handle` is a pipe handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) };
        Ok(Self {
            handle,
            server,
            write_timed_out: AtomicBool::new(false),
            stopped: manual_event()?,
            read_wait: AtomicU32::new(INFINITE),
            write_wait: AtomicU32::new(INFINITE),
        })
    }

    fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle() as HANDLE
    }

    fn is_stopped(&self) -> bool {
        // SAFETY: the event handle is owned by this pipe and open while it lives.
        unsafe { WaitForSingleObject(self.stopped.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 }
    }

    /// One overlapped operation, waited for with a limit. A limit that passes ends the operation
    /// and is reported as a timeout.
    fn io(
        &self,
        wait_ms: u32,
        op: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        if self.is_stopped() {
            return Ok(0);
        }
        let event = manual_event()?;
        // SAFETY: an OVERLAPPED of zeroes is a valid start for an operation.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event.as_raw_handle() as HANDLE;
        // SAFETY: `ov` and its event live until the operation has settled below.
        if op(self.raw(), &mut ov) == 0 {
            // SAFETY: reads the last error of this thread, right after the call.
            let error = unsafe { GetLastError() };
            if error != ERROR_IO_PENDING {
                return settled_error(error);
            }
            if let Settled::Stopped = self.wait_for(&mut ov, wait_ms)? {
                return Ok(0);
            }
        }
        let mut transferred = 0u32;
        // SAFETY: the operation has settled, so the OVERLAPPED is no longer in use by the system.
        if unsafe { GetOverlappedResult(self.raw(), &ov, &mut transferred, 0) } == 0 {
            // SAFETY: reads the last error of this thread, right after the call.
            return settled_error(unsafe { GetLastError() });
        }
        Ok(transferred as usize)
    }

    /// Waits until the operation completes, the pipe is shut down, or `wait_ms` passes.
    fn wait_for(&self, ov: &mut OVERLAPPED, wait_ms: u32) -> io::Result<Settled> {
        let events = [self.stopped.as_raw_handle() as HANDLE, ov.hEvent];
        // SAFETY: both handles are open for the duration of the call.
        let wait = unsafe { WaitForMultipleObjects(2, events.as_ptr(), 0, wait_ms) };
        if wait == WAIT_OBJECT_0 + 1 {
            return Ok(Settled::Done);
        }
        self.cancel(ov);
        if wait == WAIT_OBJECT_0 {
            return Ok(Settled::Stopped);
        }
        if wait == WAIT_TIMEOUT {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        Err(io::Error::last_os_error())
    }

    /// Cancels the operation and waits until the system has let go of its buffer.
    fn cancel(&self, ov: &mut OVERLAPPED) {
        let mut ignored = 0u32;
        // SAFETY: `ov` is the operation to cancel; the wait below ends the use of its buffer. The
        // results are not needed: a cancelled operation has nothing to report.
        unsafe {
            CancelIoEx(self.raw(), ov);
            GetOverlappedResult(self.raw(), ov, &mut ignored, 1);
        }
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let wait = self.read_wait.load(Ordering::Relaxed);
        let len = buf.len().min(u32::MAX as usize) as u32;
        self.io(wait, |handle, ov| {
            // SAFETY: `buf` is valid for `len` bytes, and `ov` is the caller's pending operation.
            unsafe { ReadFile(handle, buf.as_mut_ptr(), len, null_mut(), ov) }
        })
    }

    fn write(&self, buf: &[u8]) -> io::Result<usize> {
        let wait = self.write_wait.load(Ordering::Relaxed);
        let len = buf.len().min(u32::MAX as usize) as u32;
        let result = self.io(wait, |handle, ov| {
            // SAFETY: `buf` is valid for `len` bytes, and `ov` is the caller's pending operation.
            unsafe { WriteFile(handle, buf.as_ptr(), len, null_mut(), ov) }
        });
        if matches!(&result, Err(error) if error.kind() == io::ErrorKind::TimedOut) {
            // A client that did not take a write in time is not reading: nothing is flushed to it later.
            self.write_timed_out.store(true, Ordering::Relaxed);
        }
        let written = result?;
        if written == 0 && !buf.is_empty() {
            return Err(io::Error::from(io::ErrorKind::BrokenPipe));
        }
        Ok(written)
    }

    /// Ends the connection for both directions: a waiting read returns end-of-file.
    ///
    /// On the server's end, the bytes already written are first read by the client. Disconnecting
    /// a named pipe discards what the client has not read yet, so without the flush the last
    /// frames (the final output and the exit) would be lost. The flush is bounded by `FLUSH_WAIT`
    /// and is skipped after a write timed out, so a client that never reads cannot hold the caller.
    fn shutdown(&self) -> io::Result<()> {
        if self.server && !self.write_timed_out.load(Ordering::Relaxed) {
            self.flush_to_client();
        }
        // SAFETY: the handles are owned by this pipe. Cancelling and disconnecting are allowed
        // while an operation is pending; the pending operations then end as stopped.
        unsafe {
            if SetEvent(self.stopped.as_raw_handle() as HANDLE) == 0 {
                return Err(io::Error::last_os_error());
            }
            CancelIoEx(self.raw(), null());
            DisconnectNamedPipe(self.raw());
        }
        Ok(())
    }

    /// Waits up to `FLUSH_WAIT` for the client to read what was written. The flush runs on its own
    /// thread with a duplicate of the handle, so the thread that disconnects never waits on it. A
    /// flush still blocked after the wait is left to its thread, which closes the duplicate.
    fn flush_to_client(&self) {
        let mut copy: HANDLE = null_mut();
        // SAFETY: duplicates a handle this pipe owns into this process; `copy` is set on success.
        let duplicated = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                self.raw(),
                GetCurrentProcess(),
                &mut copy,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if duplicated == 0 {
            return;
        }
        // SAFETY: `copy` is a handle this function made and nothing else owns.
        let copy = unsafe { OwnedHandle::from_raw_handle(copy as RawHandle) };
        let (done, flushed) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().spawn(move || {
            // SAFETY: the copy is open until this thread ends. A failed flush means the client has
            // gone, so nothing is left to read.
            unsafe { FlushFileBuffers(copy.as_raw_handle() as HANDLE) };
            let _ = done.send(());
        });
        if spawned.is_ok() {
            let _ = flushed.recv_timeout(FLUSH_WAIT);
        }
    }
}

/// A map from an operation's error to what the caller sees: a closed pipe is end-of-file.
fn settled_error(error: u32) -> io::Result<usize> {
    match error {
        ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED | ERROR_OPERATION_ABORTED => {
            Ok(0)
        }
        _ => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

fn manual_event() -> io::Result<OwnedHandle> {
    // SAFETY: an unnamed, manual-reset, non-signalled event has no preconditions.
    let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is new and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) })
}

/// A timeout as the milliseconds the system waits; `None` waits for ever.
fn wait_millis(timeout: Option<Duration>) -> u32 {
    timeout
        .map_or(INFINITE, |timeout| timeout.as_millis().clamp(1, u128::from(INFINITE - 1)) as u32)
}

/// A connection to a holder. Clones share the pipe; a read and a write may run in two threads.
#[derive(Clone)]
pub struct Stream(Arc<Pipe>);

impl Stream {
    pub fn try_clone(&self) -> io::Result<Stream> {
        Ok(self.clone())
    }

    /// Ends the connection in both directions. Pipes cannot close one direction only.
    pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
        self.0.shutdown()
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.read_wait.store(wait_millis(timeout), Ordering::Relaxed);
        Ok(())
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.write_wait.store(wait_millis(timeout), Ordering::Relaxed);
        Ok(())
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The pipe name of a terminal whose marker file is `socket`.
fn pipe_name(socket: &Path) -> io::Result<Vec<u16>> {
    let id = socket
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a terminal needs a name"))?;
    Ok(format!("{PIPE_PREFIX}{id}").encode_utf16().chain(Some(0)).collect())
}

/// Pipe names are made from the terminal id, which has a fixed length, so none is too long.
pub fn check_socket_path(_socket: &Path) -> io::Result<()> {
    Ok(())
}

/// Connects to a holder. Waits up to `timeout` for a free instance of its pipe, and then for each
/// later read or write.
pub fn connect(socket: &Path, timeout: Duration) -> io::Result<Stream> {
    let name = pipe_name(socket)?;
    let deadline = Instant::now() + timeout;
    loop {
        // SAFETY: `name` is NUL-terminated and lives for the call; the security flags only limit
        // what the server may do with our identity.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                null_mut(),
            )
        };
        if handle != INVALID_HANDLE_VALUE {
            let pipe = Pipe::new(handle, false)?;
            // Before anything is sent: a holder of another account is refused.
            require_own_pipe(&pipe.handle)?;
            let stream = Stream(Arc::new(pipe));
            stream.set_read_timeout(Some(timeout))?;
            stream.set_write_timeout(Some(timeout))?;
            return Ok(stream);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_PIPE_BUSY as i32) {
            return Err(error);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        // SAFETY: `name` is NUL-terminated and lives for the call.
        unsafe { WaitNamedPipeW(name.as_ptr(), CONNECT_RETRY) };
    }
}

/// Whether the other end may use this terminal: it runs as this account, at medium integrity or
/// higher, and is not an AppContainer. The pipe's label and permission list refuse most others
/// when they connect; this checks the process that did connect, as the second line of defence.
pub fn peer_is_same_user(stream: &Stream) -> io::Result<bool> {
    let pid = client_pid(&stream.0.handle)?;
    process_may_talk(pid, &current_user_sid()?)
}

/// The holder's end of a terminal: a pipe that accepts clients, and the marker file that names
/// the terminal. A listener dropped before it is published removes its marker.
pub struct Listener {
    name: Vec<u16>,
    security: AccountSecurity,
    next: Mutex<Option<Pipe>>,
    staging: PathBuf,
    socket: PathBuf,
}

impl Listener {
    /// Creates the pipe, which is the first instance of its name, and the staging marker.
    pub fn bind(staging: &Path, socket: &Path) -> io::Result<Self> {
        let name = pipe_name(socket)?;
        let security = AccountSecurity::for_account(&current_user_sid()?)?;
        let first = new_instance(&name, &security, true)?;
        File::create_new(staging)?;
        Ok(Self {
            name,
            security,
            next: Mutex::new(Some(first)),
            staging: staging.to_path_buf(),
            socket: socket.to_path_buf(),
        })
    }

    pub fn publish(&self) -> io::Result<()> {
        fs::rename(&self.staging, &self.socket)
    }

    /// The next client, or `None` when none came within `wait`.
    pub fn accept(&self, wait: Duration) -> io::Result<Option<Stream>> {
        let pipe = match self.lock_next().take() {
            Some(pipe) => pipe,
            None => new_instance(&self.name, &self.security, false)?,
        };
        match pipe.io(wait_millis(Some(wait)), |handle, ov| {
            // SAFETY: the handle is an open pipe instance, and `ov` is the pending operation.
            unsafe { ConnectNamedPipe(handle, ov) }
        }) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                *self.lock_next() = Some(pipe);
                return Ok(None);
            }
            // A client that came before we waited is connected already.
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => {}
            Err(error) => return Err(error),
        }
        // The instance for the next client. If it cannot be made now, the next accept makes it
        // again and reports the error there, so this client is not lost.
        *self.lock_next() = new_instance(&self.name, &self.security, false).ok();
        Ok(Some(Stream(Arc::new(pipe))))
    }

    fn lock_next(&self) -> std::sync::MutexGuard<'_, Option<Pipe>> {
        self.next.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // A failure here leaves a staging marker that the next start of this terminal removes.
        let _ = remove_if_exists(&self.staging);
    }
}

fn new_instance(name: &[u16], security: &AccountSecurity, first: bool) -> io::Result<Pipe> {
    let mut flags = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first {
        flags |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    let attributes: SECURITY_ATTRIBUTES = security.attributes();
    // SAFETY: `name` is NUL-terminated and `attributes` with its descriptor live for the call; the
    // system copies the descriptor.
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            flags,
            mode,
            PIPE_UNLIMITED_INSTANCES,
            65536,
            65536,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        // A pipe of this name made by another program is refused here, as the first instance.
        return Err(io::Error::last_os_error());
    }
    Pipe::new(handle, true)
}

/// Creates the holder folder for this account only, or checks an existing one. Its permission
/// list names this account alone and is inherited by the files in it.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    let sid = current_user_sid()?;
    // The label is medium integrity with no read up and no write up, inherited by the files.
    let security =
        AccountSecurity::from_sddl(&format!("D:P(A;OICI;GA;;;{sid}){MEDIUM_NO_READ_UP_SDDL}"))?;
    if fs::symlink_metadata(dir).is_err() {
        if let Some(parent) = dir.parent() {
            fs::create_dir_all(parent)?;
        }
        create_folder(dir, &security)?;
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(io::Error::other(format!("{} is not a folder", dir.display())));
    }
    if owner_sid(dir)? != sid {
        return Err(io::Error::other(format!("{} belongs to another user", dir.display())));
    }
    set_protected_dacl(dir, &security)
}

fn create_folder(dir: &Path, security: &AccountSecurity) -> io::Result<()> {
    let name = wide_path(dir);
    let attributes = security.attributes();
    // SAFETY: `name` is NUL-terminated and `attributes` lives for the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        let error = io::Error::last_os_error();
        // Another start of this program made it first: fine, the check that follows decides.
        if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(error);
        }
    }
    Ok(())
}

/// Replaces the folder's permission list and integrity label by the ones in `security`, and
/// stops inheriting the permission list from its parent.
fn set_protected_dacl(dir: &Path, security: &AccountSecurity) -> io::Result<()> {
    let name = wide_path(dir);
    let dacl = security.dacl()?;
    let sacl = security.sacl()?;
    // SAFETY: `name` is NUL-terminated and `dacl` and `sacl` point into `security`, which lives for
    // the call.
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr().cast_mut(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION
                | LABEL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            sacl,
        )
    };
    win32_result(status)
}

/// The text form of the folder's owner.
fn owner_sid(dir: &Path) -> io::Result<String> {
    let name = wide_path(dir);
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the out pointers are valid locals; the descriptor that the system allocates is freed
    // below.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    win32_result(status)?;
    let mut text = null_mut();
    // SAFETY: `owner` points into `descriptor`, which is still allocated.
    let converted = unsafe { ConvertSidToStringSidW(owner, &mut text) };
    // SAFETY: `descriptor` was allocated by GetNamedSecurityInfoW with LocalAlloc.
    unsafe { LocalFree(descriptor) };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid = wide_text(text);
    // SAFETY: `text` was allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

fn wide_text(text: *const u16) -> String {
    let mut len = 0;
    // SAFETY: the system's text is NUL-terminated, so the scan stops inside it.
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// Turns the error code of a call that returns one (zero is success) into an error.
fn win32_result(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(status as i32)) }
}

/// Two connected ends, for tests.
#[cfg(test)]
pub fn pair() -> io::Result<(Stream, Stream)> {
    let id = crate::util::new_id()?;
    let dir = std::env::temp_dir();
    let socket = dir.join(format!("{id}.sock"));
    let staging = dir.join(format!("{id}.sock.new"));
    let listener = Listener::bind(&staging, &socket)?;
    let client = connect(&socket, Duration::from_secs(10))?;
    let server = listener
        .accept(Duration::from_secs(10))?
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no client connected"))?;
    Ok((server, client))
}
