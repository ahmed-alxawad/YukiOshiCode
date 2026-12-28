//! The plan the Windows launcher reads: the folders a program may write, the folders it may only
//! read, the folders it may not see, and the network level. It is plain data built from a job's
//! profile, so it is checked on every system; only the launcher that applies it is Windows only.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yukioshi_agent_protocol::Network;

use crate::error::SandboxError;
use crate::profile::{Profile, TargetKind};

/// The version of the plan format. The launcher refuses any other.
pub const PLAN_VERSION: u64 = 1;

/// One folder or file of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanPath {
    pub path: PathBuf,
    pub folder: bool,
}

/// A folder or file the program may see, and whether it may change it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRoot {
    pub path: PathBuf,
    pub folder: bool,
    pub write: bool,
}

/// What the launcher applies. Everything not in `roots` is denied to the program, so the home
/// folder and the secrets in it are unreadable without being listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Only `Off` or `Full`: the `service` level needs a loopback exemption that Windows gives only
    /// to an administrator, so it never reaches the launcher.
    pub network: Network,
    pub cwd: PathBuf,
    /// Where the launcher keeps the record of what it granted, so that a crash leaves nothing behind.
    pub state: PathBuf,
    pub roots: Vec<PlanRoot>,
    /// Hidden targets inside a root. A hidden target outside every root is already denied.
    pub hidden: Vec<PlanPath>,
    /// The container of a job with job tools, which its endpoint's pipe names. Without it the launcher
    /// makes a new name.
    pub container: Option<String>,
}

impl Plan {
    /// Builds the plan of one job's profile. The `service` level, a relay, or a folder the program
    /// cannot be given safely is refused here, before anything is changed on disk.
    pub fn from_profile(profile: &Profile, cwd: &Path, state: &Path) -> Result<Plan, SandboxError> {
        if profile.network == Network::Service || profile.relay.is_some() {
            return Err(SandboxError::Unavailable {
                why: "the service network level cannot be made on Windows without an administrator"
                    .to_owned(),
                fix: "choose the network level off or full for this program".to_owned(),
            });
        }
        let roots: Vec<PlanRoot> = profile
            .roots
            .iter()
            .map(|root| PlanRoot {
                path: plain_path(&root.path),
                folder: root.kind == TargetKind::Folder,
                write: root.writable,
            })
            .collect();
        // A hidden target outside every root is already denied; only the ones inside a root need a
        // deny entry, so that the rest of the root stays visible.
        let hidden = profile
            .hidden
            .iter()
            .filter(|target| {
                profile.roots.iter().any(|root| strictly_within(&target.path, &root.path))
            })
            .map(|target| PlanPath {
                path: plain_path(&target.path),
                folder: target.kind == TargetKind::Folder,
            })
            .collect();
        Ok(Plan {
            network: profile.network,
            cwd: plain_path(cwd),
            state: plain_path(state),
            roots,
            container: None,
            hidden,
        })
    }

    /// The plan as the JSON text the launcher reads.
    pub fn to_json(&self) -> String {
        let network = match self.network {
            Network::Off => "off",
            Network::Full => "full",
            Network::Service => "service",
        };
        let mut value = json!({
            "version": PLAN_VERSION,
            "network": network,
            "cwd": path_text(&self.cwd),
            "state": path_text(&self.state),
            "roots": self.roots.iter().map(|root| json!({
                "path": path_text(&root.path),
                "folder": root.folder,
                "write": root.write,
            })).collect::<Vec<_>>(),
            "hidden": self.hidden.iter().map(|target| json!({
                "path": path_text(&target.path),
                "folder": target.folder,
            })).collect::<Vec<_>>(),
        });
        if let Some(container) = &self.container {
            value["container"] = json!(container);
        }
        value.to_string()
    }

