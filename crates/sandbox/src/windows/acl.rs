//! Changes the access list of one folder or file for one AppContainer, and takes the change back.
//! Written from the trial in reports/backend-2026-12/pending/appcontainer.rs; not yet run on Windows.
//!
//! Every change goes through the open handle of the path (CreateFileW, then GetSecurityInfo and
//! SetSecurityInfo on that handle), which also passes inheritable entries to what is inside a folder,
//! and takes them back the same way. (The trial restored with SetFileSecurityW, which does not
//! propagate, so it would have left the entries in place inside the folders.)
//!
//! A path-based call would follow a junction that is put in the path after the plan was checked; the
//! handle is opened on the object itself and refused unless Windows reports the planned place for it.

use std::ffi::c_void;
use std::mem::zeroed;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, REVOKE_ACCESS, SE_FILE_OBJECT,
    SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx, AddAce, DACL_SECURITY_INFORMATION,
    EqualSid, GetAce, GetSecurityDescriptorControl, GetSidIdentifierAuthority, GetSidSubAuthority,
    GetSidSubAuthorityCount, INHERITED_ACE, InitializeAcl, InitializeSecurityDescriptor,
    PROTECTED_DACL_SECURITY_INFORMATION, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetKernelObjectSecurity, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE, GetFileInformationByHandle,
    GetFinalPathNameByHandleW, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};
use windows_sys::core::PWSTR;

use crate::plan;

/// Inherited by the folder's children and their children (CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE).
const TO_CHILDREN: u32 = 0x3;
/// Not inherited: a file, or a change that only removes entries.
const NOT_INHERITED: u32 = 0;

/// SECURITY_DESCRIPTOR_REVISION.
const SECURITY_DESCRIPTOR_REVISION: u32 = 1;

/// Delete right, which the file APIs do not name in their generic sets.
const DELETE_RIGHT: u32 = 0x0001_0000;

/// The rights a program gets on a folder or file it may change: read, write, run, and delete. A
/// deny entry with these rights also stops reading.
pub const MODIFY: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE_RIGHT;
/// The rights a program gets on a folder or file it may only read and run.
pub const READ_AND_RUN: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// The rights a folder above a granted path gets: pass through it and read its attributes. Nothing
/// is listed and no contents are read; it is given to the folder only, never inherited.
pub const TRAVERSE: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES;
/// The rights a deny entry takes away from a read-only folder or file inside a writable one. Not used
/// for the program any more: a deny entry does not restrain the AppContainer.
pub const WRITE_DENY: u32 = plan::WRITE_DENY_BITS;
/// The write-folder rights without the right to delete what is inside a folder. A program that may delete
/// children of a writable folder could delete or rename a protected folder directly inside it.
pub const MODIFY_NO_CHILD_DELETE: u32 = MODIFY & !FILE_DELETE_CHILD;
/// Delete child right of a folder: delete or rename anything inside it, whatever that thing grants.
const FILE_DELETE_CHILD: u32 = 0x0000_0040;
/// The rights a guarded folder gives itself: read, write, run and create inside it, but not delete
/// (DELETE) on itself and not delete child. Without DELETE, neither the folder nor its parent can
/// delete or rename it.
pub const GUARD_SELF: u32 = MODIFY & !DELETE_RIGHT & !FILE_DELETE_CHILD;
/// Inherited by the children of a guarded folder only (OBJECT_INHERIT | CONTAINER_INHERIT | INHERIT_ONLY):
/// each child gets the full write rights, including its own delete right, but the folder itself does not.
const TO_CHILDREN_ONLY: u32 = 0xB;

/// What to do with the entries of one SID on one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Allow `access`, inherited by the children when the path is a folder.
    Allow { access: u32, folder: bool },
    /// Deny `access` on the path and, for a folder, its children.
    Deny { access: u32, folder: bool },
    /// Remove every entry of the SID from the path and, for a folder, its children.
    Revoke,
}

fn wide(path: &Path) -> Result<Vec<u16>, String> {
    let text = path.to_str().ok_or_else(|| format!("the path {} is not text", path.display()))?;
    Ok(std::ffi::OsStr::new(text).encode_wide().chain([0]).collect())
}

