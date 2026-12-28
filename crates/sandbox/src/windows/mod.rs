//! The Windows sandbox. The backend starts `yukioshi-sandbox-windows` with a job's plan, and the
//! launcher runs the program in an AppContainer that can read and write only what the plan names.
//!
//! Nothing here has run on a real Windows computer yet. The plan, its checks and the wiring are
//! tested on every system; the Windows calls are tested only on Windows. The launch is opt-in until
//! it has passed there (tasks/windows-sandbox-design.md). Every failure refuses the job: the
//! program does not start and the network level is never widened.

mod acl;
mod appcontainer;
mod lock;
mod process;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Windows, SHGetKnownFolderPath,
};
use windows_sys::core::{GUID, PWSTR};
use yukioshi_agent_protocol::{HostNotes, Network, ProcessSpec};

use crate::error::SandboxError;
use crate::plan::{self, Launcher, Plan, PlanRoot, plain_path};
use crate::profile::Profile;
use crate::record;
use crate::sandbox::WindowsOptions;

use acl::Change;
use appcontainer::Container;

/// The launcher is an absolute path to a file. Anything else is not started.
pub(crate) fn launcher_ready(launcher: &Path) -> bool {
    launcher.is_absolute() && launcher.is_file()
}

/// Hands the program to the launcher with the job's plan. The launcher's own folder must not be
/// writable by the program, or the program could replace the launcher.
pub(crate) fn wrap(
    options: &WindowsOptions,
    profile: &Profile,
    mut spec: ProcessSpec,
    backend: &Path,
    endpoint: Option<&Path>,
    notes: Option<&HostNotes>,
) -> Result<ProcessSpec, SandboxError> {
    let unavailable = |why: String| {
        SandboxError::Unavailable {
        why,
        fix: "turn the Windows sandbox off by your own setting, or repair the install; the job is not started without it".to_owned(),
    }
    };
    if !launcher_ready(&options.launcher) {
        return Err(crate::sandbox::windows_launcher_missing(&options.launcher));
    }
    let launcher = fs::canonicalize(&options.launcher)
        .map(|path| plain_path(&path))
        .map_err(|error| unavailable(format!("the Windows launcher cannot be read: {error}")))?;
    let program = fs::canonicalize(&spec.program)
        .map(|path| plain_path(&path))
        .map_err(|error| unavailable(format!("the program cannot be read: {error}")))?;
    let program_folder = program
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| unavailable("the program has no folder".to_owned()))?;

    let state = crate::windows_state_folder(backend);
    fs::create_dir_all(state.join("temp"))?;

    let mut plan = Plan::from_profile(profile, &spec.cwd, &state)?;
    plan.container = endpoint.and_then(yukioshi_agent_protocol::job_container_name);
    if plan.roots.iter().any(|root| root.write && plan::path_is_within(&launcher, &root.path)) {
        return Err(SandboxError::Refused(format!(
            "the Windows launcher {} is inside a folder the program may write",
            launcher.display()
        )));
    }
    // The program's own folder is read only, so that the libraries beside it load. A folder that
    // holds the home folder or anything hidden is refused rather than shown.
    let holds_secrets = profile
        .home
        .as_ref()
        .is_some_and(|home| plan::path_is_within(home, &program_folder))
        || profile.hidden.iter().any(|target| plan::path_is_within(&target.path, &program_folder));
    if holds_secrets {
        return Err(SandboxError::Refused(format!(
            "the folder {} of the program holds the home folder or a hidden folder",
            program_folder.display()
        )));
    }
    plan::add_read_only_folder(&mut plan.roots, plain_path(&program_folder));
    plan.check_state().map_err(SandboxError::Refused)?;
    // The launcher cannot speak to the job, so what it will not be able to do is looked at here.
    if let Some(notes) = notes {
        let system = system_folders().map_err(&unavailable)?;
        let above = folders_above(&plan.roots, &system).map_err(SandboxError::Refused)?;
        if above.into_iter().any(|folder| !acl::may_change(folder)) {
            notes.warn_once(PASS_DENIED_NOTE);
        }
    }
    // The scratch folder is made last: nothing after this can refuse and leave it behind.
    let scratch = state.join("temp").join(appcontainer::new_name());
    fs::create_dir(&scratch)?;
    plan.roots.push(PlanRoot { path: plain_path(&scratch), folder: true, write: true });

    let temp = scratch.display().to_string();
    spec.env_set.insert("TEMP".to_owned(), temp.clone());
    spec.env_set.insert("TMP".to_owned(), temp);

    let mut args = vec![
        OsString::from("--plan"),
        OsString::from(plan.to_json()),
        OsString::from("--"),
        program.into_os_string(),
    ];
    args.append(&mut spec.args);
    spec.program = launcher;
    spec.args = args;
    Ok(spec)
}

