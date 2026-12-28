//! Reads the object directory of the session for MSYS runtimes that programs outside the sandbox
//! made. Such a runtime is a directory object at medium integrity that the sandbox cannot write
//! to, so MSYS programs inside fail with "NtCreateDirectoryObject ... 0xC0000022" until the
//! outside program ends. The decision is in msys_check.rs.

use crate::msys_check::MAX_ENTRIES;
use crate::msys_check::Outcome;
use crate::msys_check::decide;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::io::FromRawHandle;
use std::os::windows::io::OwnedHandle;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::NtOpenDirectoryObject;
use windows_sys::Wdk::Storage::FileSystem::NtQueryDirectoryObject;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Foundation::NTSTATUS;
use windows_sys::Win32::Foundation::STATUS_ACCESS_DENIED;
use windows_sys::Win32::Foundation::STATUS_NO_MORE_ENTRIES;
use windows_sys::Win32::Foundation::UNICODE_STRING;
use windows_sys::Win32::Security::ImpersonateLoggedOnUser;
use windows_sys::Win32::Security::RevertToSelf;

const SESSION_OBJECTS: &str = r"\BaseNamedObjects";
const DIRECTORY_QUERY: u32 = 0x0001;
const DIRECTORY_CREATE_OBJECT: u32 = 0x0004;

/// One entry of an object directory, as NtQueryDirectoryObject writes it.
#[repr(C)]
struct DirectoryEntry {
    name: UNICODE_STRING,
    type_name: UNICODE_STRING,
}

/// Whether an MSYS runtime made outside the sandbox is running. An error means the check could
/// not be completed.
pub fn check() -> Result<Outcome> {
    let directory = open_directory(SESSION_OBJECTS, DIRECTORY_QUERY)
        .map_err(|status| anyhow!("cannot open {SESSION_OBJECTS}: status {status:#x}"))?;
    // The position in the listing must survive from one call to the next.
    let mut context = 0u32;
    let mut first_call = true;
    let next_name = || {
        let name = next_entry_name(&directory, &mut context, first_call);
        first_call = false;
        name
    };
    decide(MAX_ENTRIES, next_name, is_writable)
}

/// Runs `check` as the given token, so that the access tests are those of the sandboxed command.
/// The thread reverts to its own token when the check ends.
pub fn check_as(token: &OwnedHandle) -> Result<Outcome> {
    // SAFETY: the handle stays open until the end of this call; the thread is reverted below.
    if unsafe { ImpersonateLoggedOnUser(token.as_raw_handle() as HANDLE) } == 0 {
        bail!("cannot act as the command's token: {}", std::io::Error::last_os_error());
    }
    let outcome = check();
    // SAFETY: this thread was impersonating above; reverting restores its own token.
    unsafe { RevertToSelf() };
    outcome
}

/// True when the sandbox can write to the directory, false when access is denied.
fn is_writable(name: &str) -> Result<bool> {
    let path = format!(r"{SESSION_OBJECTS}\{name}");
    match open_directory(&path, DIRECTORY_CREATE_OBJECT) {
        Ok(_) => Ok(true),
        Err(status) if status == STATUS_ACCESS_DENIED => Ok(false),
        Err(status) => bail!("cannot check {path}: status {status:#x}"),
    }
}

/// Opens an object directory by its object-namespace path. A failure is the NTSTATUS code.
fn open_directory(path: &str, access: u32) -> std::result::Result<OwnedHandle, NTSTATUS> {
    let mut wide: Vec<u16> = path.encode_utf16().collect();
    let length = u16::try_from(wide.len() * 2).unwrap_or(u16::MAX);
    let name = UNICODE_STRING { Length: length, MaximumLength: length, Buffer: wide.as_mut_ptr() };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: std::ptr::null_mut(),
        ObjectName: &name,
        Attributes: 0,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: the name and the attributes outlive the call, and the handle is written only on
    // success.
    let status = unsafe { NtOpenDirectoryObject(&mut handle, access, &attributes) };
    if status < 0 {
        return Err(status);
    }
    // SAFETY: NtOpenDirectoryObject succeeded, so the handle is open and owned by nobody else.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The next entry's name, or None at the end of the directory. `context` carries the position.
fn next_entry_name(
    directory: &OwnedHandle,
    context: &mut u32,
    restart: bool,
) -> Result<Option<String>> {
    // Word-aligned, so that an entry can be read in place. Holds one entry and its name.
    let mut buffer = vec![0usize; 512];
    let bytes = (buffer.len() * size_of::<usize>()) as u32;
    let mut returned = 0u32;
    // SAFETY: the handle is open, and the buffer is large enough for one entry and its name.
    let status = unsafe {
        NtQueryDirectoryObject(
            directory.as_raw_handle() as HANDLE,
            buffer.as_mut_ptr().cast(),
            bytes,
            true,
            restart,
            context,
            &mut returned,
        )
    };
    if status == STATUS_NO_MORE_ENTRIES {
        return Ok(None);
    }
    if status < 0 {
        bail!("cannot list {SESSION_OBJECTS}: status {status:#x}");
    }
    // SAFETY: a successful call wrote one entry at the start of the buffer, and its name points
    // into the same buffer.
    let entry = unsafe { &*buffer.as_ptr().cast::<DirectoryEntry>() };
    // SAFETY: as above.
    let name = unsafe { unicode_to_string(&entry.name) }
        .ok_or_else(|| anyhow!("an object name in {SESSION_OBJECTS} is not valid"))?;
    Ok(Some(name))
}

/// # Safety
/// The string must point to `Length` bytes of UTF-16 that stay valid during the call.
unsafe fn unicode_to_string(text: &UNICODE_STRING) -> Option<String> {
    let units = usize::from(text.Length) / 2;
    // SAFETY: the caller guarantees the buffer holds `units` UTF-16 units.
    let slice = unsafe { std::slice::from_raw_parts(text.Buffer, units) };
    OsString::from_wide(slice).into_string().ok()
}
