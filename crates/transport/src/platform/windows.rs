// Parts of this file are adapted from herdr-core, crates/herdr-core/src/platform/windows.rs, at
// commit b7a5ad18f4c96ed49d1242d7aa43dc07abfde70e, licensed under the Apache License 2.0. The
// SDDL building and the owner SID lookup were taken over. Changed: the pipe grants only this
// account (no SYSTEM entry, no integrity label), and each caller's account is checked on connect.
//
//! Windows named pipes. The pipe's permission list names this account only, so a sandboxed command
//! running under a restricted token of the same user cannot open it, and remote clients are refused.
//! A caller whose account cannot be read, or differs, is dropped without a reply.

use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    path::Path,
    ptr::null_mut,
    sync::Arc,
};

use tokio::{
    io::{ReadHalf, WriteHalf},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::watch,
    task::{JoinHandle, JoinSet},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

use crate::{
    TransportError,
    connection::{self, Context, resume_panics, stopped},
    peer,
};

/// The pipe's security descriptor. It names this account only.
struct PipeSecurity(*mut c_void);

// SAFETY: the descriptor is written once, when it is made, and only read afterwards. It is freed
// once, when the owner is dropped, which happens after every instance that uses it is gone.
unsafe impl Send for PipeSecurity {}

impl PipeSecurity {
    fn for_account(sid: &str) -> io::Result<Self> {
        // An explicit list: "D:P" protects it against inheritance, and only this account's SID
        // gets access. No SYSTEM and no Everyone entry.
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{sid})").encode_utf16().chain(Some(0)).collect();
        let mut descriptor = null_mut();
        // SAFETY: `sddl` is a NUL-terminated wide string that lives for the call.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        })?;
        Ok(Self(descriptor))
    }

    fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    /// The permission list as text, the way the system reports it.
    #[cfg(test)]
    fn dacl_text(&self) -> io::Result<String> {
        let mut text: *mut u16 = null_mut();
        // SAFETY: the descriptor is valid while `self` lives. The text is freed below.
        check(unsafe {
            windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW(
                self.0,
                SDDL_REVISION_1,
                windows_sys::Win32::Security::DACL_SECURITY_INFORMATION,
                &mut text,
                null_mut(),
            )
        })?;
        let value = wide_to_string(text);
        // SAFETY: `text` was allocated by the call above with LocalAlloc.
        unsafe { LocalFree(text.cast()) };
        Ok(value)
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from ConvertStringSecurityDescriptor... and is freed once.
        unsafe { LocalFree(self.0) };
    }
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn wide_to_string(text: *const u16) -> String {
    let mut len = 0;
    // SAFETY: `text` is a NUL-terminated wide string from the system, so the scan stops in bounds.
    unsafe {
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

/// The text form of the user SID in a token.
fn user_sid_text(token: HANDLE) -> io::Result<String> {
    let mut needed = 0u32;
    // SAFETY: a null buffer of length 0 only asks for the size.
    unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed) };
    // The buffer holds a TOKEN_USER followed by the SID it points to. A usize vector keeps it aligned.
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: the buffer is at least `needed` bytes long.
    check(unsafe {
        GetTokenInformation(token, TokenUser, buffer.as_mut_ptr().cast(), needed, &mut needed)
    })?;
    let user = buffer.as_ptr().cast::<TOKEN_USER>();
    let mut text: *mut u16 = null_mut();
    // SAFETY: `user` points into `buffer`, which holds the SID the token gave us.
    check(unsafe { ConvertSidToStringSidW((*user).User.Sid, &mut text) })?;
    let sid = wide_to_string(text);
    // SAFETY: `text` was allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle needs no closing. The token is closed by OwnedHandle below.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the handle was just opened and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    user_sid_text(token.as_raw_handle())
}

fn client_user_sid(pid: u32) -> io::Result<String> {
    // SAFETY: opening a process by id has no preconditions.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    let mut token: HANDLE = null_mut();
    check(unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the handle was just opened and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    user_sid_text(token.as_raw_handle())
}

/// The caller's process id, if the caller is this account. `None` when the caller cannot be read
/// or belongs to another account, which means it is refused.
fn same_account_pid(pipe: &NamedPipeServer, own_sid: &str) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: the handle belongs to the pipe, and the pointer is valid for a u32.
    check(unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle() as HANDLE, &mut pid) }).ok()?;
    (client_user_sid(pid).ok()? == own_sid).then_some(pid)
}