/// Closes the handle once it is no longer used, on every return.
struct Opened(HANDLE);

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateFileW in `open_checked` and is closed exactly once, here.
        unsafe { CloseHandle(self.0) };
    }
}

/// Opens the object at `path` itself, not what a link on the way points to. It is refused when it is a
/// link, or when the place Windows reports for it is not the planned place (a junction was put in the
/// path after the plan was checked). The change then acts on the object that was checked.
fn open_checked(path: &Path, path_wide: &[u16], access: u32) -> Result<Opened, String> {
    // SAFETY: the path is NUL terminated and lives across the call; the handle is closed by `Opened`.
    let raw = unsafe {
        CreateFileW(
            path_wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        // SAFETY: reading the calling thread's last error has no preconditions.
        let code = unsafe { GetLastError() };
        return Err(format!("cannot open {}: error {code}", path.display()));
    }
    let opened = Opened(raw);
    // SAFETY: the handle is open, and the structure is plain data that a zeroed value fills in.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    // SAFETY: the handle is open and `info` is a valid out structure for the call.
    if unsafe { GetFileInformationByHandle(raw, &mut info) } == 0 {
        // SAFETY: reading the calling thread's last error has no preconditions.
        let code = unsafe { GetLastError() };
        return Err(format!("cannot read {}: error {code}", path.display()));
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!("{} is a link or junction", path.display()));
    }
    let reported = final_path(raw, path)?;
    let planned =
        path.to_str().ok_or_else(|| format!("the path {} is not text", path.display()))?;
    if !plan::same_location(&reported, planned) {
        return Err(format!(
            "{} is no longer where it was checked: it now resolves to {reported}",
            path.display()
        ));
    }
    Ok(opened)
}

/// The place Windows reports for an open handle, in the verbatim form (`\\?\C:\...`).
fn final_path(handle: HANDLE, path: &Path) -> Result<String, String> {
    let mut buffer = vec![0u16; 512];
    loop {
        // SAFETY: the handle is open, and the buffer is valid for the length passed.
        let len = unsafe {
            GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), buffer.len() as u32, 0)
        } as usize;
        if len == 0 {
            // SAFETY: reading the calling thread's last error has no preconditions.
            let code = unsafe { GetLastError() };
            return Err(format!("cannot read the place of {}: error {code}", path.display()));
        }
        // A longer place is reported as the length it needs, with the terminating NUL.
        if len < buffer.len() {
            return Ok(String::from_utf16_lossy(&buffer[..len]));
        }
        buffer.resize(len + 1, 0);
    }
}

/// Whether this user may change the access list of `path`. Nothing is changed. Only a plain refusal
/// by Windows is `false`; other errors are left to the change itself, which reports them.
pub fn may_change(path: &Path) -> bool {
    let denied = wide(path).and_then(|wide| open_checked(path, &wide, READ_CONTROL | WRITE_DAC));
    !matches!(denied, Err(error) if error.ends_with(": error 5"))
}