/// Runs the launcher: `--plan <plan json> -- <program> [arguments]`. Returns the exit code of the
/// program, or 125 when it was not run.
pub fn run_launcher(args: &[OsString]) -> i32 {
    match launch(args) {
        Ok(code) => code as i32,
        Err(message) => {
            eprintln!("yukioshi-sandbox-windows: {message}; the program was not run");
            125
        }
    }
}

fn launch(args: &[OsString]) -> Result<u32, String> {
    // `--sweep <state folder>` only takes back what launches that died left behind.
    if let [flag, state] = args
        && flag == OsStr::new("--sweep")
    {
        let _lock = lock::acquire(lock::SWEEP_WAIT)?;
        sweep(Path::new(state))?;
        return Ok(0);
    }
    let [flag, json, separator, program, rest @ ..] = args else {
        return Err("the launcher is called with --plan <plan> -- <program> [arguments]".into());
    };
    if flag != OsStr::new("--plan") || separator != OsStr::new("--") {
        return Err("the launcher is called with --plan <plan> -- <program> [arguments]".into());
    }
    let json = json.to_str().ok_or("the plan is not text")?;
    let plan = Plan::from_json(json)?;
    // Dropped at the end of this launch: the session is declared later, so it takes its grants back first.
    let _scratch = Scratch::of(&plan);
    let program = PathBuf::from(program);
    if !program.is_absolute() {
        return Err("the program path is not absolute".into());
    }
    // Before anything is granted: a folder that cannot be shown safely refuses the whole job.
    for root in &plan.roots {
        check_path(&root.path)?;
    }
    for target in &plan.hidden {
        check_path(&target.path)?;
    }
    plan.check_state()?;
    // A launcher that died before it could take its grants back leaves them behind; they are
    // taken back first (in the block below). What cannot be taken back keeps its record, and a
    // container with a record is not used again.
    // A job's program takes a free one of the job's containers, which its pipe names.
    let names = match &plan.container {
        Some(base) => yukioshi_agent_protocol::job_container_slots(base),
        None => vec![appcontainer::new_name()],
    };
    // The sweep and the record are one step under the grant lock: another job must not see this record
    // half written, and must not sweep it before it is granted.
    let (record, container) = {
        let _lock = lock::acquire(lock::JOB_WAIT)?;
        sweep(&plan.state)?;
        start_container(&plan, &names)?
    };
    let mut session = Session {
        container: Some(container),
        record,
        applied: Vec::new(),
        passed: Vec::new(),
        restore: Vec::new(),
    };
    let granted = session.grant(&plan);
    let outcome = granted.and_then(|()| {
        let container = session.container.as_ref().ok_or("the profile is gone")?;
        process::run(&program, rest, &plan.cwd, container)
    });
    let released = session.release();
    match (outcome, released) {
        (Ok(code), Ok(())) => Ok(code),
        (Ok(code), Err(error)) => {
            eprintln!(
                "yukioshi-sandbox-windows: the grants were not all taken back ({error}); the next start will take them back"
            );
            Ok(code)
        }
        (Err(error), _) => Err(error),
    }
}

/// Creates the profile under the first free name, with its grant record written before it. A name
/// whose record is there belongs to a running program (the sweep removed the records of dead ones);
/// a profile without a record is skipped too.
fn start_container(plan: &Plan, names: &[String]) -> Result<(PathBuf, Container), String> {
    let mut refused = String::from("every container of this job is in use");
    for name in names {
        if record::name_is_taken(&plan.state, name) {
            continue;
        }
        let record = write_record(&plan.state, name, plan)?;
        match Container::create(name, plan.network == Network::Full) {
            Ok(container) => return Ok((record, container)),
            Err(error) => {
                let _ = fs::remove_file(&record);
                refused = error;
            }
        }
    }
    Err(refused)
}

/// The scratch folders of one launch. They are removed when the launch ends, however it ends; a launch
/// that crashed leaves them to `sweep`.
struct Scratch {
    state: PathBuf,
    paths: Vec<PathBuf>,
}

