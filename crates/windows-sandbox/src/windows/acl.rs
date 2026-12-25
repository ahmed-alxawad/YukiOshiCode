// Derived from OpenAI Codex (github.com/openai/codex, commit
// f8cc658d4616a071489aa0d2d67a04b57cb20412, codex-rs/windows-sandbox-rs/src/acl.rs),
// Apache License 2.0. Changes: only the write grant on a folder is kept; every failure is
// returned; a folder without a permission list is refused.

//! Lets the sandbox's SID write in one folder and everything below it.

use super::token::Sid;
use super::token::check;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use std::fs::File;
use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::ACCESS_ALLOWED_ACE;
use windows_sys::Win32::Security::ACE_HEADER;
use windows_sys::Win32::Security::ACL;
use windows_sys::Win32::Security::Authorization::EXPLICIT_ACCESS_W;
use windows_sys::Win32::Security::Authorization::GRANT_ACCESS;
use windows_sys::Win32::Security::Authorization::GetSecurityInfo;
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::Authorization::SetEntriesInAclW;
use windows_sys::Win32::Security::Authorization::SetSecurityInfo;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_SID;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_UNKNOWN;
use windows_sys::Win32::Security::Authorization::TRUSTEE_W;
use windows_sys::Win32::Security::CONTAINER_INHERIT_ACE;
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::Security::EqualSid;
use windows_sys::Win32::Security::GetAce;
use windows_sys::Win32::Security::OBJECT_INHERIT_ACE;
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_EXECUTE;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_WRITE;
use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;
use windows_sys::Win32::Storage::FileSystem::WRITE_DAC;
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;

const WRITE_MASK: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE;
const INHERIT: u32 = CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE;

/// The grant stays on the folder afterwards. It is useless to anyone but a later sandbox for the
/// same folder, and keeping it avoids rewriting a large tree on every command.
pub fn grant_write(folder: &Path, sid: &Sid) -> Result<()> {
    grant(folder, sid).with_context(|| {
        format!("cannot allow writing in {}; you must own the folder", folder.display())
    })
}

fn grant(folder: &Path, sid: &Sid) -> Result<()> {
    let handle = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .context("open the folder")?;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the handle is open and the out pointers are valid; `descriptor` is freed below.
    let code = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    ensure!(code == 0, "read the permissions: error {code}");
    // SAFETY: `dacl` points into `descriptor`, which is alive until the free below.
    let result = unsafe { add_entry(&handle, dacl, sid) };
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(descriptor) };
    result
}

/// # Safety
/// `dacl` must be the live permission list of `handle`, or null.
unsafe fn add_entry(handle: &File, dacl: *mut ACL, sid: &Sid) -> Result<()> {
    // Adding an entry to a missing list would replace "everyone may" by "only the sandbox may".
    ensure!(!dacl.is_null(), "the folder has no permission list");
    if unsafe { already_granted(dacl, sid)? } {
        return Ok(());
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: WRITE_MASK,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.as_ptr().cast(),
        },
    };
    let mut updated: *mut ACL = std::ptr::null_mut();
    let code = unsafe { SetEntriesInAclW(1, &entry, dacl, &mut updated) };
    ensure!(code == 0, "build the new permissions: error {code}");
    // Windows copies the entry to everything below the folder here; large trees take a while.
    let code = unsafe {
        SetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            updated,
            std::ptr::null(),
        )
    };
    unsafe { LocalFree(updated.cast()) };
    ensure!(code == 0, "write the permissions: error {code}");
    Ok(())
}

/// # Safety
/// `dacl` must point to a valid permission list.
unsafe fn already_granted(dacl: *const ACL, sid: &Sid) -> Result<bool> {
    for index in 0..unsafe { (*dacl).AceCount } {
        let mut entry = std::ptr::null_mut();
        check(unsafe { GetAce(dacl, index.into(), &mut entry) }, "GetAce")?;
        let header = unsafe { &*entry.cast::<ACE_HEADER>() };
        if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE
            || u32::from(header.AceFlags) & INHERIT != INHERIT
        {
            continue;
        }
        let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: the SID of an allow entry starts at `SidStart`.
        let same_sid =
            unsafe { EqualSid((&raw mut (*allowed).SidStart).cast(), sid.as_ptr()) != 0 };
        if same_sid && unsafe { (*allowed).Mask } & WRITE_MASK == WRITE_MASK {
            return Ok(true);
        }
    }
    Ok(false)
}
