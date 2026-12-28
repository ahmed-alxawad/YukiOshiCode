// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/token.rs),
// Apache License 2.0. Changes: the token has no restricting SIDs and runs at low integrity
// instead; handles and SIDs are owned types.

//! The command's token: the user's, without administrator rights and privileges, at low
//! integrity. See `label.rs` for what that blocks.

use super::label;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use std::ffi::OsStr;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::io::FromRawHandle;
use std::os::windows::io::OwnedHandle;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::ACL;
use windows_sys::Win32::Security::AdjustTokenPrivileges;
use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows_sys::Win32::Security::Authorization::EXPLICIT_ACCESS_W;
use windows_sys::Win32::Security::Authorization::GRANT_ACCESS;
use windows_sys::Win32::Security::Authorization::SetEntriesInAclW;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_SID;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_UNKNOWN;
use windows_sys::Win32::Security::Authorization::TRUSTEE_W;
use windows_sys::Win32::Security::CreateRestrictedToken;
use windows_sys::Win32::Security::DISABLE_MAX_PRIVILEGE;
use windows_sys::Win32::Security::GetLengthSid;
use windows_sys::Win32::Security::GetTokenInformation;
use windows_sys::Win32::Security::LUA_TOKEN;
use windows_sys::Win32::Security::LookupPrivilegeValueW;
use windows_sys::Win32::Security::SID_AND_ATTRIBUTES;
use windows_sys::Win32::Security::SetTokenInformation;
use windows_sys::Win32::Security::TOKEN_ADJUST_DEFAULT;
use windows_sys::Win32::Security::TOKEN_ADJUST_PRIVILEGES;
use windows_sys::Win32::Security::TOKEN_ADJUST_SESSIONID;
use windows_sys::Win32::Security::TOKEN_ASSIGN_PRIMARY;
use windows_sys::Win32::Security::TOKEN_DEFAULT_DACL;
use windows_sys::Win32::Security::TOKEN_DUPLICATE;
use windows_sys::Win32::Security::TOKEN_GROUPS;
use windows_sys::Win32::Security::TOKEN_MANDATORY_LABEL;
use windows_sys::Win32::Security::TOKEN_MANDATORY_POLICY;
use windows_sys::Win32::Security::TOKEN_MANDATORY_POLICY_NO_WRITE_UP;
use windows_sys::Win32::Security::TOKEN_PRIVILEGES;
use windows_sys::Win32::Security::TOKEN_QUERY;
use windows_sys::Win32::Security::TokenDefaultDacl;
use windows_sys::Win32::Security::TokenGroups;
use windows_sys::Win32::Security::TokenIntegrityLevel;
use windows_sys::Win32::Security::TokenMandatoryPolicy;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::Threading::OpenProcessToken;

const GENERIC_ALL: u32 = 0x1000_0000;
const SE_GROUP_INTEGRITY: u32 = 0x20;
const SE_GROUP_LOGON_ID: u32 = 0xC000_0000;
const SE_PRIVILEGE_ENABLED: u32 = 0x2;

pub fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// Turns a Win32 "zero means failed" result into an error that names the call.
pub fn check(ok: i32, call: &str) -> Result<()> {
    ensure!(ok != 0, "{call} failed: {}", std::io::Error::last_os_error());
    Ok(())
}

/// A SID allocated by Windows.
pub struct Sid(*mut c_void);

impl Sid {
    pub fn parse(text: &str) -> Result<Self> {
        let mut sid = std::ptr::null_mut();
        // SAFETY: the string is NUL terminated and `sid` receives a LocalAlloc'd SID.
        let ok = unsafe { ConvertStringSidToSidW(wide(OsStr::new(text)).as_ptr(), &mut sid) };
        check(ok, "ConvertStringSidToSidW")?;
        Ok(Self(sid))
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSidToSidW.
        unsafe { LocalFree(self.0) };
    }
}

fn own_token() -> Result<OwnedHandle> {
    let access = TOKEN_DUPLICATE
        | TOKEN_QUERY
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID
        | TOKEN_ADJUST_PRIVILEGES;
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle of this process is always valid.
    check(
        unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) },
        "OpenProcessToken",
    )?;
    // SAFETY: the call succeeded, so the handle is ours.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The SID of this logon session, as an owned copy of the token's group list and a pointer
/// into it.
pub struct LogonSid {
    _groups: Vec<u64>,
    sid: *mut c_void,
}

impl LogonSid {
    pub fn current() -> Result<Self> {
        Self::of(&own_token()?)
    }

