// Parts of this file are adapted from herdr-core, crates/herdr-core/src/platform/windows.rs, at
// commit b7a5ad18f4c96ed49d1242d7aa43dc07abfde70e, licensed under the Apache License 2.0. The
// SDDL building and the owner SID lookup were taken over. Changed: the descriptor is built from
// any SDDL text, and the code is shared by the transport and the terminal crate.
//
//! Windows security: descriptors that name one account, and the account of this process. The
//! transport and the terminal holders use them for their named pipes and folders.

use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    ptr::null_mut,
};

use crate::integrity::Ace;

use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACL,
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        FreeSid, GetAce, GetSecurityDescriptorDacl, GetSecurityDescriptorSacl, GetSidSubAuthority,
        GetSidSubAuthorityCount, GetTokenInformation,
        Isolation::DeriveAppContainerSidFromAppContainerName,
        OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_APPCONTAINER_INFORMATION,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenAppContainerSid, TokenIntegrityLevel,
        TokenIsAppContainer, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::GetNamedPipeClientProcessId,
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

/// The pipe's security descriptor. It names this account only.
pub struct AccountSecurity(*mut c_void);

// SAFETY: the descriptor is written once, when it is made, and only read afterwards. It is freed
// once, when the owner is dropped, which happens after every instance that uses it is gone.
unsafe impl Send for AccountSecurity {}

impl AccountSecurity {
    /// The descriptor that names only `sid`, with full access and no inheritance. Its label is
    /// medium integrity with no read up and no write up, so a command at low integrity (a sandboxed
    /// one) cannot open it, whatever the permission list says.
    pub fn for_account(sid: &str) -> io::Result<Self> {
        // "D:P" protects it against inheritance, and only this account's SID gets access. No
        // SYSTEM and no Everyone entry.
        // The owner is set to the account, whatever the token's default owner is: a client checks it.
        Self::from_sddl(&format!("O:{sid}D:P(A;;GA;;;{sid})S:(ML;;NRNW;;;ME)"))
    }

    /// The descriptor of one job's pipe: this account, and the job's own AppContainer, which may read
    /// and write but not make instances of the pipe (0x12019b). The label lets the container, which
    /// runs at low integrity, write to it.
    pub fn for_job(sid: &str, packages: &[String]) -> io::Result<Self> {
        let containers: String =
            packages.iter().map(|package| format!("(A;;0x12019b;;;{package})")).collect();
        Self::from_sddl(&format!("O:{sid}D:P(A;;GA;;;{sid}){containers}S:(ML;;NW;;;LW)"))
    }

    /// A descriptor from SDDL text, such as `D:P(A;;GA;;;<sid>)`.
    pub fn from_sddl(sddl: &str) -> io::Result<Self> {
        let sddl: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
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

    /// The permission list of the descriptor. It lives as long as `self`.
    pub fn dacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut dacl = null_mut();
        // SAFETY: the descriptor is valid while `self` lives, and the out pointers are valid locals.
        check(unsafe {
            GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut defaulted)
        })?;
        if present == 0 {
            return Err(io::Error::other("the security descriptor has no permission list"));
        }
        Ok(dacl)
    }

    /// The system access list of the descriptor, which holds the integrity label. It lives as
    /// long as `self`.
    pub fn sacl(&self) -> io::Result<*mut ACL> {
        let (mut present, mut defaulted) = (0, 0);
        let mut sacl = null_mut();
        // SAFETY: the descriptor is valid while `self` lives, and the out pointers are valid locals.
        check(unsafe {
            GetSecurityDescriptorSacl(self.0, &mut present, &mut sacl, &mut defaulted)
        })?;
        if present == 0 {
            return Err(io::Error::other("the security descriptor has no integrity label"));
        }
        Ok(sacl)
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn dacl_entries(&self) -> io::Result<Vec<Ace>> {
        // SAFETY: the list lies in the descriptor, which lives while `self` does.
        unsafe { acl_entries(self.dacl()?) }
    }
}