    /// Reads a plan. Any unknown key, wrong type, relative path or unknown network level is an
    /// error: the launcher then starts nothing.
    pub fn from_json(text: &str) -> Result<Plan, String> {
        let value: Value = serde_json::from_str(text).map_err(|error| format!("plan: {error}"))?;
        let object = object(&value, "the plan")?;
        exact_keys(
            object,
            &["version", "network", "cwd", "state", "roots", "hidden", "container"],
            "the plan",
        )?;
        let container = match object.get("container") {
            None => None,
            Some(Value::String(name)) if is_job_container(name) => Some(name.clone()),
            Some(_) => return Err("the plan's container name is not one of a job".to_owned()),
        };
        if object.get("version").and_then(Value::as_u64) != Some(PLAN_VERSION) {
            return Err(format!("the plan version is not {PLAN_VERSION}"));
        }
        let network = match text_of(object, "network")?.as_str() {
            "off" => Network::Off,
            "full" => Network::Full,
            other => return Err(format!("the network level {other} cannot be applied on Windows")),
        };
        let roots = array(object, "roots")?
            .iter()
            .map(|item| {
                let entry = object_of(item, "a root")?;
                exact_keys(entry, &["path", "folder", "write"], "a root")?;
                Ok(PlanRoot {
                    path: absolute(entry, "path")?,
                    folder: flag(entry, "folder")?,
                    write: flag(entry, "write")?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let hidden = array(object, "hidden")?
            .iter()
            .map(|item| {
                let entry = object_of(item, "a hidden target")?;
                exact_keys(entry, &["path", "folder"], "a hidden target")?;
                Ok(PlanPath { path: absolute(entry, "path")?, folder: flag(entry, "folder")? })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Plan {
            network,
            cwd: absolute(object, "cwd")?,
            state: absolute(object, "state")?,
            roots,
            hidden,
            container,
        })
    }
}

/// Whether a name is one that `job_container_name` makes.
fn is_job_container(name: &str) -> bool {
    name.len() <= 64
        && name.strip_prefix("yk.").is_some_and(|rest| {
            !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// The path without the `\\?\` prefix that Windows gives canonical paths, so that paths compare as
/// the user wrote them. Other paths are returned as they are.
pub fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest)
            if rest.len() >= 3 && rest.as_bytes()[1] == b':' && rest.as_bytes()[2] == b'\\' =>
        {
            PathBuf::from(rest)
        }
        _ => path.to_path_buf(),
    }
}

impl Plan {
    /// The state folder holds the grant records. A program that can see a folder above it could write
    /// the records, so such a plan is refused.
    pub(crate) fn check_state(&self) -> Result<(), String> {
        let state = path_text(&self.state);
        if self.roots.iter().any(|root| is_within(&state, &path_text(&root.path))) {
            return Err(format!(
                "the state folder {state} lies inside a folder the program can see"
            ));
        }
        Ok(())
    }
}

/// Whether path names compare without letter case. Windows ignores case, so every check of the plan
/// uses this; the flag is a parameter only so that the rule is tested as one function on every system.
pub(crate) const WINDOWS_IGNORES_CASE: bool = true;

/// Text of a Windows path in one form, so that paths compare as Windows compares them: `\` as the
/// separator, no trailing separator, and lower case when the comparison ignores case.
fn windows_key(path: &str, ignore_case: bool) -> String {
    let text = path.replace('/', r"\").trim_end_matches('\\').to_owned();
    if ignore_case { text.to_lowercase() } else { text }
}

/// Whether `inner` is `outer` or lies inside it. Whole names are compared, so `C:\a` does not contain
/// `C:\ab`.
pub(crate) fn is_within_in(inner: &str, outer: &str, ignore_case: bool) -> bool {
    let (inner, outer) = (windows_key(inner, ignore_case), windows_key(outer, ignore_case));
    !outer.is_empty() && (inner == outer || inner.starts_with(&format!(r"{outer}\")))
}

/// `is_within_in` with the rule Windows uses.
pub(crate) fn is_within(inner: &str, outer: &str) -> bool {
    is_within_in(inner, outer, WINDOWS_IGNORES_CASE)
}

/// Whether two paths name the same place by the Windows rule.
pub(crate) fn same_path(first: &Path, second: &Path) -> bool {
    windows_key(&path_text(first), WINDOWS_IGNORES_CASE)
        == windows_key(&path_text(second), WINDOWS_IGNORES_CASE)
}

/// Whether `inner` is `outer` or lies inside it, by the Windows rule on the path's components.
pub(crate) fn path_is_within(inner: &Path, outer: &Path) -> bool {
    is_within(&path_text(inner), &path_text(outer))
}

/// Whether `inner` lies inside `outer` and is not `outer` itself.
pub(crate) fn strictly_within(inner: &Path, outer: &Path) -> bool {
    path_is_within(inner, outer) && !same_path(inner, outer)
}

/// The rights a deny entry takes away from a read-only folder or file inside a writable one: write
/// data, append, write and extended attributes, delete, and delete child. Read control and synchronize
/// are part of FILE_GENERIC_WRITE too, but a deny on them would stop reading, so they are not in it.
pub(crate) const WRITE_DENY_BITS: u32 = 0x0001_0156;

/// Adds the program's own folder as a read-only root, unless the plan already has that folder. A second
/// entry for the same folder would replace the write right of the first one.
pub(crate) fn add_read_only_folder(roots: &mut Vec<PlanRoot>, folder: PathBuf) {
    if roots.iter().any(|root| same_path(&root.path, &folder)) {
        return;
    }
    roots.push(PlanRoot { path: folder, folder: true, write: false });
}

/// Whether the final path Windows reports for an open handle (`\\?\C:\...`) is the location a plan
/// path names. A junction on the way to the path makes the two differ, so the change is refused.
pub(crate) fn same_location(reported: &str, planned: &str) -> bool {
    let key =
        |text: &str| windows_key(text.strip_prefix(r"\\?\").unwrap_or(text), WINDOWS_IGNORES_CASE);
    key(reported) == key(planned)
}

/// Whether a path may have its access list changed: an absolute path on a drive, not a drive root,
/// and without `..`. Network and device paths fail the drive test.
pub(crate) fn check_change_path(path: &str) -> Result<(), String> {
    let bytes = path.as_bytes();
    let on_drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !on_drive {
        return Err(format!("the path {path} is not an absolute path on a drive"));
    }
    if path.len() <= 3 {
        return Err(format!("the path {path} is a drive root"));
    }
    if path.split(['\\', '/']).any(|part| part == "..") {
        return Err(format!("the path {path} goes up with .."));
    }
    Ok(())
}

/// What a grant record says: the profile name, the process id of its launcher and the start time of
/// that process, and the paths whose access lists were changed for the profile.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct GrantRecord {
    pub name: String,
    pub launcher: u32,
    pub created: u64,
    pub paths: Vec<String>,
    /// The paths among `paths` whose inheritance was on before the launch stopped it, in the order they
    /// were changed. Taking the grant back turns inheritance on again for these, and only these.
    pub restore: Vec<Restore>,
}

/// A path whose inheritance a launch stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Restore {
    pub path: String,
    /// The entries the path inherited before, as the explicit copies that stopping inheritance left.
    /// Turning inheritance on again removes them, or each job would leave a second set.
    pub copied: Vec<Vec<u8>>,
}

/// The mark of a record line for a path whose inheritance must be turned on again when the grant is
/// taken back. A record line for any other path has no mark.
pub(crate) const RESTORE_MARK: char = '+';

/// Parts the path of a marked line from its copied entries. No Windows path holds it.
const ENTRIES_MARK: char = '|';

/// The record line of a path that is about to be changed. `restore` holds the copied entries when the
/// path's inheritance is on now, so it is turned on again when the grant is taken back.
pub(crate) fn record_line(path: &Path, restore: Option<&[Vec<u8>]>) -> String {
    let Some(copied) = restore else { return path_text(path) };
    let entries: Vec<String> = copied
        .iter()
        .map(|entry| entry.iter().map(|byte| format!("{byte:02x}")).collect())
        .collect();
    format!("{RESTORE_MARK}{}{ENTRIES_MARK}{}", path_text(path), entries.join(";"))
}

/// Reads one path line of a record.
fn path_line(line: &str) -> Result<(String, Option<Restore>), String> {
    let Some(marked) = line.strip_prefix(RESTORE_MARK) else {
        check_change_path(line)?;
        return Ok((line.to_owned(), None));
    };
    let (path, entries) = marked.split_once(ENTRIES_MARK).unwrap_or((marked, ""));
    check_change_path(path)?;
    let copied = entries
        .split(';')
        .filter(|entry| !entry.is_empty())
        .map(entry_bytes)
        .collect::<Result<_, _>>()?;
    Ok((path.to_owned(), Some(Restore { path: path.to_owned(), copied })))
}

fn entry_bytes(text: &str) -> Result<Vec<u8>, String> {
    let damaged = || "the grant record holds a damaged access entry".to_owned();
    if !text.is_ascii() || !text.len().is_multiple_of(2) {
        return Err(damaged());
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).map_err(|_| damaged()))
        .collect()
}

/// Whether this launcher makes profiles with this name: its own, or one of a job's containers.
pub(crate) fn is_profile_name(name: &str) -> bool {
    let made = name.starts_with("YukiOshi-") || name.starts_with("yk.");
    made && name.len() <= 64
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
}

/// What can still be taken back with a damaged record: every line that still reads as a path. The
/// profile name comes from the record's file name. Inheritance is turned on again only from whole
/// lines, since a cut list of entries would leave copies behind.
pub(crate) fn salvage_record(name: &str, text: &str) -> GrantRecord {
    let mut record = GrantRecord {
        name: name.to_owned(),
        launcher: 0,
        created: 0,
        paths: Vec::new(),
        restore: Vec::new(),
    };
    for line in text.split_inclusive('\n') {
        let whole = line.ends_with('\n');
        let Ok((path, restore)) = path_line(line.trim_end_matches(['\r', '\n'])) else { continue };
        record.paths.push(path);
        record.restore.extend(restore.filter(|_| whole));
    }
    record
}

/// Which of the explicit `entries` of a path are the copies that stopping inheritance made: one for
/// each of `copied`, taken from the end, where the copies are. The second value is false when a copy
/// is not there any more, so the list was changed after the copying.
pub(crate) fn copies_among(entries: &[Vec<u8>], copied: &[Vec<u8>]) -> (Vec<bool>, bool) {
    let mut is_copy = vec![false; entries.len()];
    let mut all_found = true;
    for copy in copied {
        let found = (0..entries.len()).rev().find(|&at| !is_copy[at] && entries[at] == *copy);
        match found {
            Some(at) => is_copy[at] = true,
            None => all_found = false,
        }
    }
    (is_copy, all_found)
}

/// Reads a grant record. A damaged record refuses as a whole, before any access list changes: its
/// name must be one this launcher makes, and every path must pass `check_change_path`.
pub(crate) fn parse_grant_record(text: &str) -> Result<GrantRecord, String> {
    // Every line is written with its end. Without it the record was cut, and its last path may be
    // the start of a longer one.
    if !text.ends_with('\n') {
        return Err("the grant record is cut off".to_owned());
    }
    let mut lines = text.lines();
    let name = lines.next().unwrap_or_default().to_owned();
    // The second line is the launcher's process id and the start time of that process.
    let mut launcher_fields = lines.next().unwrap_or_default().split_whitespace();
    let launcher = launcher_fields.next().and_then(|field| field.parse::<u32>().ok());
    let created = launcher_fields.next().and_then(|field| field.parse::<u64>().ok());
    let (Some(launcher), Some(created)) = (launcher, created) else {
        return Err("the grant record has no launcher process id and start time".to_owned());
    };
    if !is_profile_name(&name) {
        return Err(format!("the grant record names {name}, which this launcher did not make"));
    }
    let mut paths = Vec::new();
    let mut restore = Vec::new();
    for line in lines {
        let (path, stopped) = path_line(line)?;
        paths.push(path);
        restore.extend(stopped);
    }
    Ok(GrantRecord { name, launcher, created, paths, restore })
}

/// The paths that a grant stops the program from changing or seeing inside a writable folder, in the
/// order they must be changed (outer folders first). Each says what the program may still do with it.
///
/// A deny entry does not restrain an AppContainer, so such a path is protected by stopping inheritance
/// on it instead. The folders between it and the writable folder it is in are guarded, and so is a
/// writable folder inside another writable folder that holds a protected path (such as `.git`): they
/// keep their children writable, but neither they nor their parent may delete or rename them, so the
/// program cannot delete or rename the protected folder through its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shield {
    pub path: PathBuf,
    pub folder: bool,
    pub access: ShieldAccess,
}

/// What a shield leaves the program, from the least to the most. Where two rules name one path, the
/// smaller one (the more restrictive) is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ShieldAccess {
    /// Hidden: the program has no access to the path.
    Nothing,
    /// Read and run only.
    ReadAndRun,
    /// A folder that keeps its children writable, but may not be deleted or renamed by the program,
    /// and whose own children are not deletable through it.
    Guarded,
}

pub(crate) fn shields(roots: &[PlanRoot], hidden: &[PlanPath]) -> Vec<Shield> {
    let writable: Vec<&PlanRoot> = roots.iter().filter(|root| root.write).collect();
    // The innermost writable folder that holds `path`: the folders between it and `path` are the ones
    // whose delete right the program must not have.
    let innermost = |path: &Path| {
        writable
            .iter()
            .filter(|root| strictly_within(path, &root.path))
            .max_by_key(|root| root.path.components().count())
            .map(|root| root.path.clone())
    };
    let mut shields: Vec<Shield> = Vec::new();
    let add =
        |shields: &mut Vec<Shield>, path: &Path, folder: bool, access: ShieldAccess| match shields
            .iter_mut()
            .find(|shield| same_path(&shield.path, path))
        {
            Some(existing) => {
                existing.access = existing.access.min(access);
                existing.folder |= folder;
            }
            None => shields.push(Shield { path: path.to_path_buf(), folder, access }),
        };
    let between = |outer: &Path, inner: &Path| -> Vec<PathBuf> {
        let mut parts: Vec<PathBuf> = inner
            .ancestors()
            .skip(1)
            .take_while(|part| !same_path(part, outer))
            .map(Path::to_path_buf)
            .collect();
        parts.reverse();
        parts
    };
    for root in roots.iter().filter(|root| !root.write) {
        if let Some(outer) = innermost(&root.path) {
            for part in between(&outer, &root.path) {
                add(&mut shields, &part, true, ShieldAccess::Guarded);
            }
            add(&mut shields, &root.path, root.folder, ShieldAccess::ReadAndRun);
        }
    }
    for target in hidden {
        if let Some(outer) = innermost(&target.path) {
            for part in between(&outer, &target.path) {
                add(&mut shields, &part, true, ShieldAccess::Guarded);
            }
        }
        add(&mut shields, &target.path, target.folder, ShieldAccess::Nothing);
    }
    // A writable folder inside another writable folder that holds a protected path is guarded itself:
    // the outer folder's delete-child right would otherwise let the program delete or rename it, and its
    // own delete right would too. The outermost writable folder is not guarded here.
    for root in writable.iter().filter(|root| {
        root.folder
            && writable.iter().any(|outer| strictly_within(&root.path, &outer.path))
            && holds_protected_path(&root.path, roots, hidden)
    }) {
        add(&mut shields, &root.path, true, ShieldAccess::Guarded);
    }
    shields.sort_by_key(|shield| shield.path.components().count());
    shields
}

/// Whether a read-only root or a hidden path lies strictly inside `folder`.
fn holds_protected_path(folder: &Path, roots: &[PlanRoot], hidden: &[PlanPath]) -> bool {
    roots.iter().any(|root| !root.write && strictly_within(&root.path, folder))
        || hidden.iter().any(|target| strictly_within(&target.path, folder))
}

/// What the system reports about the process of a launcher, by its process id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Launcher {
    /// No process has this id.
    Gone,
    /// The process with this id started at `created` (file time ticks), and `running` says whether it
    /// has not ended yet.
    Process { created: u64, running: bool },
    /// The process cannot be looked at, so its grants are kept.
    Unknown,
}

/// Decides what a sweep does with one record: `None` while its launcher still runs (its grants are
/// in use and are not taken back), or the record to take back once that launcher has ended. A process
/// with the same id that started at another time is another process: the id was reused.
pub(crate) fn sweep_decision(
    text: &str,
    launcher: impl Fn(u32) -> Launcher,
) -> Result<Option<GrantRecord>, String> {
    let record = parse_grant_record(text)?;
    let alive = match launcher(record.launcher) {
        Launcher::Gone => false,
        Launcher::Unknown => true,
        Launcher::Process { created, running } => running && created == record.created,
    };
    if alive { Ok(None) } else { Ok(Some(record)) }
}

/// Removes the scratch folders among `paths`: the temp folders that a launch gives its program, which
/// sit directly in `state/temp`. Any other path is left alone, and a folder that is gone is not an error.
pub(crate) fn remove_scratch(state: &Path, paths: &[PathBuf]) -> Result<(), String> {
    let temp = state.join("temp");
    for path in paths {
        let in_temp = path.parent().is_some_and(|parent| same_path(parent, &temp));
        if !in_temp {
            continue;
        }
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "cannot remove the scratch folder {}: {error}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

/// Whether a path lies in one of the folders the program may never be granted, such as the Windows
/// folder or the program folders. With no known folders the answer is an error, never "no".
pub(crate) fn in_system_folder(path: &str, system: &[String]) -> Result<bool, String> {
    if system.is_empty() {
        return Err("the Windows folders are not known".to_owned());
    }
    Ok(system.iter().any(|folder| is_within(path, folder)))
}

pub(crate) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn object<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("{what} is not an object"))
}

fn object_of<'a>(value: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    object(value, what)
}

fn exact_keys(object: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<(), String> {
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(unknown) => Err(format!("{what} has an unknown key {unknown}")),
        None => Ok(()),
    }
}

fn text_of(object: &Map<String, Value>, key: &str) -> Result<String, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("the plan key {key} must be text"))
}

fn flag(object: &Map<String, Value>, key: &str) -> Result<bool, String> {
    object
        .get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("the plan key {key} must be true or false"))
}

fn array<'a>(object: &'a Map<String, Value>, key: &str) -> Result<&'a Vec<Value>, String> {
    object
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("the plan key {key} must be a list"))
}

