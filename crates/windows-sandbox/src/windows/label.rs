//! The write limit. Windows gives a process no right to change an object above its integrity
//! level: not writing, deleting, renaming or changing its permissions, whatever the object's
//! permission list says. Everything without a label counts as medium. So the command runs at
//! low integrity and only the writable folders are labelled low, for as long as a command
//! needs them.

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
use windows_sys::Win32::Security::Authorization::SDDL_REVISION_1;
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::Authorization::SE_OBJECT_TYPE;
use windows_sys::Win32::Security::Authorization::SetSecurityInfo;
use windows_sys::Win32::Security::GetSecurityDescriptorSacl;
use windows_sys::Win32::Security::LABEL_SECURITY_INFORMATION;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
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

fn set_folder(folder: &Path, sddl: &str) -> Result<()> {
    let handle = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_OWNER)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .context("open the folder")?;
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

/// One note per labelled folder. Every run that uses the folder holds a shared lock on its
/// note, so whoever can lock it alone knows that the label is no longer needed. That also
/// holds after a run that was killed.
struct Note {
    path: PathBuf,
    file: File,
}

/// The low labels on the writable folders; dropping it removes those no other run uses.
pub struct Labels {
    state: PathBuf,
    notes: Vec<Note>,
}

impl Labels {
    pub fn set(state: PathBuf, folders: &[PathBuf]) -> Result<Self> {
        let _guard = lock_state(&state)?;
        remove_leftovers(&state)?;
        let mut labels = Self { state, notes: Vec::new() };
        for folder in folders {
            let path = labels.state.join(note_name(folder));
            let mut file = open_note(&path)?;
            // Another run holding the note has labelled the folder already.
            if file.try_lock().is_ok() {
                write_folder(&mut file, folder)?;
                set_folder(folder, &label("OICI")).with_context(|| {
                    format!("cannot label {}; you must own the folder", folder.display())
                })?;
                file.unlock()?;
            }
            file.lock_shared()?;
            labels.notes.push(Note { path, file });
        }
        Ok(labels)
    }
}

impl Drop for Labels {
    fn drop(&mut self) {
        let result = lock_state(&self.state).and_then(|_guard| {
            // Closing our handles releases our locks.
            self.notes.drain(..).try_for_each(|note| {
                drop(note.file);
                remove_if_unused(&note.path)
            })
        });
        if let Err(error) = result {
            // The command has run; the next run tries again.
            eprintln!("yukioshi-sandbox-windows: a folder is still labelled: {error:#}");
        }
    }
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

/// UTF-16, because a Windows path need not be valid Unicode.
fn write_folder(file: &mut File, folder: &Path) -> Result<()> {
    let bytes: Vec<u8> = folder.as_os_str().encode_wide().flat_map(u16::to_le_bytes).collect();
    file.set_len(0)?;
    file.write_all(&bytes)?;
    Ok(())
}

fn remove_leftovers(state: &Path) -> Result<()> {
    for entry in std::fs::read_dir(state)? {
        let path = entry?.path();
        if path.extension() == Some(OsStr::new("folder")) {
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
    let units: Vec<u16> =
        bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let folder = PathBuf::from(OsString::from_wide(&units));
    // A folder that is gone has no label left.
    if !units.is_empty() && folder.is_dir() {
        set_folder(&folder, "S:")
            .with_context(|| format!("cannot unlabel {}", folder.display()))?;
    }
    drop(file);
    std::fs::remove_file(note).with_context(|| format!("cannot remove {}", note.display()))
}
