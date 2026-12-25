//! A writable folder has to be labelled, so it needs a local file system with permissions.
//! Volumes without them, such as FAT, carry no label and so stay closed to the command.

use anyhow::Result;
use anyhow::ensure;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;

const DRIVE_REMOTE: u32 = 4;

/// Also covers a volume mounted into a folder, which has no drive letter of its own.
pub fn ensure_folder_enforces_permissions(folder: &Path) -> Result<()> {
    let mut root = [0u16; 1024];
    let wide = super::token::wide(folder.as_os_str());
    // SAFETY: `wide` is NUL terminated and `root` has the stated length.
    let found = unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    ensure!(
        found != 0,
        "cannot find the volume of {}: {}",
        folder.display(),
        std::io::Error::last_os_error()
    );
    // A file server checks writes against the user's account, not against the sandbox's token.
    // SAFETY: `root` is NUL terminated.
    ensure!(
        unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE,
        "{} is on a network drive, which cannot be made writable for the sandbox",
        folder.display()
    );
    ensure!(
        volume_flags(&root)? & FILE_PERSISTENT_ACLS != 0,
        "{} is on a volume without file permissions (FAT or exFAT), which cannot be made \
         writable for the sandbox",
        folder.display()
    );
    Ok(())
}

fn volume_flags(root: &[u16]) -> std::io::Result<u32> {
    let mut flags = 0;
    // SAFETY: `root` is NUL terminated; the unused outputs are null with length zero.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut flags,
            std::ptr::null_mut(),
            0,
        )
    };
    if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(flags) }
}
