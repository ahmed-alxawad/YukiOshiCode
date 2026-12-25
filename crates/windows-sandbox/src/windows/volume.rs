//! The write limit is made of file permissions, so it needs file systems that have them.

use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use std::path::Path;
use windows_sys::Win32::Foundation::ERROR_NOT_READY;
use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
use windows_sys::Win32::System::SystemServices::FILE_PERSISTENT_ACLS;
use windows_sys::Win32::System::SystemServices::FILE_READ_ONLY_VOLUME;

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
const DRIVE_RAMDISK: u32 = 6;

/// A FAT or exFAT drive has no permissions, so the command could write anywhere on it.
pub fn ensure_all_drives_enforce_permissions() -> Result<()> {
    // SAFETY: takes no arguments.
    let drives = unsafe { GetLogicalDrives() };
    ensure!(drives != 0, "cannot list the drives: {}", std::io::Error::last_os_error());
    for letter in (0..26u8).filter(|bit| drives & (1 << bit) != 0).map(|bit| (b'A' + bit) as char) {
        let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
        // SAFETY: `root` is NUL terminated.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED | DRIVE_RAMDISK) {
            continue;
        }
        match volume_flags(&root) {
            Ok(flags) => ensure!(
                flags & (FILE_PERSISTENT_ACLS | FILE_READ_ONLY_VOLUME) != 0,
                "drive {letter}: has no file permissions (FAT or exFAT), so writing to it \
                 cannot be blocked; remove the drive to use the sandbox"
            ),
            // An empty card reader or optical drive: nothing can be written there.
            Err(error) if error.raw_os_error() == Some(ERROR_NOT_READY as i32) => {}
            Err(error) => bail!("cannot inspect drive {letter}: {error}"),
        }
    }
    Ok(())
}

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
        "{} is on a network drive, where the write limit cannot be enforced",
        folder.display()
    );
    ensure!(
        volume_flags(&root)? & FILE_PERSISTENT_ACLS != 0,
        "{} is on a volume without file permissions, so the write limit cannot be enforced",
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