impl Scratch {
    fn of(plan: &Plan) -> Scratch {
        Scratch {
            state: plan.state.clone(),
            paths: plan.roots.iter().map(|root| root.path.clone()).collect(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = plan::remove_scratch(&self.state, &self.paths) {
            eprintln!("yukioshi-sandbox-windows: {error}");
        }
    }
}

/// The grants of one launch. Each path that was changed is listed, so that release can take it back.
struct Session {
    container: Option<Container>,
    record: PathBuf,
    applied: Vec<PathBuf>,
    /// The folders above the granted paths that got a pass-through entry.
    passed: Vec<PathBuf>,
    /// The paths whose inheritance this launch stopped, outer folders first. Their inheritance is turned
    /// on again when the grant is taken back, and only then.
    restore: Vec<plan::Restore>,
}

impl Session {
    fn grant(&mut self, plan: &Plan) -> Result<(), String> {
        let _lock = lock::acquire(lock::JOB_WAIT)?;
        let sid = match &self.container {
            Some(container) => container.sid(),
            None => return Err("the profile is gone".into()),
        };
        // A read-only folder inside a writable one is not granted here: it is shielded below, since the
        // writable folder's entry would be inherited into it.
        let system = system_folders()?;
        let writable: Vec<&PathBuf> =
            plan.roots.iter().filter(|root| root.write).map(|root| &root.path).collect();
        for root in &plan.roots {
            let inside_writable =
                writable.iter().any(|folder| plan::strictly_within(&root.path, folder));
            let change = match (root.write, inside_writable) {
                (true, _) => {
                    if plan::in_system_folder(&root.path.to_string_lossy(), &system)? {
                        return Err(format!(
                            "the program may not write in the system folder {}",
                            root.path.display()
                        ));
                    }
                    // Without the right to delete children, the program cannot delete or rename a
                    // protected folder directly inside this one.
                    let access =
                        if root.folder { acl::MODIFY_NO_CHILD_DELETE } else { acl::MODIFY };
                    Change::Allow { access, folder: root.folder }
                }
                (false, true) => continue,
                (false, false) => {
                    // Windows already lets every app package read the system and program folders.
                    // Granting them would change thousands of files that the user does not own.
                    if plan::in_system_folder(&root.path.to_string_lossy(), &system)? {
                        continue;
                    }
                    Change::Allow { access: acl::READ_AND_RUN, folder: root.folder }
                }
            };
            self.apply(&root.path, sid, change)?;
        }
        // Read-only and hidden paths inside a writable folder (and the folders between them and it),
        // outer folders first. A deny entry does not restrain the program, so each one has inheritance
        // stopped instead.
        for shield in plan::shields(&plan.roots, &plan.hidden) {
            self.shield(&shield, sid)?;
        }
        // The folders above each granted path, so that the program can pass through them to it: PowerShell
        // starts in the drive root when it cannot read the attributes of the folders above its own folder.
        // Given after the shields, which would take the entry away again.
        let above = folders_above(&plan.roots, &system)?;
        for folder in above {
            // Written down first, so that a sweep takes the entry back after a crash.
            add_to_record(&passed_file(&self.record), &folder.display().to_string())?;
            self.passed.push(folder.to_path_buf());
            // `false` (denied) is told to the job by `wrap`.
            acl::pass_through(folder, sid, true)?;
        }
        // The program may not create or change anything directly in the state folder, where the
        // grant records are. Only the folder itself is denied, so the scratch folders below it stay
        // writable.
        self.apply(&plan.state, sid, Change::Deny { access: acl::WRITE_DENY, folder: false })?;
        Ok(())
    }

    /// Stops inheritance on one path and gives the program what the shield allows. The record is written
    /// before the change, with the mark that says whether inheritance must be turned on again.
    fn shield(&mut self, shield: &plan::Shield, sid: *mut std::ffi::c_void) -> Result<(), String> {
        let copied = acl::entries_to_copy(&shield.path, sid)?;
        add_to_record(&self.record, &plan::record_line(&shield.path, copied.as_deref()))?;
        self.applied.push(shield.path.clone());
        if let Some(copied) = copied {
            self.restore.push(plan::Restore { path: plan::path_text(&shield.path), copied });
        }
        match shield.access {
            plan::ShieldAccess::Nothing => acl::protect(&shield.path, sid, None, shield.folder),
            plan::ShieldAccess::ReadAndRun => {
                acl::protect(&shield.path, sid, Some(acl::READ_AND_RUN), shield.folder)
            }
            plan::ShieldAccess::Guarded => {
                if !shield.folder {
                    return Err(format!(
                        "{} is guarded but is not a folder",
                        shield.path.display()
                    ));
                }
                acl::guard(&shield.path, sid)
            }
        }
    }

    fn apply(
        &mut self,
        path: &Path,
        sid: *mut std::ffi::c_void,
        change: Change,
    ) -> Result<(), String> {
        acl::apply(path, sid, change)?;
        self.applied.push(path.to_path_buf());
        Ok(())
    }

    /// Takes back every grant, then deletes the profile. If a grant cannot be taken back the record
    /// stays, so that the next start retries it.
    fn release(&mut self) -> Result<(), String> {
        let Some(container) = self.container.as_ref() else {
            return Ok(());
        };
        let _lock = lock::acquire(lock::JOB_WAIT)?;
        let mut failures = Vec::new();
        // A path the command deleted took its entry with it. That is not a failure.
        for path in self.applied.iter().filter(|path| !gone(path)) {
            if let Err(error) = acl::apply(path, container.sid(), Change::Revoke) {
                failures.push(error);
            }
        }
        for path in self.passed.iter().filter(|path| !gone(path)) {
            if let Err(error) = acl::pass_through(path, container.sid(), false) {
                failures.push(error);
            }
        }
        // Inheritance comes back only after every entry of this job is gone, outer folders first.
        if failures.is_empty() {
            for stopped in self.restore.iter().filter(|stopped| !gone(Path::new(&stopped.path))) {
                if let Err(error) = restore_inheritance(stopped, container.sid()) {
                    failures.push(error);
                }
            }
        }
        if !failures.is_empty() {
            return Err(failures.join("; "));
        }
        remove_record(&self.record).map_err(|error| error.to_string())?;
        self.applied.clear();
        self.passed.clear();
        self.restore.clear();
        self.container = None;
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

const PASS_DENIED_NOTE: &str = "Windows does not let this account add the sandbox's pass-through \
    permission to a folder above the project, such as C:\\Users. PowerShell started inside the job may \
    begin in the drive root: change to the project folder first (cmd and Git Bash start there).";

/// The folders above the granted paths that the program must pass through. A folder that is granted,
/// or lies in a granted one, has its rights already; the drive root and the system folders are left.
fn folders_above<'a>(roots: &'a [PlanRoot], system: &[String]) -> Result<Vec<&'a Path>, String> {
    let mut above: Vec<&Path> = Vec::new();
    for root in roots {
        for part in root.path.ancestors().skip(1).take_while(|part| part.parent().is_some()) {
            let granted = roots.iter().any(|other| {
                plan::same_path(part, &other.path) || plan::strictly_within(part, &other.path)
            });
            if granted
                || above.iter().any(|seen| plan::same_path(seen, part))
                || plan::in_system_folder(&part.to_string_lossy(), system)?
            {
                continue;
            }
            above.push(part);
        }
    }
    Ok(above)
}

/// The Windows folder and the program folders, as Windows reports them. An error here refuses the
/// job: the environment is not used, since a missing or changed variable would open a system folder.
fn system_folders() -> Result<Vec<String>, String> {
    [&FOLDERID_Windows, &FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86]
        .into_iter()
        .map(known_folder)
        .collect()
}

fn known_folder(id: &GUID) -> Result<String, String> {
    let mut path: PWSTR = null_mut();
    // SAFETY: the id is a constant GUID that lives across the call; on success the call sets `path`
    // to a buffer that is freed once below.
    let code = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut path) };
    if code < 0 {
        return Err(format!("cannot find a Windows folder: {code:#x}"));
    }
    // SAFETY: on success `path` is NUL terminated and lives until CoTaskMemFree below.
    let text = unsafe {
        let len = (0..).take_while(|&index| *path.add(index) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(path, len));
        CoTaskMemFree(path.cast());
        text
    };
    Ok(text)
}