    fn of(token: &OwnedHandle) -> Result<Self> {
        let token = token.as_raw_handle();
        let mut size = 0;
        // SAFETY: a null buffer only asks for the size.
        unsafe { GetTokenInformation(token, TokenGroups, std::ptr::null_mut(), 0, &mut size) };
        // u64 gives the alignment TOKEN_GROUPS needs.
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer holds at least `size` bytes.
        let ok = unsafe {
            GetTokenInformation(token, TokenGroups, buffer.as_mut_ptr().cast(), size, &mut size)
        };
        check(ok, "GetTokenInformation(TokenGroups)")?;
        // SAFETY: Windows filled the buffer with a TOKEN_GROUPS and `GroupCount` entries.
        let sid = unsafe {
            let groups = buffer.as_ptr().cast::<TOKEN_GROUPS>();
            std::slice::from_raw_parts(
                (&raw const (*groups).Groups).cast::<SID_AND_ATTRIBUTES>(),
                (*groups).GroupCount as usize,
            )
            .iter()
            .find(|group| group.Attributes & SE_GROUP_LOGON_ID == SE_GROUP_LOGON_ID)
            .map(|group| group.Sid)
        };
        let sid = sid.context("this process has no logon session SID")?;
        Ok(Self { _groups: buffer, sid })
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.sid
    }
}

/// An allow entry for a new permission list.
pub fn allow(sid: *mut c_void, access: u32) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    }
}

/// A copy of this process's token for the command.
pub fn low_integrity() -> Result<OwnedHandle> {
    let base = own_token()?;
    let logon = LogonSid::of(&base)?;
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: no SIDs or privileges are passed.
    let ok = unsafe {
        CreateRestrictedToken(
            base.as_raw_handle(),
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut token,
        )
    };
    check(ok, "CreateRestrictedToken")?;
    // SAFETY: the call succeeded, so the handle is ours.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    set_default_permissions(&token, &logon)?;
    lower_integrity(&token)?;
    // Without it the command could not walk through folders to reach a file.
    enable_privilege(&token, "SeChangeNotifyPrivilege")?;
    Ok(token)
}

/// Permissions for the pipes, processes and other objects the command creates. An elevated
/// user's default ones name the administrators, whom the command's token no longer counts.
fn set_default_permissions(token: &OwnedHandle, logon: &LogonSid) -> Result<()> {
    let entries = [allow(logon.as_ptr(), GENERIC_ALL)];
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: the entries point to SIDs that outlive the call.
    let code = unsafe {
        SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), std::ptr::null(), &mut dacl)
    };
    ensure!(code == 0, "SetEntriesInAclW failed: {code}");
    let info = TOKEN_DEFAULT_DACL { DefaultDacl: dacl };
    // SAFETY: `info` is a valid TOKEN_DEFAULT_DACL of the stated size.
    let ok = unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            TokenDefaultDacl,
            (&raw const info).cast(),
            size_of::<TOKEN_DEFAULT_DACL>() as u32,
        )
    };
    let result = check(ok, "SetTokenInformation(TokenDefaultDacl)");
    // SAFETY: allocated by SetEntriesInAclW; the token keeps its own copy.
    unsafe { LocalFree(dacl.cast()) };
    result
}

/// Runs the command below everything that carries no label, see `label.rs`.
fn lower_integrity(token: &OwnedHandle) -> Result<()> {
    let level = label::level_sid()?;
    let info = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES { Sid: level.as_ptr(), Attributes: SE_GROUP_INTEGRITY },
    };
    // SAFETY: `info` and the SID it points to are alive for the call.
    let ok = unsafe {
        SetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            (&raw const info).cast(),
            size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(level.as_ptr()),
        )
    };
    check(ok, "SetTokenInformation(TokenIntegrityLevel)")?;
    let mut policy = TOKEN_MANDATORY_POLICY { Policy: 0 };
    let mut size = 0;
    // SAFETY: `policy` has the stated size.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenMandatoryPolicy,
            (&raw mut policy).cast(),
            size_of::<TOKEN_MANDATORY_POLICY>() as u32,
            &mut size,
        )
    };
    check(ok, "GetTokenInformation(TokenMandatoryPolicy)")?;
    ensure!(
        policy.Policy & TOKEN_MANDATORY_POLICY_NO_WRITE_UP != 0,
        "Windows does not enforce integrity levels for this account, so writing cannot be limited"
    );
    Ok(())
}

fn enable_privilege(token: &OwnedHandle, name: &str) -> Result<()> {
    // SAFETY: zero is a valid value of this plain C struct.
    let mut privileges: TOKEN_PRIVILEGES = unsafe { std::mem::zeroed() };
    privileges.PrivilegeCount = 1;
    privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
    // SAFETY: the name is NUL terminated and the LUID is a valid out pointer.
    let ok = unsafe {
        LookupPrivilegeValueW(
            std::ptr::null(),
            wide(OsStr::new(name)).as_ptr(),
            &mut privileges.Privileges[0].Luid,
        )
    };
    check(ok, "LookupPrivilegeValueW")?;
    // SAFETY: `privileges` is complete; the previous state is not requested.
    let ok = unsafe {
        AdjustTokenPrivileges(
            token.as_raw_handle(),
            0,
            &privileges,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    check(ok, "AdjustTokenPrivileges")?;
    // The call also "succeeds" when it could not assign the privilege.
    let error = std::io::Error::last_os_error();
    ensure!(error.raw_os_error() == Some(0), "cannot enable {name}: {error}");
    Ok(())
}