fn pipe_name(path: &Path) -> io::Result<String> {
    let name = path.file_name().and_then(|name| name.to_str()).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "the endpoint needs a file name")
    })?;
    Ok(format!(r"\\.\pipe\{name}"))
}

fn create_instance(
    name: &str,
    security: &PipeSecurity,
    first: bool,
) -> io::Result<NamedPipeServer> {
    let mut options = ServerOptions::new();
    options.first_pipe_instance(first).reject_remote_clients(true);
    let mut attributes = security.attributes();
    // SAFETY: `attributes` and the descriptor it points to live for the call, and the system copies
    // the descriptor when the pipe is created.
    unsafe {
        options.create_with_security_attributes_raw(
            name,
            (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
        )
    }
}

pub(crate) async fn serve(
    path: &Path,
    ctx: Arc<Context>,
    stop: watch::Receiver<bool>,
) -> Result<JoinHandle<Result<(), TransportError>>, TransportError> {
    let name = pipe_name(path)?;
    let own_sid = current_user_sid()?;
    let security = PipeSecurity::for_account(&own_sid)?;
    // With first_pipe_instance, a name that is already in use fails with access denied.
    let first = create_instance(&name, &security, true).map_err(|error| {
        if error.kind() == io::ErrorKind::PermissionDenied {
            TransportError::AlreadyRunning(path.to_path_buf())
        } else {
            TransportError::Io(error)
        }
    })?;
    Ok(tokio::spawn(accept_loop(name, security, own_sid, first, ctx, stop)))
}

async fn accept_loop(
    name: String,
    security: PipeSecurity,
    own_sid: String,
    mut server: NamedPipeServer,
    ctx: Arc<Context>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), TransportError> {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut stop) => break,
            Some(joined) = connections.join_next(), if !connections.is_empty() => resume_panics(joined),
            connected = server.connect() => {
                // The next instance exists before this one is handed over, so a client never finds
                // no pipe to open.
                let next = create_instance(&name, &security, false)?;
                let current = std::mem::replace(&mut server, next);
                if connected.is_ok() {
                    admit(current, &own_sid, &ctx, &stop, &mut connections);
                }
            }
        }
    }
    while let Some(joined) = connections.join_next().await {
        resume_panics(joined);
    }
    Ok(())
}

fn admit(
    pipe: NamedPipeServer,
    own_sid: &str,
    ctx: &Arc<Context>,
    stop: &watch::Receiver<bool>,
    connections: &mut JoinSet<()>,
) {
    let Some(pid) = same_account_pid(&pipe, own_sid) else {
        return;
    };
    if connections.len() >= ctx.limits.connections {
        // Best effort: a new pipe has room for this one short line.
        let _ = pipe.try_write(&connection::too_many_clients_line(ctx.limits.connections));
        return;
    }
    let (reader, writer): (ReadHalf<NamedPipeServer>, WriteHalf<NamedPipeServer>) =
        tokio::io::split(pipe);
    connections.spawn(connection::run(
        reader,
        writer,
        peer::caller(Some(pid), ctx.members.as_deref()),
        ctx.clone(),
        stop.clone(),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pipe must name this account and nobody else: no SYSTEM, Everyone, Authenticated Users or
    /// the logon session. A sandboxed command has those SIDs in its restricted token.
    #[test]
    fn pipe_permissions_name_only_this_account() {
        let own = current_user_sid().expect("own SID reads");
        let security = PipeSecurity::for_account(&own).expect("descriptor builds");
        let text = security.dacl_text().expect("descriptor reads back");
        assert_eq!(text.matches('(').count(), 1, "exactly one access entry: {text}");
        assert!(text.contains(&format!(";;;{own})")), "entry names this account: {text}");
    }
}
