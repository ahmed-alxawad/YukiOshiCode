//! Finds an agent program on the user's PATH. The working folder is never searched,
//! so a file planted in a project cannot stand in for an installed agent.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use yukioshi_agent_protocol::AgentError;

/// Returns the absolute path of the first executable called `name` on the user's PATH.
pub fn find_program(name: &str) -> Result<PathBuf, AgentError> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err(AgentError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "give a program name, not a path",
        )));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cwd = std::env::current_dir()?;
    find_in(name, &path, &cwd).ok_or_else(|| AgentError::NotInstalled(name.to_owned()))
}

/// The search itself, with the PATH and working folder given, so tests need not change the process.
pub(crate) fn find_in(name: &str, path: &OsStr, cwd: &Path) -> Option<PathBuf> {
    let files = candidate_files(name);
    for dir in std::env::split_paths(path) {
        if !dir.is_absolute() || same_folder(&dir, cwd) {
            continue;
        }
        for file in &files {
            let candidate = dir.join(file);
            if is_program(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn candidate_files(name: &str) -> Vec<OsString> {
    vec![OsString::from(name)]
}

/// Windows finds `name.exe`, `name.cmd` and the other PATHEXT extensions. A name
/// that already has an extension is tried as it is.
#[cfg(windows)]
fn candidate_files(name: &str) -> Vec<OsString> {
    if Path::new(name).extension().is_some() {
        return vec![OsString::from(name)];
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned());
    exts.split(';')
        .filter(|ext| !ext.is_empty())
        .map(|ext| OsString::from(format!("{name}{ext}")))
        .collect()
}

fn same_folder(dir: &Path, cwd: &Path) -> bool {
    match (fs::canonicalize(dir), fs::canonicalize(cwd)) {
        (Ok(dir), Ok(cwd)) => dir == cwd,
        _ => dir == cwd,
    }
}

fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && is_executable(&meta))
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn write_program(dir: &Path, name: &str, mode: u32) {
        fs::create_dir_all(dir).unwrap();
        let file = dir.join(name);
        fs::write(&file, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn finds_the_first_executable_on_path_and_skips_the_working_folder() {
        let root = tempfile::tempdir().unwrap();
        let (here, first, second) =
            (root.path().join("here"), root.path().join("first"), root.path().join("second"));
        write_program(&here, "tool", 0o755);
        write_program(&first, "tool", 0o644);
        write_program(&second, "tool", 0o755);
        let path = std::env::join_paths([&here, &first, &second]).unwrap();
        assert_eq!(find_in("tool", &path, &here), Some(second.join("tool")));
    }

    #[test]
    fn a_relative_entry_is_skipped() {
        let root = tempfile::tempdir().unwrap();
        let (cwd, bin) = (root.path().join("cwd"), root.path().join("bin"));
        write_program(&bin, "tool", 0o755);
        let path = std::env::join_paths([PathBuf::from("relative"), bin.clone()]).unwrap();
        assert_eq!(find_in("tool", &path, &cwd), Some(bin.join("tool")));
    }

    #[test]
    fn a_name_that_is_not_installed_is_reported_as_such() {
        let error = find_program("yukioshi-no-such-program-xyz").unwrap_err();
        assert!(
            matches!(error, AgentError::NotInstalled(name) if name == "yukioshi-no-such-program-xyz")
        );
    }
}