impl Drop for AccountSecurity {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from ConvertStringSecurityDescriptor... and is freed once.
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn check(ok: i32) -> io::Result<()> {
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

/// The entries of a permission list. An entry of a kind other than allow or deny has no SID here,
/// so that no check takes it for one of the accounts it expects.
/// # Safety
/// `acl` must be null or point to a permission list that stays allocated for the call.
pub unsafe fn acl_entries(acl: *const ACL) -> io::Result<Vec<Ace>> {
    if acl.is_null() {
        return Err(io::Error::other("there is no permission list: everyone has access"));
    }
    // SAFETY: a non-null list from the system starts with its header.
    let count = unsafe { (*acl).AceCount };
    let mut entries = Vec::with_capacity(usize::from(count));
    for index in 0..u32::from(count) {
        let mut ace = null_mut();
        // SAFETY: `index` is below the count of the list, and `ace` is a valid out pointer.
        check(unsafe { GetAce(acl, index, &mut ace) })?;
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: every entry starts with a header; allow (0) and deny (1) entries share the layout.
        let (kind, flags) = unsafe { ((*ace).Header.AceType, (*ace).Header.AceFlags) };
        let (mask, sid) = if kind <= 1 {
            // SAFETY: the entry is an allow or deny entry, whose SID starts at `SidStart`.
            unsafe { ((*ace).Mask, sid_text((&raw mut (*ace).SidStart).cast())?) }
        } else {
            (0, String::new())
        };
        entries.push(Ace { allow: kind == 0, flags, mask, sid });
    }
    Ok(entries)
}

/// The text form of the user SID in a token.
pub(crate) fn user_sid_text(token: HANDLE) -> io::Result<String> {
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

pub fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = null_mut();
    // SAFETY: the pseudo handle needs no closing. The token is closed by OwnedHandle below.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: the handle was just opened and nothing else owns it.
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    user_sid_text(token.as_raw_handle())
}

/// The process id of the client at the other end of a pipe; `pipe` is the server's end.
pub fn client_pid(pipe: &impl AsRawHandle) -> io::Result<u32> {
    let mut pid = 0u32;
    // SAFETY: the handle is open while the borrowed `pipe` lives, and `pid` is a valid out pointer.
    check(unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle() as HANDLE, &mut pid) })?;
    Ok(pid)
}

/// The SID, as text, of the AppContainer with this name. The profile need not exist.
pub fn package_sid(name: &str) -> io::Result<String> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut sid = null_mut();
    // SAFETY: the name is NUL terminated; the SID is freed below.
    let code = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
    if code < 0 {
        return Err(io::Error::other(format!("cannot derive the container SID: {code:#x}")));
    }
    // SAFETY: the SID was just derived and is freed after this.
    let text = unsafe { sid_text(sid) };
    // SAFETY: the SID comes from the call above and is freed once.
    unsafe { FreeSid(sid) };
    text
}

/// # Safety
/// `sid` must point to a valid SID that stays allocated for the call.
pub unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: `sid` is a valid SID that lives for the call.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let sid = wide_to_string(text);
    // SAFETY: `text` was allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

/// Whether a process may use one job's pipe: a normal program of this account (`process_may_talk`),
/// or a program of this account inside one of exactly the job's containers.
pub fn process_is_job_client(pid: u32, own_sid: &str, packages: &[String]) -> io::Result<bool> {
    if process_may_talk(pid, own_sid)? {
        return Ok(true);
    }
    let token = process_token(pid)?;
    let token = token.as_raw_handle() as HANDLE;
    if user_sid_text(token)? != own_sid || !is_app_container(token)? {
        return Ok(false);
    }
    let mut needed = 0u32;
    // SAFETY: a null buffer of length 0 only asks for the size.
    unsafe { GetTokenInformation(token, TokenAppContainerSid, null_mut(), 0, &mut needed) };
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: the buffer is at least `needed` bytes long.
    check(unsafe {
        GetTokenInformation(
            token,
            TokenAppContainerSid,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    })?;
    // SAFETY: the buffer holds the information the token gave us; its SID lives inside the buffer.
    let sid =
        unsafe { (*buffer.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer };
    // SAFETY: a non-null SID from the token, which is still allocated.
    Ok(!sid.is_null() && packages.contains(&unsafe { sid_text(sid) }?))
}

/// Opens a job's pipe for reading and writing without asking for the right to make instances of it,
/// which a plain write access includes and the job's container does not have. The handle is for
/// overlapped use.
pub fn open_job_pipe(name: &str) -> io::Result<OwnedHandle> {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: the name is NUL terminated; no security attributes and no template are passed.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0x0012_019b,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            // The server may read who the client is, and may not act as it.
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle as RawHandle) };
    require_own_pipe(&handle)?;
    Ok(handle)
}

