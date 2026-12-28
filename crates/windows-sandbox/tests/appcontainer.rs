//! Trial, not connected to the launcher: runs commands in an AppContainer, and in a less
//! privileged one (LPAC), on folders this test creates itself. Each grant is undone on drop.
//! Windows only.

#![cfg(windows)]

#[path = "common/time_limit.rs"]
mod time_limit;

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::ptr::null;
use std::ptr::null_mut;
use std::time::Duration;
use std::time::Instant;
use time_limit::time_limit;
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Security::ACL;
use windows_sys::Win32::Security::Authorization::ACCESS_MODE;
use windows_sys::Win32::Security::Authorization::EXPLICIT_ACCESS_W;
use windows_sys::Win32::Security::Authorization::GRANT_ACCESS;
use windows_sys::Win32::Security::Authorization::GetNamedSecurityInfoW;
use windows_sys::Win32::Security::Authorization::REVOKE_ACCESS;
use windows_sys::Win32::Security::Authorization::SE_FILE_OBJECT;
use windows_sys::Win32::Security::Authorization::SetEntriesInAclW;
use windows_sys::Win32::Security::Authorization::SetNamedSecurityInfoW;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_SID;
use windows_sys::Win32::Security::Authorization::TRUSTEE_IS_UNKNOWN;
use windows_sys::Win32::Security::Authorization::TRUSTEE_W;
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::Security::FreeSid;
use windows_sys::Win32::Security::GetFileSecurityW;
use windows_sys::Win32::Security::Isolation::CreateAppContainerProfile;
use windows_sys::Win32::Security::Isolation::DeleteAppContainerProfile;
use windows_sys::Win32::Security::Isolation::DeriveAppContainerSidFromAppContainerName;
use windows_sys::Win32::Security::SECURITY_CAPABILITIES;
use windows_sys::Win32::Security::SetFileSecurityW;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_EXECUTE;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::FILE_GENERIC_WRITE;
use windows_sys::Win32::Storage::FileSystem::FILE_READ_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::FILE_TRAVERSE;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::System::Threading::CreateProcessW;
use windows_sys::Win32::System::Threading::DeleteProcThreadAttributeList;
use windows_sys::Win32::System::Threading::EXTENDED_STARTUPINFO_PRESENT;
use windows_sys::Win32::System::Threading::GetExitCodeProcess;
use windows_sys::Win32::System::Threading::InitializeProcThreadAttributeList;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY;
use windows_sys::Win32::System::Threading::PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES;
use windows_sys::Win32::System::Threading::PROCESS_INFORMATION;
use windows_sys::Win32::System::Threading::STARTUPINFOEXW;
use windows_sys::Win32::System::Threading::TerminateProcess;
use windows_sys::Win32::System::Threading::UpdateProcThreadAttribute;
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::core::PWSTR;

/// HRESULT_FROM_WIN32(ERROR_ALREADY_EXISTS).
const ALREADY_EXISTS: i32 = 0x800700B7_u32 as i32;
const TIMEOUT_MS: u32 = 60_000;
const DACL: u32 = DACL_SECURITY_INFORMATION;
/// Opts the process out of the ALL APPLICATION PACKAGES group, which makes it LPAC.
const OPT_OUT_OF_ALL_APPLICATION_PACKAGES: u32 = 1;
/// CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE.
const INHERIT_TO_CHILDREN: u32 = 0x3;
const READ_WRITE_EXECUTE: u32 = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE;
/// Passes through a folder and reads its attributes, but lists nothing and reads no contents.
const TRAVERSE_AND_ATTRIBUTES: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES;

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain([0]).collect()
}

fn git_program(name: &str) -> String {
    let program_files = std::env::var("ProgramFiles").expect("ProgramFiles");
    format!(r"{program_files}\Git\{name}")
}

/// A profile for this test run. Its package SID is what the folders are granted to.
struct Profile {
    name: Vec<u16>,
    sid: *mut c_void,
}