/// Adds (`add`) or removes the entry that lets `sid` pass through one folder and read its attributes.
/// Only this folder's list is written: `SetSecurityInfo` would pass the inherited entries down the
/// whole tree again, which above a project can be all of the user's profile. A folder whose list the
/// user may not change (access denied) is left as it is, and `Ok(false)` is returned.
///
/// `sid` must be a valid SID that outlives the call.
pub fn pass_through(path: &Path, sid: *mut c_void, add: bool) -> Result<bool, String> {
    let path_wide = wide(path)?;
    let opened = match open_checked(path, &path_wide, READ_CONTROL | WRITE_DAC) {
        Ok(opened) => opened,
        // ERROR_ACCESS_DENIED, as `open_checked` words it.
        Err(error) if error.ends_with(": error 5") => return Ok(false),
        Err(error) => return Err(error),
    };
    let (descriptor, old_acl) = read_dacl(opened.0, path)?;
    let failed = |what: &str| {
        format!("cannot {what} the access list of {}: error {}", path.display(), last_error())
    };
    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    // SAFETY: the descriptor is valid while `descriptor` lives; both out pointers are valid.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(failed("read"));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: if add { TRAVERSE } else { 0 },
        grfAccessMode: if add { GRANT_ACCESS } else { REVOKE_ACCESS },
        grfInheritance: NOT_INHERITED,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as PWSTR,
        },
    };
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: the entry, the old list and the SID outlive the call; the new list is freed below.
    let code = unsafe { SetEntriesInAclW(1, &entry, old_acl, &mut new_acl) };
    if code != ERROR_SUCCESS {
        return Err(format!("cannot change the access list of {}: error {code}", path.display()));
    }
    // The marks of the list stay as they were: protected, and filled by inheritance.
    let mut marks = control & SE_DACL_PROTECTED;
    if control & SE_DACL_AUTO_INHERITED != 0 {
        marks |= SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
    }
    // SAFETY: plain data that InitializeSecurityDescriptor fills in.
    let mut absolute: SECURITY_DESCRIPTOR = unsafe { zeroed() };
    let target = (&raw mut absolute).cast::<c_void>();
    // SAFETY: the descriptor and the new list are valid for the three calls.
    let set = unsafe {
        InitializeSecurityDescriptor(target, SECURITY_DESCRIPTOR_REVISION) != 0
            && SetSecurityDescriptorDacl(target, 1, new_acl, 0) != 0
            && SetSecurityDescriptorControl(
                target,
                SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
                marks,
            ) != 0
            && SetKernelObjectSecurity(opened.0, DACL_SECURITY_INFORMATION, target) != 0
    };
    let outcome = if set { Ok(()) } else { Err(failed("set")) };
    // SAFETY: allocated by SetEntriesInAclW and freed exactly once, after its last use.
    unsafe { LocalFree(new_acl.cast()) };
    outcome.map(|()| true)
}

/// Applies one change to the access list of `path` for `sid`.
///
/// `sid` must be a valid SID that outlives the call.
pub fn apply(path: &Path, sid: *mut c_void, change: Change) -> Result<(), String> {
    let (access, mode, inherit) = match change {
        Change::Allow { access, folder } => (access, GRANT_ACCESS, inherit(folder)),
        Change::Deny { access, folder } => (access, DENY_ACCESS, inherit(folder)),
        Change::Revoke => (0, REVOKE_ACCESS, NOT_INHERITED),
    };
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL | WRITE_DAC)?;
    let mut old_acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open for the call; both out pointers are freed below.
    let code = unsafe {
        GetSecurityInfo(
            opened.0,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(format!("cannot read the access list of {}: error {code}", path.display()));
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: mode,
        grfInheritance: inherit,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as PWSTR,
        },
    };
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: the entry, the old list and the SID outlive the call; the new list is freed below.
    let code = unsafe { SetEntriesInAclW(1, &entry, old_acl, &mut new_acl) };
    if code != ERROR_SUCCESS {
        // SAFETY: the descriptor came from GetSecurityInfo above and is freed exactly once.
        unsafe { LocalFree(descriptor) };
        return Err(format!("cannot change the access list of {}: error {code}", path.display()));
    }
    // SAFETY: the handle is open with WRITE_DAC, and the new list is valid until it is freed below.
    let code = unsafe {
        SetSecurityInfo(
            opened.0,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_acl,
            null(),
        )
    };
    // SAFETY: both were allocated by the calls above and are freed exactly once.
    unsafe {
        LocalFree(new_acl.cast());
        LocalFree(descriptor);
    }
    if code != ERROR_SUCCESS {
        return Err(format!("cannot set the access list of {}: error {code}", path.display()));
    }
    Ok(())
}

fn inherit(folder: bool) -> u32 {
    if folder { TO_CHILDREN } else { NOT_INHERITED }
}

/// The access list of a path, with the descriptor that owns it. The list is valid while it lives.
struct Descriptor(*mut c_void);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from GetSecurityInfo and is freed exactly once, here.
        unsafe { LocalFree(self.0) };
    }
}

