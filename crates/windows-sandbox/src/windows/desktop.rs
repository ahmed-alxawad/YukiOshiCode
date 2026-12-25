// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/desktop.rs),
// Apache License 2.0. Changes: one desktop per run, without sharing between runs.

//! A desktop of its own. Processes on the same desktop can send each other keystrokes and
//! window messages, so on the user's desktop the command could drive unsandboxed programs.

use super::label;
use super::token::LogonSid;
use super::token::allow;
use super::token::check;
use super::token::wide;
use anyhow::Result;
use anyhow::ensure;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::ACL;
use windows_sys::Win32::Security::Authorization::SE_WINDOW_OBJECT;
use windows_sys::Win32::Security::Authorization::SetEntriesInAclW;
use windows_sys::Win32::Security::Authorization::SetSecurityInfo;
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::System::StationsAndDesktops::CloseDesktop;
use windows_sys::Win32::System::StationsAndDesktops::CreateDesktopW;
use windows_sys::Win32::System::StationsAndDesktops::GetProcessWindowStation;
use windows_sys::Win32::System::StationsAndDesktops::GetUserObjectInformationW;
use windows_sys::Win32::System::StationsAndDesktops::HDESK;
use windows_sys::Win32::System::StationsAndDesktops::UOI_NAME;

/// All desktop rights plus delete, read and change permissions, and change owner.
const DESKTOP_ALL_ACCESS: u32 = 0x000F_01FF;

pub struct PrivateDesktop {
    handle: HDESK,
    /// "station\desktop", NUL terminated, for STARTUPINFOW.
    pub startup_name: Vec<u16>,
}

impl PrivateDesktop {
    pub fn create() -> Result<Self> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let name = format!("YukiOshiSandbox-{}-{unique:x}", std::process::id());
        let wide_name = wide(name.as_ref());
        // SAFETY: the name is NUL terminated; no security attributes are passed.
        let handle = unsafe {
            CreateDesktopW(
                wide_name.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                DESKTOP_ALL_ACCESS,
                std::ptr::null(),
            )
        };
        ensure!(!handle.is_null(), "CreateDesktopW failed: {}", std::io::Error::last_os_error());
        let mut desktop = Self { handle, startup_name: Vec::new() };
        desktop.startup_name = wide(format!("{}\\{name}", window_station()?.display()).as_ref());
        desktop.restrict_to_this_logon()?;
        Ok(desktop)
    }

    fn restrict_to_this_logon(&self) -> Result<()> {
        let logon = LogonSid::current()?;
        let entry = allow(logon.as_ptr(), DESKTOP_ALL_ACCESS);
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: the entry points to a SID that outlives the call.
        let code = unsafe { SetEntriesInAclW(1, &entry, std::ptr::null(), &mut dacl) };
        ensure!(code == 0, "SetEntriesInAclW failed: {code}");
        // SAFETY: the desktop handle is open and `dacl` is valid.
        let code = unsafe {
            SetSecurityInfo(
                self.handle as HANDLE,
                SE_WINDOW_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        // SAFETY: allocated by SetEntriesInAclW.
        unsafe { LocalFree(dacl.cast()) };
        ensure!(code == 0, "cannot set the desktop permissions: error {code}");
        // The command's processes could not connect to a desktop above their level.
        label::allow(self.handle as HANDLE, SE_WINDOW_OBJECT, "")
    }
}

impl Drop for PrivateDesktop {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateDesktopW.
        unsafe { CloseDesktop(self.handle) };
    }
}

/// Services run on another window station than the signed-in user, so ask for the name.
fn window_station() -> Result<OsString> {
    let mut name = [0u16; 256];
    let mut used = 0;
    // SAFETY: the buffer has the stated size in bytes.
    let ok = unsafe {
        GetUserObjectInformationW(
            GetProcessWindowStation() as HANDLE,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            size_of_val(&name) as u32,
            &mut used,
        )
    };
    check(ok, "GetUserObjectInformationW")?;
    let length = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
    Ok(OsString::from_wide(&name[..length]))
}