impl Profile {
    fn create() -> Self {
        let tag = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let name = wide(&format!("YukiOshiTrial{}x{tag:x}", std::process::id()));
        let mut sid = null_mut();
        // SAFETY: the strings are NUL terminated and outlive the call; the SID is freed in Drop.
        let code = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if code == ALREADY_EXISTS {
            // SAFETY: as above.
            let code =
                unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) };
            assert!(code >= 0, "DeriveAppContainerSidFromAppContainerName: {code:#x}");
        } else {
            assert!(code >= 0, "CreateAppContainerProfile: {code:#x}");
        }
        Self { name, sid }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: the SID and the name come from the calls in `create`.
        unsafe {
            FreeSid(self.sid);
            DeleteAppContainerProfile(self.name.as_ptr());
        }
    }
}

/// An access grant for the profile on one folder, inherited by what is inside it. Dropping it
/// writes the folder's original DACL back.
struct Grant {
    path: Vec<u16>,
    original: Vec<u8>,
}

impl Grant {
    fn new(folder: &Path, profile: &Profile, access: u32) -> Self {
        let path = wide(folder.to_str().expect("utf-8 path"));
        let original = security_bytes(&path);
        let mut old_acl: *mut ACL = null_mut();
        let mut descriptor = null_mut();
        // SAFETY: the path is NUL terminated; the descriptor is freed below.
        let code = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL,
                null_mut(),
                null_mut(),
                &mut old_acl,
                null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(code, 0, "GetNamedSecurityInfoW");
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: INHERIT_TO_CHILDREN,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: profile.sid as PWSTR,
            },
        };
        let mut new_acl: *mut ACL = null_mut();
        // SAFETY: the entry and the old DACL outlive the call; the new DACL is freed below.
        let code = unsafe { SetEntriesInAclW(1, &entry, old_acl, &mut new_acl) };
        assert_eq!(code, 0, "SetEntriesInAclW");
        // SAFETY: the path is NUL terminated and the new DACL is valid.
        let code = unsafe {
            SetNamedSecurityInfoW(
                path.as_ptr() as PWSTR,
                SE_FILE_OBJECT,
                DACL,
                null_mut(),
                null_mut(),
                new_acl,
                null_mut(),
            )
        };
        assert_eq!(code, 0, "SetNamedSecurityInfoW");
        // SAFETY: both were allocated by the calls above.
        unsafe {
            LocalFree(new_acl.cast());
            LocalFree(descriptor);
        }
        Self { path, original }
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        // Windows keeps the mark "filled by inheritance" (0x0400) only when it is asked to (0x0100).
        // Both are in the control word, bytes 2 and 3 of a self-relative descriptor.
        let mut original = self.original.clone();
        if original[3] & 0x04 != 0 {
            original[3] |= 0x01;
        }
        // SAFETY: the path is NUL terminated; the bytes are a descriptor read before the grant.
        let ok = unsafe {
            SetFileSecurityW(self.path.as_ptr(), DACL, original.as_mut_ptr().cast::<c_void>())
        };
        assert_ne!(ok, 0, "SetFileSecurityW");
    }
}

/// Traverse and read attributes on each folder above a granted folder, for this profile only. Not
/// inherited, so nothing inside those folders gets it. PowerShell starts in the drive root when it
/// cannot read the attributes of the folders above its own folder, so the container needs this to
/// start in the granted folder. Drop removes this profile's entries only, so another job's entries on
/// the same folders stay in place (a saved copy of the whole list would not allow that).
struct ParentGrant<'a> {
    paths: Vec<Vec<u16>>,
    profile: &'a Profile,
    /// A folder above could not be changed, as for every user without administrator rights.
    denied: bool,
}

/// What the command sandbox puts before a PowerShell script (packages/sandbox/src/appcontainer.ts): a
/// drive rooted at the folder needs nothing of the folders above it.
fn move_to(folder: &str) -> String {
    let quoted = format!("'{}'", folder.replace('\'', "''"));
    format!(
        "if ((Get-Location).ProviderPath -ne {quoted}) {{ $null = New-PSDrive -Name Project \
         -PSProvider FileSystem -Root {quoted} -Scope Global; Set-Location Project:\\ }}; "
    )
}