fn read_dacl(handle: HANDLE, path: &Path) -> Result<(Descriptor, *mut ACL), String> {
    let mut old_acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the handle is open for the call; both out pointers are valid, and the descriptor is
    // freed by `Descriptor`.
    let code = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(format!("cannot read the access list of {}: error {code}", path.display()));
    }
    Ok((Descriptor(descriptor), old_acl))
}

/// One allow or deny entry of an access list, as its bytes.
struct Entry {
    bytes: Vec<u8>,
    /// The entry is for the SID that is being changed.
    ours: bool,
}

impl Entry {
    fn inherited(&self) -> bool {
        u32::from(self.bytes[1]) & INHERITED_ACE != 0
    }

    /// The entry as an explicit one of this path: what stopping inheritance keeps of an inherited one.
    fn as_explicit(&self) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        // The flags are the second byte of the entry's header.
        bytes[1] &= !(INHERITED_ACE as u8);
        bytes
    }
}

fn entries(old: *const ACL, sid: *mut c_void, path: &Path) -> Result<Vec<Entry>, String> {
    // SAFETY: `old` is an access list from GetSecurityInfo, which lives while the caller holds its
    // descriptor; the count is read only.
    let count = unsafe { u32::from((*old).AceCount) };
    let mut all = Vec::new();
    for index in 0..count {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: the index is below the count; `ace` is an out pointer into `old`.
        if unsafe { GetAce(old, index, &mut ace) } == 0 {
            return Err(format!(
                "cannot read an entry of {}: error {}",
                path.display(),
                last_error()
            ));
        }
        // SAFETY: GetAce gave a pointer to a valid entry, whose header comes first.
        let (kind, size) = unsafe {
            let header = ace.cast::<ACE_HEADER>();
            ((*header).AceType, usize::from((*header).AceSize))
        };
        if kind > 1 {
            return Err(format!(
                "{} has an entry of a kind the sandbox cannot copy; it is not changed",
                path.display()
            ));
        }
        // SAFETY: the allowed and denied entries have the SID after the header and the access mask,
        // and the whole entry is `size` bytes long.
        let (ours, bytes) = unsafe {
            let entry_sid = (ace as *mut u8).add(8).cast::<c_void>();
            (
                EqualSid(entry_sid, sid) != 0,
                std::slice::from_raw_parts(ace.cast::<u8>(), size).to_vec(),
            )
        };
        all.push(Entry { bytes, ours });
    }
    Ok(all)
}

/// A new access list of these entries, with room for two more.
fn list_of(entries: &[Vec<u8>], path: &Path) -> Result<Vec<u32>, String> {
    let size = entries.iter().map(Vec::len).sum::<usize>() as u32 + 512;
    let mut words = vec![0u32; size.div_ceil(4) as usize];
    let list = words.as_mut_ptr().cast::<ACL>();
    // SAFETY: the buffer is `size` bytes and 4-byte aligned, as an access list needs.
    if unsafe { InitializeAcl(list, size, ACL_REVISION) } == 0 {
        return Err(format!(
            "cannot start an access list for {}: error {}",
            path.display(),
            last_error()
        ));
    }
    for entry in entries {
        // SAFETY: the bytes are one whole entry, and the list has room for all of them.
        let added = unsafe {
            AddAce(list, ACL_REVISION, u32::MAX, entry.as_ptr().cast(), entry.len() as u32)
        };
        if added == 0 {
            return Err(format!(
                "cannot copy an entry of {}: error {}",
                path.display(),
                last_error()
            ));
        }
    }
    Ok(words)
}

/// A copy of `old` without the entries of `sid`. Inherited entries are kept as explicit ones.
fn without_sid(old: *const ACL, sid: *mut c_void, path: &Path) -> Result<Vec<u32>, String> {
    let kept: Vec<Vec<u8>> = entries(old, sid, path)?
        .iter()
        .filter(|entry| !entry.ours)
        .map(Entry::as_explicit)
        .collect();
    list_of(&kept, path)
}

