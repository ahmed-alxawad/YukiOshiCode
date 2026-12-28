//! The write limit. Windows gives a process no right to change an object above its integrity
//! level: not writing, deleting, renaming or changing its permissions, whatever the object's
//! permission list says. Everything without a label counts as medium. So the command runs at
//! low integrity and only the writable folders are labelled low.
//!
//! Labelling walks the whole folder, so a label stays for the next command. It is removed when
//! a command is run with other folders, or by `--release`.

use super::token::Sid;
use super::token::check;
use super::token::wide;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::fs::OpenOptions;
use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::path::PathBuf;
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::ACL;
use windows_sys::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows_sys::Win32::Security::Authorization::GetSecurityInfo;
use windows_sys::Win32::Security::Authorization::SDDL_REVISION_1;
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::Authorization::SE_OBJECT_TYPE;
use windows_sys::Win32::Security::Authorization::SetSecurityInfo;
use windows_sys::Win32::Security::EqualSid;
use windows_sys::Win32::Security::GetAce;
use windows_sys::Win32::Security::GetSecurityDescriptorSacl;
use windows_sys::Win32::Security::INHERITED_ACE;
use windows_sys::Win32::Security::LABEL_SECURITY_INFORMATION;
use windows_sys::Win32::Security::SYSTEM_MANDATORY_LABEL_ACE;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
use windows_sys::Win32::Storage::FileSystem::READ_CONTROL;
use windows_sys::Win32::Storage::FileSystem::WRITE_OWNER;

/// The low integrity level.
pub const LEVEL: &str = "S-1-16-4096";

pub fn level_sid() -> Result<Sid> {
    Sid::parse(LEVEL)
}

/// Labels an object so that the command may write it. `inherit` is "OICI" for a folder whose
/// content gets the label too.
pub fn allow(handle: HANDLE, kind: SE_OBJECT_TYPE, inherit: &str) -> Result<()> {
    set(handle, kind, &label(inherit))
}

fn label(inherit: &str) -> String {
    format!("S:(ML;{inherit};NW;;;{LEVEL})")
}

/// Sets the label part of an object's security; "S:" alone removes the label.
fn set(handle: HANDLE, kind: SE_OBJECT_TYPE, sddl: &str) -> Result<()> {
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the string is NUL terminated; `descriptor` is freed below.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(OsStr::new(sddl)).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    check(ok, "ConvertStringSecurityDescriptorToSecurityDescriptorW")?;
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let (mut present, mut defaulted) = (0, 0);
    // SAFETY: `descriptor` is valid and the out pointers are too.
    let ok =
        unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) };
    let result = check(ok, "GetSecurityDescriptorSacl").and_then(|()| {
        // SAFETY: `sacl` points into `descriptor`, which is alive until the free below.
        let code = unsafe {
            SetSecurityInfo(
                handle,
                kind,
                LABEL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                sacl,
            )
        };
        ensure!(code == 0, "cannot set the integrity label: error {code}");
        Ok(())
    });
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
    unsafe { LocalFree(descriptor) };
    result
}

/// Opens the folder itself, never what a junction put in its place points to.
fn open_folder(folder: &Path, access: u32) -> Result<File> {
    OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(folder)
        .context("open the folder")
}

fn set_folder(folder: &Path, sddl: &str) -> Result<()> {
    let handle = open_folder(folder, READ_CONTROL | WRITE_OWNER)?;
    // Windows applies the change to everything below the folder; large trees take a while.
    set(handle.as_raw_handle(), SE_FILE_OBJECT, sddl)
}

/// Where the program notes which folders it has labelled. The command cannot write there.
pub fn state_folder() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    let folder = PathBuf::from(local).join("YukiOshi").join("sandbox");
    std::fs::create_dir_all(&folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    folder.canonicalize().with_context(|| format!("cannot open {}", folder.display()))
}

/// One note per labelled folder: its path, and a NUL once the whole folder is labelled. Every
/// run that uses the folder holds a shared lock on the note, so whoever can lock it alone knows
/// that nothing needs the label now. That also holds after a run that was killed.
///
/// Returns the locked notes; the folders stay labelled at least as long as they are held.
pub fn hold(state: &Path, folders: &[PathBuf]) -> Result<Vec<File>> {
    let _guard = lock_state(state)?;
    let wanted: Vec<PathBuf> = folders.iter().map(|folder| state.join(note_name(folder))).collect();
    // First, because removing a parent's label also walks over the folders inside it.
    remove_unused(state, &wanted)?;
    let mut notes = Vec::with_capacity(folders.len());
    for (folder, path) in folders.iter().zip(&wanted) {
        let mut file = open_note(path)?;
        // While another run holds the note, the folder is labelled and must not be rewritten.
        if file.try_lock().is_ok() {
            ensure_labelled(&mut file, folder).with_context(|| {
                format!("cannot label {}; you must own the folder", folder.display())
            })?;
            file.unlock()?;
        }
        file.lock_shared()?;
        notes.push(file);
    }
    Ok(notes)
}