impl<'a> ParentGrant<'a> {
    fn new(folder: &Path, profile: &'a Profile) -> Self {
        let mut grant = Self { paths: Vec::new(), profile, denied: false };
        // The drive root is left as Windows has it.
        for parent in folder.ancestors().skip(1).take_while(|part| part.parent().is_some()) {
            let path = wide(parent.to_str().expect("utf-8 path"));
            // A user without administrator rights may not change C:\Users. The program passes over
            // such a folder too.
            if change_entry(&path, profile.sid, GRANT_ACCESS, TRAVERSE_AND_ATTRIBUTES, 0) {
                grant.paths.push(path);
            } else {
                eprintln!("not allowed to change {}", parent.display());
                grant.denied = true;
            }
        }
        grant
    }
}

impl Drop for ParentGrant<'_> {
    fn drop(&mut self) {
        for path in &self.paths {
            assert!(change_entry(path, self.profile.sid, REVOKE_ACCESS, 0, 0), "undo was denied");
        }
    }
}

/// Adds the entries of `sid` to one folder's access list, or with REVOKE_ACCESS removes them. The
/// rest of the list is kept, and inheritance is not changed. False when this user may not change it.
fn change_entry(
    path: &[u16],
    sid: *mut c_void,
    mode: ACCESS_MODE,
    access: u32,
    inheritance: u32,
) -> bool {
    let mut old_acl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: the path is NUL terminated; the descriptor is freed below.
    let code = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL,
            null_mut(),
            null_mut(),
            &mut old_acl,
            null_mut(),
            &mut descriptor,
        )
    };
    assert_eq!(code, 0, "GetNamedSecurityInfoW");
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: mode,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid as PWSTR,
        },
    };
    let mut new_acl: *mut ACL = null_mut();
    // SAFETY: the entry and the old list outlive the call; the new list is freed below.
    let code = unsafe { SetEntriesInAclW(1, &entry, old_acl, &mut new_acl) };
    assert_eq!(code, 0, "SetEntriesInAclW");
    // SAFETY: the path is NUL terminated and the new list is valid.
    let code = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr() as PWSTR,
            SE_FILE_OBJECT,
            DACL,
            null_mut(),
            null_mut(),
            new_acl,
            null_mut(),
        )
    };
    // SAFETY: both were allocated by the calls above.
    unsafe {
        LocalFree(new_acl.cast());
        LocalFree(descriptor);
    }
    assert!(code == 0 || code == ERROR_ACCESS_DENIED, "SetNamedSecurityInfoW: {code}");
    code == 0
}

/// The folder's DACL as the self-relative descriptor bytes Windows keeps.
fn security_bytes(path: &[u16]) -> Vec<u8> {
    let mut needed = 0u32;
    // SAFETY: a null buffer with length zero only asks for the size.
    unsafe { GetFileSecurityW(path.as_ptr(), DACL, null_mut(), 0, &mut needed) };
    let mut bytes = vec![0u8; needed as usize];
    // SAFETY: the buffer has the size that was asked for.
    let ok = unsafe {
        GetFileSecurityW(path.as_ptr(), DACL, bytes.as_mut_ptr().cast(), needed, &mut needed)
    };
    assert_ne!(ok, 0, "GetFileSecurityW");
    bytes
}