fn set_dacl(handle: HANDLE, path: &Path, list: *mut ACL, control: u32) -> Result<(), String> {
    // SAFETY: the handle is open with WRITE_DAC; the list lives in the caller's buffer across the call.
    let code = unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | control,
            null_mut(),
            null_mut(),
            list,
            null(),
        )
    };
    if code != ERROR_SUCCESS {
        return Err(format!("cannot set the access list of {}: error {code}", path.display()));
    }
    Ok(())
}

fn last_error() -> u32 {
    // SAFETY: reading the calling thread's last error has no preconditions.
    unsafe { GetLastError() }
}

/// Whether the access list of the descriptor takes entries from the parent (it is not protected).
fn inheriting(descriptor: &Descriptor, path: &Path) -> Result<bool, String> {
    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    // SAFETY: the descriptor is valid while `descriptor` lives; both out pointers are valid.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(format!(
            "cannot read the access list of {}: error {}",
            path.display(),
            last_error()
        ));
    }
    Ok(control & SE_DACL_PROTECTED == 0)
}

/// What stopping inheritance on `path` will copy: `None` when its inheritance is already off,
/// otherwise the inherited entries in their explicit form, without those of `sid`.
pub fn entries_to_copy(path: &Path, sid: *mut c_void) -> Result<Option<Vec<Vec<u8>>>, String> {
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL)?;
    let (descriptor, old) = read_dacl(opened.0, path)?;
    if !inheriting(&descriptor, path)? {
        return Ok(None);
    }
    let copied = entries(old, sid, path)?
        .iter()
        .filter(|entry| !entry.ours && entry.inherited())
        .map(Entry::as_explicit)
        .collect();
    Ok(Some(copied))
}

/// Whether an entry of the path's access list is for an AppContainer (a job's package SID, which has
/// eight sub-authorities under S-1-15-2). Such an entry is another job's while this job's SID was
/// already taken out of the list. With `inherited_only`, only entries that the children take count:
/// every job's pass-through entry on a shared folder does not reach what is below it.
pub fn has_container_entry(path: &Path, inherited_only: bool) -> Result<bool, String> {
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL)?;
    let (_descriptor, list) = read_dacl(opened.0, path)?;
    // SAFETY: the list is valid while the descriptor lives.
    let count = unsafe { u32::from((*list).AceCount) };
    for index in 0..count {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: the index is below the count; `ace` is an out pointer into the list.
        if unsafe { GetAce(list, index, &mut ace) } == 0 {
            return Err(format!(
                "cannot read an entry of {}: error {}",
                path.display(),
                last_error()
            ));
        }
        // SAFETY: a valid entry; its kind is read from the header.
        let (kind, flags, sid) = unsafe {
            let header = ace.cast::<ACE_HEADER>();
            ((*header).AceType, (*header).AceFlags, (ace as *mut u8).add(8).cast::<c_void>())
        };
        if kind > 1 {
            return Err(format!(
                "{} has an entry of a kind the sandbox cannot read",
                path.display()
            ));
        }
        if is_container_sid(sid) && (!inherited_only || u32::from(flags) & TO_CHILDREN != 0) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_container_sid(sid: *mut c_void) -> bool {
    // SAFETY: the SID comes from a valid entry, so the calls read its fixed fields.
    unsafe {
        let authority = GetSidIdentifierAuthority(sid);
        let count = GetSidSubAuthorityCount(sid);
        let first = GetSidSubAuthority(sid, 0);
        !authority.is_null()
            && (*authority).Value == [0, 0, 0, 0, 0, 15]
            && !count.is_null()
            && *count == 8
            && !first.is_null()
            && *first == 2
    }
}

/// Stops inheritance on `path`. Its entries stay as explicit ones, except the entries of `sid`, which
/// are removed (so the parent's entry for this job does not reach the path). Then `access` is allowed
/// to `sid` on the path, inherited by its children when it is a folder; `None` allows nothing.
pub fn protect(
    path: &Path,
    sid: *mut c_void,
    access: Option<u32>,
    folder: bool,
) -> Result<(), String> {
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL | WRITE_DAC)?;
    let (_descriptor, old) = read_dacl(opened.0, path)?;
    let mut words = without_sid(old, sid, path)?;
    let list = words.as_mut_ptr().cast::<ACL>();
    if let Some(access) = access {
        // SAFETY: the list has room for one more entry; the SID outlives the call.
        if unsafe { AddAccessAllowedAceEx(list, ACL_REVISION, inherit(folder), access, sid) } == 0 {
            return Err(format!(
                "cannot allow the job on {}: error {}",
                path.display(),
                last_error()
            ));
        }
    }
    set_dacl(opened.0, path, list, PROTECTED_DACL_SECURITY_INFORMATION)
}