/// Refuses a path the grants cannot be made on safely: a network path, a drive root, a missing
/// path, or one that is a link or goes through a link.
fn check_path(path: &Path) -> Result<(), String> {
    let text = path.to_str().ok_or_else(|| format!("the path {} is not text", path.display()))?;
    if text.starts_with(r"\\") {
        return Err(format!("the path {text} is a network path"));
    }
    if path.parent().is_none() {
        return Err(format!("the path {text} is a drive root"));
    }
    for ancestor in path.ancestors().take_while(|part| part.parent().is_some()) {
        let metadata = fs::symlink_metadata(ancestor)
            .map_err(|error| format!("the path {} cannot be read: {error}", ancestor.display()))?;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("the path {} is a link or junction", ancestor.display()));
        }
    }
    Ok(())
}

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

fn gone(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

/// Writes the record of one launch before anything is granted. Its first line is the profile name;
/// the others are the paths that may be changed.
fn write_record(state: &Path, name: &str, plan: &Plan) -> Result<PathBuf, String> {
    fs::create_dir_all(state).map_err(|error| error.to_string())?;
    // The start time of this launcher goes in the record, so that a sweep can tell the launcher from a
    // later process that has been given the same id.
    // SAFETY: the pseudo handle of the current process needs no closing.
    let own = unsafe { GetCurrentProcess() };
    let mut text = format!("{name}\n{} {}\n", std::process::id(), start_time(own)?);
    // The state folder gets a write-deny entry in `grant`, so it is listed here too: a launcher that
    // dies before `release` leaves that entry for `sweep` to take back.
    for path in plan
        .roots
        .iter()
        .map(|root| &root.path)
        .chain(plan.hidden.iter().map(|target| &target.path))
        .chain(std::iter::once(&plan.state))
    {
        text.push_str(&path.display().to_string());
        text.push('\n');
    }
    let record = state.join(format!("{name}.grant"));
    record::write_atomically(&record, &text)
        .map_err(|error| format!("cannot write the grant record: {error}"))?;
    Ok(record)
}

/// Adds a line to a record before the change it names is made, so that a crash leaves the change for
/// `sweep` to take back.
fn add_to_record(file: &Path, line: &str) -> Result<(), String> {
    record::add_line(file, line).map_err(|error| format!("cannot write the grant record: {error}"))
}

/// The file beside a grant record that lists the folders with a pass-through entry. They are taken
/// back without passing inheritance down, unlike the paths of the record itself.
fn passed_file(record: &Path) -> PathBuf {
    record.with_extension("passed")
}

/// Turns inheritance on again for a path whose inheritance a launch stopped. It is done only when no
/// other job's entry is on the path or above it: that entry would then reach the path with inheritance.
/// Otherwise the path stays protected (fail closed) and the caller keeps the record.
fn restore_inheritance(stopped: &plan::Restore, sid: *mut std::ffi::c_void) -> Result<(), String> {
    let path = Path::new(&stopped.path);
    for part in path.ancestors().take_while(|part| part.parent().is_some()) {
        if acl::has_container_entry(part, part != path)? {
            return Err(format!(
                "another job's grant is on {}; the inheritance of {} stays off until it ends",
                part.display(),
                path.display()
            ));
        }
    }
    if !acl::restore(path, sid, &stopped.copied)? {
        eprintln!(
            "yukioshi-sandbox-windows: the permissions of {} were changed while a job ran, so its inheritance stays off; to turn it on: icacls \"{}\" /inheritance:e",
            path.display(),
            path.display()
        );
    }
    Ok(())
}

fn remove_record(record: &Path) -> io::Result<()> {
    match fs::remove_file(passed_file(record)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    match fs::remove_file(record) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Takes back the grants of launches that did not end. A record whose launcher still runs is left
/// alone: its grants are in use. A record that cannot be taken back is reported and does not stop the
/// others, nor the job that is starting: its grants are for another SID, and its name is not reused.
fn sweep(state: &Path) -> Result<(), String> {
    let entries = match fs::read_dir(state) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot read the grant records: {error}")),
    };
    for entry in entries {
        let record = entry.map_err(|error| error.to_string())?.path();
        if record.extension() != Some(OsStr::new("grant")) {
            continue;
        }
        if let Err(error) = sweep_record(state, &record) {
            eprintln!("yukioshi-sandbox-windows: {error}; the record {} is kept", record.display());
        }
    }
    Ok(())
}

fn sweep_record(state: &Path, record: &Path) -> Result<(), String> {
    let bytes = match fs::read(record) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("cannot read the record: {error}")),
    };
    let text = String::from_utf8_lossy(&bytes);
    let dead = match plan::sweep_decision(&text, launcher_state) {
        Ok(None) => return Ok(()),
        Ok(Some(dead)) => dead,
        Err(why) => return set_damaged_record_aside(record, &text, &why),
    };
    // Dropping it deletes the profile; the record is removed first, and stays when anything is left.
    let container = appcontainer::sid_of(&dead.name)?;
    take_back(record, &dead, container.sid())?;
    let scratch: Vec<PathBuf> = dead.paths.iter().map(PathBuf::from).collect();
    if let Err(error) = plan::remove_scratch(state, &scratch) {
        eprintln!("yukioshi-sandbox-windows: {error}");
    }
    remove_record(record).map_err(|error| error.to_string())
}