/// Removes the labels of all folders that no running command uses.
pub fn release(state: &Path) -> Result<()> {
    let _guard = lock_state(state)?;
    remove_unused(state, &[])
}

fn ensure_labelled(note: &mut File, folder: &Path) -> Result<()> {
    let path: Vec<u8> = folder.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
    let complete = [path.as_slice(), &[0, 0]].concat();
    let mut noted = Vec::new();
    note.read_to_end(&mut noted)?;
    // The folder may have been deleted and made again since the note was written.
    if noted == complete && is_labelled(folder)? {
        return Ok(());
    }
    // The path first, so that a run killed while labelling is still cleaned up.
    note.set_len(0)?;
    note.rewind()?;
    note.write_all(&path)?;
    set_folder(folder, &label("OICI"))?;
    note.write_all(&[0, 0])?;
    Ok(())
}

/// Whether the folder itself carries the label, not one inherited from a parent.
fn is_labelled(folder: &Path) -> Result<bool> {
    let handle = open_folder(folder, READ_CONTROL)?;
    let mut sacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: the handle is open and the out pointers are valid; `descriptor` is freed below.
    let code = unsafe {
        GetSecurityInfo(
            handle.as_raw_handle(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sacl,
            &mut descriptor,
        )
    };
    ensure!(code == 0, "cannot read the integrity label: error {code}");
    // SAFETY: `sacl` is null or points into `descriptor`, which is alive until the free below.
    let found = unsafe { has_own_label(sacl) };
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(descriptor) };
    found
}

/// # Safety
/// `sacl` must be null or point to a valid list.
unsafe fn has_own_label(sacl: *const ACL) -> Result<bool> {
    if sacl.is_null() {
        return Ok(false);
    }
    let level = level_sid()?;
    for index in 0..unsafe { (*sacl).AceCount } {
        let mut entry = std::ptr::null_mut();
        check(unsafe { GetAce(sacl, index.into(), &mut entry) }, "GetAce")?;
        let label = entry.cast::<SYSTEM_MANDATORY_LABEL_ACE>();
        // SAFETY: a label list holds only label entries, whose SID starts at `SidStart`.
        let (flags, same) = unsafe {
            let sid = (&raw mut (*label).SidStart).cast();
            (u32::from((*label).Header.AceFlags), EqualSid(sid, level.as_ptr()) != 0)
        };
        if same && flags & INHERITED_ACE == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The same folder has the same note in every run.
fn note_name(folder: &Path) -> String {
    let hash = Sha256::digest(folder.to_string_lossy().to_lowercase());
    let hex: String = hash[..16].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{hex}.folder")
}

/// Keeps two runs from labelling and unlabelling at the same time.
fn lock_state(state: &Path) -> Result<File> {
    let file = open_note(&state.join("lock"))?;
    file.lock().context("cannot lock the sandbox's state")?;
    Ok(file)
}

fn open_note(path: &Path) -> Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))
}

fn remove_unused(state: &Path, keep: &[PathBuf]) -> Result<()> {
    for entry in std::fs::read_dir(state)? {
        let path = entry?.path();
        if path.extension() == Some(OsStr::new("folder")) && !keep.contains(&path) {
            remove_if_unused(&path)?;
        }
    }
    Ok(())
}

fn remove_if_unused(note: &Path) -> Result<()> {
    let mut file = open_note(note)?;
    if file.try_lock().is_err() {
        return Ok(());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    // UTF-16, because a Windows path need not be valid Unicode.
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .take_while(|unit| *unit != 0)
        .collect();
    let folder = PathBuf::from(OsString::from_wide(&units));
    // A folder that is gone has no label left.
    if !units.is_empty() && folder.is_dir() {
        set_folder(&folder, "S:")
            .with_context(|| format!("cannot unlabel {}", folder.display()))?;
    }
    drop(file);
    std::fs::remove_file(note).with_context(|| format!("cannot remove {}", note.display()))
}