fn absolute(object: &Map<String, Value>, key: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(text_of(object, key)?);
    if path.is_absolute() { Ok(path) } else { Err(format!("the plan path {key} is not absolute")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Root, Target};

    fn absolute_path(name: &str) -> String {
        std::env::temp_dir().join(name).to_string_lossy().into_owned()
    }

    fn valid_text(network: &str) -> String {
        json!({
            "version": PLAN_VERSION,
            "network": network,
            "cwd": absolute_path("project"),
            "state": absolute_path("state"),
            "roots": [{"path": absolute_path("project"), "folder": true, "write": true}],
            "hidden": [{"path": absolute_path("project/.secret"), "folder": false}],
        })
        .to_string()
    }

    #[test]
    fn the_verbatim_prefix_of_a_drive_path_is_removed() {
        assert_eq!(plain_path(Path::new(r"\\?\C:\work\repo")), PathBuf::from(r"C:\work\repo"));
        assert_eq!(plain_path(Path::new(r"C:\work")), PathBuf::from(r"C:\work"));
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
    }

    #[test]
    fn the_container_of_a_job_is_kept_and_other_names_are_refused() {
        let mut plan = Plan::from_json(&valid_text("off")).expect("valid plan");
        assert_eq!(plan.container, None);
        plan.container = Some("yk.job-1-ab".to_owned());
        assert_eq!(Plan::from_json(&plan.to_json()).expect("reads back"), plan);
        for bad in ["Microsoft.Edge", "yk.", "yk.a b"] {
            plan.container = Some(bad.to_owned());
            assert!(Plan::from_json(&plan.to_json()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_plan_round_trips_through_its_text() {
        let plan = Plan::from_json(&valid_text("off")).expect("valid plan");
        assert_eq!(plan.network, Network::Off);
        assert_eq!(plan.roots.len(), 1);
        assert!(plan.roots[0].write && plan.roots[0].folder);
        assert_eq!(Plan::from_json(&plan.to_json()).expect("again"), plan);
    }

    #[test]
    fn service_and_unknown_levels_are_refused() {
        assert!(Plan::from_json(&valid_text("service")).is_err());
        assert!(Plan::from_json(&valid_text("deny")).is_err());
    }

    #[test]
    fn unknown_keys_and_relative_paths_are_refused() {
        let mut value: Value = serde_json::from_str(&valid_text("full")).expect("json");
        value["extra"] = json!(true);
        assert!(Plan::from_json(&value.to_string()).unwrap_err().contains("unknown key extra"));

        let mut value: Value = serde_json::from_str(&valid_text("full")).expect("json");
        value["cwd"] = json!("project");
        assert!(Plan::from_json(&value.to_string()).unwrap_err().contains("not absolute"));
    }

    fn profile_with(network: Network) -> Profile {
        let project = PathBuf::from(absolute_path("project"));
        Profile {
            home: None,
            network,
            relay: None,
            endpoint: None,
            roots: vec![
                Root { path: project.clone(), kind: TargetKind::Folder, writable: true },
                Root { path: project.join(".git"), kind: TargetKind::Folder, writable: false },
            ],
            hidden: vec![
                Target { path: project.join(".git"), kind: TargetKind::Folder },
                Target {
                    path: PathBuf::from(absolute_path("elsewhere")),
                    kind: TargetKind::Folder,
                },
            ],
            replaced: Vec::new(),
            own_terminal: false,
        }
    }

    #[test]
    fn a_profile_becomes_a_plan_with_its_roots_and_inner_hidden_targets() {
        let profile = profile_with(Network::Full);
        let plan = Plan::from_profile(
            &profile,
            Path::new(&absolute_path("project")),
            Path::new(&absolute_path("state")),
        )
        .expect("plan");
        assert_eq!(plan.roots.len(), 2);
        assert!(plan.roots[0].write && !plan.roots[1].write);
        // Only the hidden target inside a root needs a deny entry; the other one is already denied.
        assert_eq!(plan.hidden.len(), 1);
        assert_eq!(plan.hidden[0].path, PathBuf::from(absolute_path("project")).join(".git"));
    }

    #[test]
    fn a_hidden_target_differing_only_in_letter_case_is_still_inside_its_root() {
        let mut profile = profile_with(Network::Full);
        // Windows names the same folder in any letter case; the plan must still see it inside the root.
        profile.hidden = vec![Target {
            path: PathBuf::from(absolute_path("PROJECT")).join(".GIT"),
            kind: TargetKind::Folder,
        }];
        let plan = Plan::from_profile(
            &profile,
            Path::new(&absolute_path("project")),
            Path::new(&absolute_path("state")),
        )
        .expect("plan");
        assert_eq!(plan.hidden.len(), 1, "the case-different target must get its deny entry");
    }

    #[test]
    fn a_write_deny_keeps_read_control_and_synchronize() {
        let mask = WRITE_DENY_BITS;
        assert_eq!(mask & 0x0002_0000, 0, "READ_CONTROL must not be denied");
        assert_eq!(mask & 0x0010_0000, 0, "SYNCHRONIZE must not be denied");
        for (bit, what) in [
            (0x0002, "write data"),
            (0x0004, "append"),
            (0x0010, "write extended attributes"),
            (0x0100, "write attributes"),
            (0x0040, "delete child"),
            (0x0001_0000, "delete"),
        ] {
            assert_eq!(mask & bit, bit, "{what} must be denied");
        }
    }

    #[test]
    fn a_program_folder_that_is_a_writable_root_keeps_its_write_right() {
        let folder = PathBuf::from(absolute_path("project"));
        let mut roots = vec![PlanRoot { path: folder, folder: true, write: true }];
        add_read_only_folder(&mut roots, PathBuf::from(absolute_path("PROJECT")));
        assert_eq!(roots.len(), 1, "no second entry for the same folder");
        assert!(roots[0].write, "the write right must stay");
        add_read_only_folder(&mut roots, PathBuf::from(absolute_path("program")));
        assert_eq!(roots.len(), 2);
        assert!(!roots[1].write);
    }

    #[test]
    fn the_service_level_never_becomes_a_plan() {
        let profile = profile_with(Network::Service);
        let error = Plan::from_profile(
            &profile,
            Path::new(&absolute_path("project")),
            Path::new(&absolute_path("state")),
        )
        .expect_err("refused");
        assert!(matches!(error, SandboxError::Unavailable { .. }));
    }

    #[test]
    fn a_wrong_version_or_type_is_refused() {
        let mut value: Value = serde_json::from_str(&valid_text("full")).expect("json");
        value["version"] = json!(2);
        assert!(Plan::from_json(&value.to_string()).is_err());

        let mut value: Value = serde_json::from_str(&valid_text("full")).expect("json");
        value["roots"][0]["write"] = json!("yes");
        assert!(Plan::from_json(&value.to_string()).unwrap_err().contains("true or false"));
    }
}

#[cfg(test)]
mod rule_tests {
    use super::*;

    const RECORD: &str =
        "YukiOshi-42-1f\n4242 1000\nC:\\Users\\me\\project\nC:\\Users\\me\\project\\.git\\hooks\n";

    #[test]
    fn a_folder_is_within_itself_and_its_children_only_by_whole_names() {
        assert!(is_within(r"C:\Users\me\project\x", r"c:\users\ME\project"));
        assert!(is_within(r"C:\Users\me\project", r"C:\Users\me\project\"));
        assert!(is_within("C:/Users/me/project/x", r"C:\Users\me\project"));
        assert!(!is_within(r"C:\Users\me\projects", r"C:\Users\me\project"));
        assert!(!is_within(r"C:\Users\me", r"C:\Users\me\project"));
        assert!(!is_within(r"C:\anything", ""));
    }

    #[test]
    fn letter_case_is_ignored_only_when_the_rule_ignores_it() {
        assert!(is_within_in(r"C:\Users\ME\project\x", r"c:\users\me\project", true));
        assert!(!is_within_in(r"C:\Users\ME\project\x", r"c:\users\me\project", false));
        assert!(is_within_in(r"C:\a\b", r"C:\a\b", false));
        assert!(!is_within_in(r"C:\a\bc", r"C:\a\b", false));
    }

    #[test]
    fn a_reported_final_path_must_name_the_planned_location() {
        // Windows reports the verbatim form of the path, and letter case is not significant.
        assert!(same_location(r"\\?\C:\Work\Project", r"c:\work\project"));
        assert!(same_location(r"\\?\C:\Work\Project\", r"C:\Work\Project"));
        // A junction on the way changes where the handle is: the reported place is the target.
        assert!(!same_location(r"\\?\C:\Users\me\Documents", r"C:\Work\Project\link"));
        // Names that only start alike are other places.
        assert!(!same_location(r"\\?\C:\Work\Project2", r"C:\Work\Project"));
    }

    #[test]
    fn a_path_is_changed_only_when_it_is_absolute_on_a_drive_and_not_a_root() {
        assert!(check_change_path(r"C:\Users\me\project").is_ok());
        assert!(check_change_path(r"C:\").is_err(), "a drive root");
        assert!(check_change_path(r"\\server\share\x").is_err(), "a network path");
        assert!(check_change_path(r"\\?\C:\Users\x").is_err(), "a device path");
        assert!(check_change_path(r"C:\Users\me\..\Windows").is_err(), "goes up");
        assert!(check_change_path(r"Users\me").is_err(), "relative");
        assert!(check_change_path(r"C:proj").is_err(), "drive without a folder");
    }

    #[test]
    fn a_grant_record_is_read_only_when_its_name_pid_and_every_path_are_valid() {
        let record = parse_grant_record(RECORD).expect("a valid record");
        assert_eq!(record.name, "YukiOshi-42-1f");
        assert_eq!(record.launcher, 4242);
        assert_eq!(record.created, 1000);
        assert_eq!(record.paths.len(), 2);
        assert!(parse_grant_record("YukiOshi-42-1f\nC:\\Users\\me\\project\n").is_err(), "no pid");
        assert!(
            parse_grant_record("YukiOshi-42-1f\n4242\nC:\\Users\\me\\project\n").is_err(),
            "no start time"
        );
        assert!(
            parse_grant_record(&RECORD.replace("YukiOshi-42-1f", "Other-app")).is_err(),
            "name"
        );
        assert!(parse_grant_record("YukiOshi-42-1f\n4242\nC:\\\n").is_err(), "root");
        assert!(parse_grant_record(&format!("{RECORD}C:\\a\\..\\b\n")).is_err(), "dotdot");
    }

    #[test]
    fn a_record_is_swept_only_when_its_launcher_has_ended_or_its_id_was_reused() {
        let same = |running| move |_: u32| Launcher::Process { created: 1000, running };
        let live = sweep_decision(RECORD, same(true)).expect("a valid record");
        assert_eq!(live, None, "a live launcher's grants are kept");
        let ended = sweep_decision(RECORD, same(false)).expect("a valid record");
        assert_eq!(ended.map(|record| record.launcher), Some(4242));
        // The id now belongs to another process, which started later: the launcher is not running.
        let reused = sweep_decision(RECORD, |_| Launcher::Process { created: 2000, running: true })
            .expect("a valid record");
        assert!(reused.is_some(), "a reused process id is not the launcher");
        let gone = sweep_decision(RECORD, |_| Launcher::Gone).expect("a valid record");
        assert!(gone.is_some(), "no process: swept");
        let unknown = sweep_decision(RECORD, |_| Launcher::Unknown).expect("a valid record");
        assert_eq!(unknown, None, "a launcher that cannot be looked at keeps its grants");
        assert!(
            sweep_decision("YukiOshi-1-a\n1 2\nC:\\\n", |_| Launcher::Gone).is_err(),
            "damaged: nothing swept"
        );
    }

    #[test]
    fn only_the_scratch_folders_of_a_launch_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("windows-launch");
        let scratch = state.join("temp").join("YukiOshi-1-a");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("left.tmp"), "text").unwrap();
        let other = state.join("other");
        fs::create_dir_all(&other).unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();

        let paths = [scratch.clone(), state.clone(), other.clone(), outside.clone()];
        remove_scratch(&state, &paths).expect("the scratch folder is removed");
        assert!(!scratch.exists(), "the scratch folder with its files is removed");
        assert!(state.exists() && other.exists() && outside.exists(), "nothing else is removed");
        remove_scratch(&state, &[scratch]).expect("a folder that is gone is not an error");
    }

    #[test]
    fn a_folder_inside_a_windows_folder_is_system_and_no_known_folder_refuses() {
        let system = vec![r"C:\Windows".to_owned(), r"C:\Program Files".to_owned()];
        assert_eq!(in_system_folder(r"C:\Windows\System32", &system), Ok(true));
        assert_eq!(in_system_folder(r"c:\program files\x", &system), Ok(true));
        assert_eq!(in_system_folder(r"C:\Windows2\x", &system), Ok(false));
        assert_eq!(in_system_folder(r"C:\Users\me\project", &system), Ok(false));
        assert!(in_system_folder(r"C:\Users\me\project", &[]).is_err());
    }

    #[test]
    fn a_state_folder_inside_a_granted_folder_is_refused() {
        let plan = |state: &str, root: &str| Plan {
            container: None,
            network: Network::Off,
            cwd: PathBuf::from(root),
            state: PathBuf::from(state),
            roots: vec![PlanRoot { path: PathBuf::from(root), folder: true, write: true }],
            hidden: Vec::new(),
        };
        assert!(plan(r"C:\Users\me\backend\state", r"C:\Users\me\project").check_state().is_ok());
        assert!(plan(r"C:\Users\me\project\state", r"C:\Users\me\project").check_state().is_err());
        assert!(plan(r"C:\Users\me\project", r"C:\Users\me\project").check_state().is_err());
    }
}

#[cfg(test)]
mod shield_tests {
    use super::*;

    fn root(path: &str, folder: bool, write: bool) -> PlanRoot {
        PlanRoot { path: PathBuf::from(path), folder, write }
    }

    fn hidden(path: &str, folder: bool) -> PlanPath {
        PlanPath { path: PathBuf::from(path), folder }
    }

    fn named(shields: &[Shield]) -> Vec<(String, bool, ShieldAccess)> {
        shields
            .iter()
            .map(|shield| (path_text(&shield.path), shield.folder, shield.access))
            .collect()
    }

    #[test]
    fn a_read_only_or_hidden_path_in_a_writable_folder_is_shielded_outer_first() {
        let roots = [root("/w/project", true, true)];
        let shields = shields(
            &roots,
            &[hidden("/w/project/.git/hooks", true), hidden("/w/project/.claude", true)],
        );
        assert_eq!(
            named(&shields),
            vec![
                ("/w/project/.git".to_owned(), true, ShieldAccess::Guarded),
                ("/w/project/.claude".to_owned(), true, ShieldAccess::Nothing),
                ("/w/project/.git/hooks".to_owned(), true, ShieldAccess::Nothing),
            ],
            "outer folders come before the paths inside them"
        );
    }

    #[test]
    fn the_writable_folder_itself_and_a_read_only_root_outside_it_are_not_shielded() {
        let roots = [root("/w/project", true, true), root("/w/docs", true, false)];
        assert!(
            shields(&roots, &[]).is_empty(),
            "no shield without a hidden or read-only path inside"
        );
        let roots = [root("/w/project", true, true), root("/w/project/ref", true, false)];
        let shields = shields(&roots, &[]);
        assert_eq!(
            shields,
            vec![Shield {
                path: PathBuf::from("/w/project/ref"),
                folder: true,
                access: ShieldAccess::ReadAndRun
            }]
        );
    }

    #[test]
    fn the_innermost_writable_folder_is_the_one_whose_inner_folders_are_shielded() {
        let roots = [root("/w/project", true, true), root("/w/project/sub", true, true)];
        let shields = shields(&roots, &[hidden("/w/project/sub/.env", false)]);
        assert_eq!(
            named(&shields),
            vec![
                ("/w/project/sub".to_owned(), true, ShieldAccess::Guarded),
                ("/w/project/sub/.env".to_owned(), false, ShieldAccess::Nothing),
            ],
            "the writable folder sub holds a hidden path, so it is guarded; nothing above it is"
        );
    }

    #[test]
    fn a_hidden_path_inside_a_read_only_root_needs_no_outer_shield() {
        let roots = [root("/w/docs", true, false)];
        let shields = shields(&roots, &[hidden("/w/docs/secret", true)]);
        assert_eq!(
            shields,
            vec![Shield {
                path: PathBuf::from("/w/docs/secret"),
                folder: true,
                access: ShieldAccess::Nothing
            }]
        );
    }

    #[test]
    fn a_writable_folder_inside_a_writable_one_that_holds_a_protected_path_is_guarded() {
        // The git folder of a project: writable, with its hooks read-only inside it. The program must
        // not be able to delete or rename the git folder through the project or through itself.
        let roots = [
            root("/w/project", true, true),
            root("/w/project/.git", true, true),
            root("/w/project/.git/hooks", true, false),
        ];
        assert_eq!(
            named(&shields(&roots, &[])),
            vec![
                ("/w/project/.git".to_owned(), true, ShieldAccess::Guarded),
                ("/w/project/.git/hooks".to_owned(), true, ShieldAccess::ReadAndRun),
            ]
        );
    }

    #[test]
    fn a_writable_folder_inside_a_writable_one_without_protected_paths_is_not_guarded() {
        let roots = [root("/w/project", true, true), root("/w/project/src", true, true)];
        assert!(shields(&roots, &[]).is_empty(), "a normal folder keeps its delete right");
    }

    #[test]
    fn a_folder_between_a_protected_path_and_the_writable_root_is_guarded_not_read_only() {
        // The folder a holds the hidden secret: it must not be deleted, but its other children stay writable.
        let roots = [root("/w/project", true, true)];
        let shields = shields(&roots, &[hidden("/w/project/a/.secret", true)]);
        assert_eq!(
            named(&shields),
            vec![
                ("/w/project/a".to_owned(), true, ShieldAccess::Guarded),
                ("/w/project/a/.secret".to_owned(), true, ShieldAccess::Nothing),
            ]
        );
    }

    #[test]
    fn a_shield_names_the_most_restrictive_access_when_two_rules_name_one_path() {
        assert!(ShieldAccess::Nothing < ShieldAccess::ReadAndRun);
        assert!(ShieldAccess::ReadAndRun < ShieldAccess::Guarded);
        let roots = [root("/w/project", true, true), root("/w/project/a", true, false)];
        let shields = shields(&roots, &[hidden("/w/project/a/.secret", true)]);
        assert_eq!(
            named(&shields),
            vec![
                ("/w/project/a".to_owned(), true, ShieldAccess::ReadAndRun),
                ("/w/project/a/.secret".to_owned(), true, ShieldAccess::Nothing),
            ]
        );
    }

    #[test]
    fn a_record_of_a_job_container_is_read() {
        let record = parse_grant_record("yk.job-1-ab.0\n4242 1\nC:\\Users\\me\\project\n");
        assert_eq!(record.expect("a job's container").name, "yk.job-1-ab.0");
    }

    #[test]
    fn a_record_cut_in_half_is_refused_and_still_gives_its_whole_paths() {
        let line = record_line(Path::new(r"C:\a\.git"), Some(&[vec![7, 8]]));
        let whole = format!("yk.job.0\n4242 1\n{line}\nC:\\a\n{line}\n");
        for length in 0..whole.len() {
            let cut = &whole[..length];
            let parsed = parse_grant_record(cut);
            // A cut at the end of a line leaves a valid, shorter record.
            assert_eq!(parsed.is_ok(), cut.ends_with('\n') && cut.lines().count() > 1, "{cut:?}");
        }
        let salvaged = salvage_record("yk.job.0", &whole[..whole.len() - 3]);
        assert_eq!(
            salvaged.paths,
            [r"C:\a\.git", r"C:\a", r"C:\a\.git"],
            "a cut path is still revoked"
        );
        assert_eq!(salvaged.restore.len(), 1, "only whole lines turn inheritance on again");
        let zeros = salvage_record("yk.job.0", "\0\0\0\0");
        assert!(zeros.paths.is_empty() && zeros.restore.is_empty());
    }

    #[test]
    fn only_the_copies_are_dropped_and_a_removed_copy_is_noticed() {
        let own = vec![1];
        let copy = vec![2];
        // The user's own entry looks like a copy: only one of the two, the later one, is a copy.
        let entries = [copy.clone(), own, copy.clone()];
        let (is_copy, all_found) = copies_among(&entries, std::slice::from_ref(&copy));
        assert_eq!((is_copy, all_found), (vec![false, false, true], true));
        let (is_copy, all_found) = copies_among(&[vec![1]], &[copy]);
        assert_eq!((is_copy, all_found), (vec![false], false));
    }

    #[test]
    fn a_record_line_with_the_restore_mark_is_read_back_as_a_restore_path() {
        let text = format!(
            "YukiOshi-42-1f\n4242 1000\n{}\n{}\n",
            record_line(Path::new(r"C:\Users\me\project\.git"), Some(&[vec![0, 3, 255], vec![1]])),
            record_line(Path::new(r"C:\Users\me\project"), None),
        );
        let record = parse_grant_record(&text).expect("a valid record");
        assert_eq!(
            record.paths,
            vec![r"C:\Users\me\project\.git".to_owned(), r"C:\Users\me\project".to_owned()]
        );
        assert_eq!(
            record.restore,
            vec![Restore {
                path: r"C:\Users\me\project\.git".to_owned(),
                copied: vec![vec![0, 3, 255], vec![1]],
            }]
        );
        assert!(
            parse_grant_record("YukiOshi-42-1f\n4242 1000\n+C:\\a\\..\\b\n").is_err(),
            "a marked dotdot path"
        );
    }
}
