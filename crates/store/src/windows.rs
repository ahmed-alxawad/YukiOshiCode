//! Windows: a store folder gets a permission list that names the user and SYSTEM only, with no
//! entry inherited from its parent. Files and folders made inside inherit that list, so they need
//! no step of their own. Each open checks the root and the job folders again, and refuses a link,
//! or a folder that cannot be made private, with the reason. Not verified on Windows yet.

use std::{
    fs::{self, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    ptr::null_mut,
};

use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, LocalFree},
    Security::{
        ACL,
        Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW},
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, LABEL_SECURITY_INFORMATION,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        PSID, SE_DACL_PROTECTED,
    },
    Storage::FileSystem::CreateDirectoryW,
};
use yukioshi_agent_transport::windows_security::{
    AccountSecurity, acl_entries, current_user_sid, sid_text,
};

use super::acl;

/// The attribute of a link or a junction: the folder's contents are somewhere else.
const REPARSE_POINT: u32 = 0x400;

/// Files take the folder's permission list by inheritance, so no options are needed here.
pub fn private_options() -> OpenOptions {
    OpenOptions::new()
}

/// Creates the folder with the private permission list from the start, so that it is never
/// visible with a wider one. Its parent must exist. A folder that is there already is left alone:
/// `restrict_dir` checks it.
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    let sid = current_user_sid()?;
    let security = private_security(&sid)?;
    let name = wide(path);
    let attributes = security.attributes();
    // SAFETY: `name` is NUL-terminated, and `attributes` and the descriptor it names live for the call.
    if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(error);
        }
    }
    Ok(())
}

/// Makes a folder that exists already private to this user, and checks it. A link is refused, and
/// so is a folder that another user owns, because the check then fails.
pub fn restrict_dir(path: &Path) -> io::Result<()> {
    let sid = current_user_sid()?;
    let outcome = refuse_link(path)
        .and_then(|()| set_private_dacl(path, &private_security(&sid)?))
        .and_then(|()| check_private(path, &sid));
    outcome.map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("cannot make {} private to this user: {err}", path.display()),
        )
    })
}

/// Makes renames inside the folder durable. Windows has no such step for folders.
pub fn sync_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn private_security(sid: &str) -> io::Result<AccountSecurity> {
    AccountSecurity::from_sddl(&acl::private_sddl(sid))
}

fn refuse_link(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    let link = meta.file_type().is_symlink() || meta.file_attributes() & REPARSE_POINT != 0;
    if !meta.is_dir() || link {
        return Err(io::Error::other(format!(
            "{} must be a folder of its own, not a link or a file",
            path.display()
        )));
    }
    Ok(())
}

/// Replaces the folder's permission list by the private one, and stops inheriting it. The owner
/// and the label are left as they are.
fn set_private_dacl(path: &Path, security: &AccountSecurity) -> io::Result<()> {
    let name = wide(path);
    let dacl = security.dacl()?;
    let sacl = security.sacl()?;
    // The label goes with the list: a folder made before it had one gets it here too.
    // SAFETY: `name` is NUL-terminated, and `dacl` and `sacl` point into `security`, which lives
    // for the call.
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr().cast_mut(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION
                | LABEL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            dacl,
            sacl,
        )
    };
    win32_result(status)
}

fn check_private(path: &Path, sid: &str) -> io::Result<()> {
    let report = security_report(path)?;
    if acl::is_private(&report, sid) {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "its owner or permission list is not this user and SYSTEM only: {report:?}"
        )))
    }
}

/// The owner and the permission list of a folder.
fn security_report(path: &Path) -> io::Result<acl::Report> {
    let name = wide(path);
    let (mut owner, mut dacl, mut descriptor) = (null_mut(), null_mut(), null_mut());
    // SAFETY: `name` is NUL-terminated and the out pointers are valid locals.
    win32_result(unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    })?;
    // SAFETY: all three come from the call above, and the descriptor is still allocated.
    let report = unsafe { read_report(descriptor, owner, dacl) };
    // SAFETY: the system allocated the descriptor with LocalAlloc; `owner` and `dacl` point into it
    // and are not used after this.
    unsafe { LocalFree(descriptor) };
    report
}

/// # Safety
/// `owner` and `dacl` must point into `descriptor`, which must be allocated.
unsafe fn read_report(
    descriptor: PSECURITY_DESCRIPTOR,
    owner: PSID,
    dacl: *const ACL,
) -> io::Result<acl::Report> {
    let (mut control, mut revision) = (0, 0);
    // SAFETY: the descriptor is allocated, and both out pointers are valid locals.
    if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(acl::Report {
        // SAFETY: the caller keeps the descriptor that holds both allocated.
        owner: unsafe { sid_text(owner) }?,
        // SE_DACL_AUTO_INHERITED says nothing about access: SetNamedSecurityInfoW sets it itself. An
        // entry that was copied down from the parent shows in that entry's own flags.
        protected: control & SE_DACL_PROTECTED != 0,
        // SAFETY: as above.
        entries: unsafe { acl_entries(dacl) }?,
    })
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn win32_result(status: u32) -> io::Result<()> {
    if status == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(status as i32)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::symlink_dir;

    fn user() -> String {
        current_user_sid().expect("the user's SID")
    }

    #[test]
    fn a_new_folder_names_only_this_user_and_system() {
        let root = tempfile::tempdir().expect("a folder");
        let folder = root.path().join("jobs");
        create_private_dir(&folder).expect("the folder");

        let report = security_report(&folder).expect("a report");
        assert!(acl::is_private(&report, &user()), "{report:?}");
    }

    #[test]
    fn an_open_folder_is_made_private_and_a_file_in_it_inherits_that() {
        // The folder is made with the default entries of its parent, so others may read it now.
        let root = tempfile::tempdir().expect("a folder");
        let folder = root.path().join("open");
        fs::create_dir(&folder).expect("a folder");
        let sid = user();

        restrict_dir(&folder).expect("the folder is made private");
        assert!(acl::is_private(&security_report(&folder).expect("a report"), &sid));

        let file = folder.join("record.json");
        fs::write(&file, "{}").expect("a file");
        let report = security_report(&file).expect("a report");
        assert!(report.entries.iter().any(|ace| ace.sid == sid), "{report:?}");
        // Everyone (S-1-1-0) has no access.
        assert!(report.entries.iter().all(|ace| ace.sid != "S-1-1-0"), "{report:?}");
    }

    #[test]
    fn a_link_is_refused_and_its_target_keeps_its_permissions() {
        let root = tempfile::tempdir().expect("a folder");
        let target = root.path().join("shared");
        fs::create_dir(&target).expect("a folder");
        let before = security_report(&target).expect("a report");
        let link = root.path().join("jobs");
        if symlink_dir(&target, &link).is_err() {
            // Creating links may need a setting that this account does not have.
            eprintln!("skipped: no permission to create a folder link");
            return;
        }

        assert!(restrict_dir(&link).is_err(), "a link is refused");
        assert_eq!(
            format!("{:?}", security_report(&target).expect("a report")),
            format!("{before:?}")
        );
    }
}
