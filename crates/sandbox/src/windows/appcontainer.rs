//! The AppContainer of one job: its profile, its package SID, and the internet capability that the
//! `full` network level adds. Windows gives these to a user without an administrator. Not yet run
//! on a Windows computer (tasks/windows-sandbox-design.md).

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    CreateWellKnownSid, FreeSid, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES,
    WinCapabilityInternetClientSid,
};
use windows_sys::core::HRESULT;

/// The attribute that turns a capability on for the SID (SE_GROUP_ENABLED).
const GROUP_ENABLED: u32 = 0x4;
/// HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS): a profile with this name is already there.
const ALREADY_EXISTS: HRESULT = 0x800700B7_u32 as HRESULT;

/// A profile name that is unique to one job: the backend's process id and the time in nanoseconds.
pub fn new_name() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("YukiOshi-{}-{nanos:x}", std::process::id())
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain([0]).collect()
}

/// A profile that exists until this value is dropped. Its package SID is what folders are granted to.
pub struct Container {
    name: Vec<u16>,
    sid: *mut c_void,
}

impl Container {
    /// Creates the profile. `internet` adds the internetClient capability, the only one given; a
    /// profile without it has no network at all. An existing profile with the same name is an error,
    /// because its capabilities would be unknown.
    pub fn create(name: &str, internet: bool) -> Result<Container, String> {
        let name_wide = wide(name);
        let mut capability_sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
        let mut capability_size = SECURITY_MAX_SID_SIZE;
        let mut capabilities = Vec::new();
        if internet {
            // SAFETY: the buffer holds the largest SID Windows makes, and the size says so.
            let ok = unsafe {
                CreateWellKnownSid(
                    WinCapabilityInternetClientSid,
                    null_mut(),
                    capability_sid.as_mut_ptr().cast(),
                    &mut capability_size,
                )
            };
            if ok == 0 {
                return Err(format!("cannot make the internet capability: error {}", last_error()));
            }
            capabilities.push(SID_AND_ATTRIBUTES {
                Sid: capability_sid.as_mut_ptr().cast(),
                Attributes: GROUP_ENABLED,
            });
        }
        let mut sid = null_mut();
        // SAFETY: the name is NUL terminated and the capability list lives across the call; the
        // profile copies what it needs, and the returned SID is freed in Drop.
        let code = unsafe {
            CreateAppContainerProfile(
                name_wide.as_ptr(),
                name_wide.as_ptr(),
                name_wide.as_ptr(),
                if capabilities.is_empty() { null() } else { capabilities.as_ptr() },
                capabilities.len() as u32,
                &mut sid,
            )
        };
        if code == ALREADY_EXISTS {
            return Err(format!("the profile {name} already exists"));
        }
        if code < 0 {
            return Err(format!("cannot create the profile {name}: {code:#x}"));
        }
        Ok(Container { name: name_wide, sid })
    }

    /// The package SID, valid until this value is dropped.
    pub fn sid(&self) -> *mut c_void {
        self.sid
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: the SID and the name come from `create`; each is released once here.
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

/// The package SID of a profile that exists, found by its name. Dropping it deletes the profile,
/// so it is used only after the grants of a crashed launcher are taken back.
pub fn sid_of(name: &str) -> Result<Container, String> {
    let name_wide = wide(name);
    let mut sid = null_mut();
    // SAFETY: the name is NUL terminated; the SID is freed by the returned value's Drop.
    let code = unsafe { DeriveAppContainerSidFromAppContainerName(name_wide.as_ptr(), &mut sid) };
    if code < 0 {
        return Err(format!("cannot find the profile {name}: {code:#x}"));
    }
    Ok(Container { name: name_wide, sid })
}

fn last_error() -> u32 {
    // SAFETY: reading the calling thread's last error has no preconditions.
    unsafe { GetLastError() }
}