/// Guards a folder the program may write into but must not delete or rename: inheritance is stopped on
/// it, the folder itself gets `GUARD_SELF`, and its children get `MODIFY` through an inherit-only entry.
/// `restore` takes all of it back.
pub fn guard(path: &Path, sid: *mut c_void) -> Result<(), String> {
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL | WRITE_DAC)?;
    let (_descriptor, old) = read_dacl(opened.0, path)?;
    let mut words = without_sid(old, sid, path)?;
    let list = words.as_mut_ptr().cast::<ACL>();
    // SAFETY: the list has room for two more entries; the SID outlives the call.
    if unsafe { AddAccessAllowedAceEx(list, ACL_REVISION, NOT_INHERITED, GUARD_SELF, sid) } == 0 {
        return Err(format!("cannot guard {}: error {}", path.display(), last_error()));
    }
    // SAFETY: as above.
    if unsafe { AddAccessAllowedAceEx(list, ACL_REVISION, TO_CHILDREN_ONLY, MODIFY, sid) } == 0 {
        return Err(format!("cannot guard {}: error {}", path.display(), last_error()));
    }
    set_dacl(opened.0, path, list, PROTECTED_DACL_SECURITY_INFORMATION)
}

/// Turns inheritance on again for `path`, removes the entries of `sid` and the `copied` entries that
/// stopping inheritance made. Windows gives the path the inherited entries of its parent again. The
/// caller checks first that no other job's entry is on the path or above it.
///
/// `false` when the list is left as it is: a copied entry was removed or changed while inheritance was
/// off, and turning it on would give that access back.
pub fn restore(path: &Path, sid: *mut c_void, copied: &[Vec<u8>]) -> Result<bool, String> {
    let path_wide = wide(path)?;
    let opened = open_checked(path, &path_wide, READ_CONTROL | WRITE_DAC)?;
    let (descriptor, old) = read_dacl(opened.0, path)?;
    let explicit: Vec<Vec<u8>> = entries(old, sid, path)?
        .into_iter()
        .filter(|entry| !entry.ours && !entry.inherited())
        .map(|entry| entry.bytes)
        .collect();
    let (is_copy, all_found) = plan::copies_among(&explicit, copied);
    // A list that already inherits has no copies to miss: the launch ended before it stopped that.
    if !all_found && !inheriting(&descriptor, path)? {
        return Ok(false);
    }
    let kept: Vec<Vec<u8>> = explicit
        .into_iter()
        .zip(is_copy)
        .filter(|(_, is_copy)| !is_copy)
        .map(|(entry, _)| entry)
        .collect();
    let mut words = list_of(&kept, path)?;
    set_dacl(
        opened.0,
        path,
        words.as_mut_ptr().cast::<ACL>(),
        UNPROTECTED_DACL_SECURITY_INFORMATION,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_write_deny_mask_is_the_win32_rights_without_read_control_or_synchronize() {
        assert_eq!(WRITE_DENY & READ_CONTROL, 0, "READ_CONTROL must not be denied");
        assert_eq!(WRITE_DENY & 0x0010_0000, 0, "SYNCHRONIZE must not be denied");
        assert_ne!(WRITE_DENY & FILE_GENERIC_WRITE, 0, "write rights must be denied");
        assert_eq!(WRITE_DENY, plan::WRITE_DENY_BITS);
    }
}