/// Takes back what a damaged record still names, then renames it. What it no longer names cannot be
/// found out, so the user is told where to look.
fn set_damaged_record_aside(record: &Path, text: &str, why: &str) -> Result<(), String> {
    let name = record.file_stem().and_then(OsStr::to_str).unwrap_or_default();
    if plan::is_profile_name(name) {
        let salvaged = plan::salvage_record(name, text);
        let container = appcontainer::sid_of(name)?;
        if let Err(error) = take_back(record, &salvaged, container.sid()) {
            eprintln!("yukioshi-sandbox-windows: {error}");
        }
    }
    let aside = record::set_aside(record)
        .map_err(|error| format!("{why}, and it cannot be renamed: {error}"))?;
    eprintln!(
        "yukioshi-sandbox-windows: {why}; it is set aside as {}. What it still named was taken back. A permission entry of the profile {name} may be left, and inheritance may stay off, on a path it no longer names: check the job's project with icacls",
        aside.display()
    );
    Ok(())
}

/// Removes the entries of `sid` from what the record and its pass-through list name, and turns
/// inheritance on again where the launch stopped it. Each path is checked before its access list is
/// changed.
fn take_back(
    record: &Path,
    dead: &plan::GrantRecord,
    sid: *mut std::ffi::c_void,
) -> Result<(), String> {
    let passed = match fs::read_to_string(passed_file(record)) {
        Ok(passed) => passed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("cannot read the pass-through list: {error}")),
    };
    let there = |line: &&str| fs::symlink_metadata(line).is_ok();
    let mut failures = Vec::new();
    for target in dead.paths.iter().map(String::as_str).filter(there).map(Path::new) {
        // A link is not changed through.
        if let Err(error) =
            check_path(target).and_then(|()| acl::apply(target, sid, Change::Revoke))
        {
            failures.push(error);
        }
    }
    for target in passed.lines().filter(there).map(Path::new) {
        if let Err(error) = check_path(target).and_then(|()| acl::pass_through(target, sid, false))
        {
            failures.push(error);
        }
    }
    // Inheritance comes back only after every entry is gone. A path where it cannot yet keeps the
    // record: the next start tries again.
    if failures.is_empty() {
        for stopped in dead.restore.iter().filter(|stopped| there(&stopped.path.as_str())) {
            if let Err(error) = restore_inheritance(stopped, sid) {
                failures.push(error);
            }
        }
    }
    if failures.is_empty() { Ok(()) } else { Err(failures.join("; ")) }
}

/// What Windows says about the launcher with this process id. The id alone is not enough: an id can be
/// given to a later process, and the start time tells that process apart from the launcher.
fn launcher_state(pid: u32) -> Launcher {
    // SAFETY: no inheritance; the handle is used only to read the start time and to wait for the end.
    let handle =
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: reading the calling thread's last error has no preconditions.
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Launcher::Gone
        } else {
            Launcher::Unknown
        };
    }
    let state = start_time(handle).map(|created| {
        // SAFETY: the handle came from OpenProcess above; a zero wait returns at once.
        let ended = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
        Launcher::Process { created, running: !ended }
    });
    // SAFETY: the handle came from OpenProcess above and is closed once here.
    unsafe { CloseHandle(handle) };
    state.unwrap_or(Launcher::Unknown)
}

/// When the process started, in file time ticks (100 ns since 1601), as Windows reports it.
fn start_time(process: HANDLE) -> Result<u64, String> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the handle lets the caller read the times, and each time is a valid out pointer.
    let ok = unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) };
    if ok == 0 {
        // SAFETY: reading the calling thread's last error has no preconditions.
        return Err(format!("cannot read the start time of a process: error {}", unsafe {
            GetLastError()
        }));
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}