/// Refuses a pipe that another account made, before anything is sent over it: someone who made the
/// name first would otherwise receive the job's secret. The pipe's owner is read from the pipe
/// itself, which also works from inside an AppContainer, where the server's process cannot be opened.
pub fn require_own_pipe(pipe: &impl AsRawHandle) -> io::Result<()> {
    let mut owner: PSID = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open while `pipe` lives; only the owner is asked for, and the returned
    // descriptor, which holds the owner SID, is freed below.
    let code = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle() as HANDLE,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: the owner lies in the descriptor, which is still allocated.
    let owner = unsafe { sid_text(owner) };
    // SAFETY: the descriptor was allocated by GetSecurityInfo with LocalAlloc and is freed once.
    unsafe { LocalFree(descriptor) };
    if owner? != current_user_sid()? {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the pipe belongs to another account: nothing was sent to it",
        ));
    }
    Ok(())
}

/// The token of a process, for queries.
fn process_token(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: opening a process by id has no preconditions; the handle is closed by OwnedHandle.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just opened and nothing else owns it.
    let process = unsafe { OwnedHandle::from_raw_handle(process as RawHandle) };
    let mut token: HANDLE = null_mut();
    // SAFETY: the process handle is open, and `token` is a valid out pointer.
    check(unsafe { OpenProcessToken(process.as_raw_handle() as HANDLE, TOKEN_QUERY, &mut token) })?;
    // SAFETY: the token handle was just opened and nothing else owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(token as RawHandle) })
}

/// Whether a process may use this account's pipes and folders: it runs as `own_sid`, at medium
/// integrity or higher, and is not an AppContainer. The label on the pipe already refuses a
/// sandboxed command at low integrity; this is the second check, on the connected process itself.
pub fn process_may_talk(pid: u32, own_sid: &str) -> io::Result<bool> {
    let token = process_token(pid)?;
    let token = token.as_raw_handle() as HANDLE;
    Ok(user_sid_text(token)? == own_sid
        && integrity_rid(token)? >= MEDIUM_INTEGRITY_RID
        && !is_app_container(token)?)
}

/// The relative id of medium integrity: a normal program runs at it, a sandboxed one below.
const MEDIUM_INTEGRITY_RID: u32 = 0x2000;

/// The relative id of the integrity level of a token: 0x1000 low, 0x2000 medium, 0x3000 high.
fn integrity_rid(token: HANDLE) -> io::Result<u32> {
    let mut needed = 0u32;
    // SAFETY: a null buffer of length 0 only asks for the size.
    unsafe { GetTokenInformation(token, TokenIntegrityLevel, null_mut(), 0, &mut needed) };
    // A usize vector keeps the label aligned, as with the user SID.
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: the buffer is at least `needed` bytes long.
    check(unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    })?;
    // SAFETY: the buffer holds the label the token gave us, and the SID lives inside the buffer.
    let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid };
    // SAFETY: `sid` is a valid SID from the label.
    let count = unsafe { *GetSidSubAuthorityCount(sid) };
    if count == 0 {
        return Err(io::Error::other("the integrity level has no relative id"));
    }
    // SAFETY: the last sub-authority exists, as the count was checked above.
    Ok(unsafe { *GetSidSubAuthority(sid, u32::from(count) - 1) })
}

fn is_app_container(token: HANDLE) -> io::Result<bool> {
    let mut value = 0u32;
    let mut needed = 0u32;
    // SAFETY: `value` is a u32, as TokenIsAppContainer returns, and its size is passed.
    check(unsafe {
        GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&raw mut value).cast(),
            std::mem::size_of::<u32>() as u32,
            &mut needed,
        )
    })?;
    Ok(value != 0)
}