/// Starts `command` through cmd.exe in the profile, in `folder`, and returns the exit code, or
/// None when it did not end in time (it is then killed).
fn run_in(profile: &Profile, lpac: bool, folder: &Path, command: &str) -> Option<u32> {
    let mut capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let mut policy = OPT_OUT_OF_ALL_APPLICATION_PACKAGES;
    let attribute_count = if lpac { 2 } else { 1 };
    let mut size = 0usize;
    // SAFETY: a null list only asks for the size; the call fails with that size set.
    unsafe { InitializeProcThreadAttributeList(null_mut(), attribute_count, 0, &mut size) };
    let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
    let list = storage.as_mut_ptr().cast();
    // SAFETY: the list has the size asked for above.
    let ok = unsafe { InitializeProcThreadAttributeList(list, attribute_count, 0, &mut size) };
    assert_ne!(ok, 0, "InitializeProcThreadAttributeList");
    // SAFETY: the values outlive the list's use in CreateProcessW below.
    let ok = unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&mut capabilities as *mut SECURITY_CAPABILITIES).cast(),
            size_of::<SECURITY_CAPABILITIES>(),
            null_mut(),
            null_mut(),
        )
    };
    assert_ne!(ok, 0, "UpdateProcThreadAttribute");
    if lpac {
        // SAFETY: as above; the policy is one DWORD.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY as usize,
                (&mut policy as *mut u32).cast(),
                size_of::<u32>(),
                null_mut(),
                null_mut(),
            )
        };
        assert_ne!(ok, 0, "UpdateProcThreadAttribute (LPAC)");
    }
    // SAFETY: STARTUPINFOEXW and PROCESS_INFORMATION are plain structs; zero is a valid start.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = list;
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // /S strips only the first and last quote, so a command that starts with a quoted program
    // (`"...\\sh.exe" -c "..."`) reaches cmd.exe whole.
    let mut line = wide(&format!("cmd.exe /S /c \"{command}\""));
    let cwd = wide(folder.to_str().expect("utf-8 path"));
    // SAFETY: the command line and folder are NUL terminated and outlive the call; no handle is
    // inherited.
    let ok = unsafe {
        CreateProcessW(
            null(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW,
            null(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    // SAFETY: the list was initialised above and is not used after this.
    unsafe { DeleteProcThreadAttributeList(list) };
    assert_ne!(ok, 0, "CreateProcessW: {}", std::io::Error::last_os_error());
    Some(wait(info, TIMEOUT_MS))
}

/// Waits for the process, kills it on timeout, and closes its handles.
fn wait(info: PROCESS_INFORMATION, timeout: u32) -> u32 {
    // SAFETY: the handles come from CreateProcessW and are closed here once.
    unsafe {
        if WaitForSingleObject(info.hProcess, timeout) == WAIT_TIMEOUT {
            TerminateProcess(info.hProcess, 1);
            WaitForSingleObject(info.hProcess, timeout);
        }
        let mut code = 0u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hThread);
        CloseHandle(info.hProcess);
        code
    }
}

/// Folders of the test's own, in a temporary folder inside the user's profile.
struct Layout {
    _root: tempfile::TempDir,
    granted: std::path::PathBuf,
    private: std::path::PathBuf,
    outside: std::path::PathBuf,
}

impl Layout {
    fn new() -> Self {
        let profile = std::env::var_os("USERPROFILE").expect("USERPROFILE");
        let root = tempfile::tempdir_in(profile).expect("temporary folder");
        let granted = root.path().join("granted");
        let private = root.path().join("private").join(".ssh");
        let outside = root.path().join("outside");
        for folder in [&granted, &private, &outside] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(private.join("id_test"), "PRIVATE-SECRET").unwrap();
        std::fs::write(outside.join("file"), "outside").unwrap();
        Self { _root: root, granted, private, outside }
    }
}

#[test]
fn container_writes_in_a_granted_folder_and_nowhere_else() {
    let _limit = time_limit("container_writes_in_a_granted_folder_and_nowhere_else");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    assert_eq!(run_in(&profile, false, &layout.granted, "echo ok> done"), Some(0));
    assert!(layout.granted.join("done").exists());
    let outside_write = format!("echo x> \"{}\\new\"", layout.outside.display());
    // The write outside must fail: its exit code is not zero, and no file is made.
    let code = run_in(&profile, false, &layout.granted, &outside_write);
    assert_ne!(code, Some(0), "a write outside the granted folder reported success");
    assert!(!layout.outside.join("new").exists());
}

#[test]
fn container_cannot_read_a_private_file_without_grant() {
    let _limit = time_limit("container_cannot_read_a_private_file_without_grant");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    let secret = layout.private.join("id_test");
    let script = format!("type \"{}\" > \"{}\\leak\"", secret.display(), layout.granted.display());
    let _ = run_in(&profile, false, &layout.granted, &script);
    let leaked = std::fs::read_to_string(layout.granted.join("leak")).unwrap_or_default();
    assert!(!leaked.contains("PRIVATE-SECRET"), "the container read the private file");
}

#[test]
fn container_runs_powershell_and_msys_shell_next_to_an_outside_one() {
    let _limit = time_limit("container_runs_powershell_and_msys_shell_next_to_an_outside_one");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    let parents = ParentGrant::new(&layout.granted, &profile);
    let start =
        if parents.denied { move_to(&layout.granted.display().to_string()) } else { String::new() };
    let mut outside = Command::new(git_program(r"usr\bin\sh.exe"))
        .args(["-c", "read line"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let shell = format!("\"{}\" -c \"echo ok > sh-done\"", git_program(r"usr\bin\sh.exe"));
    let code = run_in(&profile, false, &layout.granted, &shell);
    // run_in gives the child no standard handles, unlike the launcher, which gives it its pipes. The
    // command's output goes to files in the granted folder, so PowerShell has real handles, and its
    // error text is kept for the message when it fails.
    let powershell = run_in(
        &profile,
        false,
        &layout.granted,
        &format!("powershell.exe -NoProfile -Command \"{start}'ps' > ps-done\" > ps-out 2> ps-err"),
    );
    outside.kill().unwrap();
    outside.wait().unwrap();
    let powershell_error =
        std::fs::read_to_string(layout.granted.join("ps-err")).unwrap_or_default();
    // The known limit that the launcher's MSYS warning names: while an MSYS program runs outside the
    // sandbox, an MSYS program inside it cannot start and ends with STATUS_DLL_INIT_FAILED (0xC0000142).
    // This run calls the container directly, so the launcher's warning is not printed here; the decision
    // behind it is tested in msys_check.rs.
    assert_eq!(code, Some(0xC000_0142), "sh in the container: expected the known MSYS limit");
    assert!(!layout.granted.join("sh-done").exists(), "sh wrote while the limit applies");
    assert_eq!(powershell, Some(0), "powershell in the container: {powershell_error}");
    assert!(layout.granted.join("ps-done").exists(), "powershell did not write");
}

/// Each shell writes its working folder into a file in the granted folder. The file is named by the
/// absolute path, so a shell that fell back to another folder still writes it, and the content shows
/// where it started.
#[test]
fn container_starts_each_shell_in_the_working_folder() {
    let _limit = time_limit("container_starts_each_shell_in_the_working_folder");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    let parents = ParentGrant::new(&layout.granted, &profile);
    let granted = layout.granted.display().to_string();
    // With every folder above open, PowerShell must start there by itself. Otherwise it is moved.
    let start = if parents.denied {
        eprintln!("a folder above is closed to this user: PowerShell is checked with the move");
        move_to(&granted)
    } else {
        String::new()
    };
    let sh = format!("\"{}\" -c \"pwd -W > cwd-sh\"", git_program(r"usr\bin\sh.exe"));
    // STATUS_DLL_INIT_FAILED: the known limit while an MSYS program runs outside, as the other test's does.
    match run_in(&profile, false, &layout.granted, &sh) {
        Some(0xC000_0142) => eprintln!("an MSYS program runs outside: sh is not tested"),
        code => {
            assert_eq!(code, Some(0), "sh in the container");
            let written =
                std::fs::read_to_string(layout.granted.join("cwd-sh")).unwrap_or_default();
            let written = written.trim().replace('/', "\\");
            assert!(written.eq_ignore_ascii_case(&granted), "sh started in {written:?}");
        }
    }
    let mut shells = vec![
        ("cmd", format!("cd > \"{granted}\\cwd-cmd\"")),
        (
            "powershell",
            format!(
                "powershell.exe -NoProfile -Command \"{start}[IO.File]::WriteAllText('{granted}\\cwd-powershell', (Get-Location).ProviderPath)\""
            ),
        ),
    ];
    let pwsh =
        format!(r"{}\PowerShell\7\pwsh.exe", std::env::var("ProgramFiles").expect("ProgramFiles"));
    if Path::new(&pwsh).is_file() {
        shells.push((
            "pwsh",
            format!(
                "\"{pwsh}\" -NoProfile -Command \"{start}[IO.File]::WriteAllText('{granted}\\cwd-pwsh', (Get-Location).ProviderPath)\""
            ),
        ));
    } else {
        eprintln!("PowerShell 7 is not installed: not tested");
    }
    for (name, command) in shells {
        let code = run_in(&profile, false, &layout.granted, &command);
        assert_eq!(code, Some(0), "{name} in the container");
        let written =
            std::fs::read_to_string(layout.granted.join(format!("cwd-{name}"))).unwrap_or_default();
        assert!(
            written.trim().trim_end_matches('\\').eq_ignore_ascii_case(&granted),
            "{name} started in {written:?}, not in {granted}"
        );
    }
}

#[test]
fn container_cannot_list_or_read_the_folders_above_its_grant() {
    let _limit = time_limit("container_cannot_list_or_read_the_folders_above_its_grant");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    let _parents = ParentGrant::new(&layout.granted, &profile);
    let above = layout.granted.parent().expect("a folder above the grant").to_path_buf();
    std::fs::write(above.join("sibling"), "SIBLING-SECRET").unwrap();
    let granted = layout.granted.display().to_string();
    let listing = format!("dir \"{}\" > \"{granted}\\listing\" 2>&1", above.display());
    let _ = run_in(&profile, false, &layout.granted, &listing);
    let listed = std::fs::read_to_string(layout.granted.join("listing")).unwrap_or_default();
    assert!(
        !listed.contains("sibling") && !listed.contains("private"),
        "the container listed the folder above its grant: {listed}"
    );
    let read = format!("type \"{}\\sibling\" > \"{granted}\\leak\" 2>&1", above.display());
    let _ = run_in(&profile, false, &layout.granted, &read);
    let leaked = std::fs::read_to_string(layout.granted.join("leak")).unwrap_or_default();
    assert!(!leaked.contains("SIBLING-SECRET"), "the container read a file above its grant");
}

#[test]
fn parent_grant_is_undone_byte_for_byte() {
    let _limit = time_limit("parent_grant_is_undone_byte_for_byte");
    let layout = Layout::new();
    let profile = Profile::create();
    let above = layout.granted.parent().expect("a folder above the grant");
    let path = wide(above.to_str().unwrap());
    let before = security_bytes(&path);
    {
        let _parents = ParentGrant::new(&layout.granted, &profile);
        assert_ne!(security_bytes(&path), before, "the parent grant changed nothing");
    }
    assert_eq!(security_bytes(&path), before, "the folder above the grant changed");
}

#[test]
fn lpac_container_runs_with_a_grant() {
    let _limit = time_limit("lpac_container_runs_with_a_grant");
    let layout = Layout::new();
    let profile = Profile::create();
    let _grant = Grant::new(&layout.granted, &profile, READ_WRITE_EXECUTE);
    assert_eq!(run_in(&profile, true, &layout.granted, "echo ok> lpac-done"), Some(0));
    assert!(layout.granted.join("lpac-done").exists());
}

#[test]
fn grant_is_undone_byte_for_byte() {
    let _limit = time_limit("grant_is_undone_byte_for_byte");
    let layout = Layout::new();
    let profile = Profile::create();
    let path = wide(layout.granted.to_str().unwrap());
    let before = security_bytes(&path);
    {
        let _grant = Grant::new(&layout.granted, &profile, FILE_GENERIC_READ);
        assert_ne!(security_bytes(&path), before, "the grant changed nothing");
    }
    assert_eq!(security_bytes(&path), before, "the folder's permissions changed");
}

#[test]
fn grant_on_50000_files_is_timed() {
    let _limit = time_limit("grant_on_50000_files_is_timed");
    let layout = Layout::new();
    let profile = Profile::create();
    let bulk = layout.granted.join("bulk");
    std::fs::create_dir_all(&bulk).unwrap();
    for index in 0..50_000 {
        std::fs::write(bulk.join(format!("f{index}")), b"x").unwrap();
    }
    let started = Instant::now();
    let grant = Grant::new(&bulk, &profile, FILE_GENERIC_READ);
    let granting = started.elapsed();
    let started = Instant::now();
    drop(grant);
    eprintln!("50000 files: grant {granting:?}, undo {:?}", started.elapsed());
}
