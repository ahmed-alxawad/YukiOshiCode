//! Finds an agent program on the user's PATH. The working folder is never searched,
//! so a file planted in a project cannot stand in for an installed agent.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use yukioshi_agent_protocol::AgentError;

use yukioshi_agent_protocol::ProcessSpec;

use crate::shim::{Guard, Resolved, is_batch_file, resolve_shim};

/// Returns the absolute path of the program that starts `name`: the first executable on PATH.
/// A batch shim (npm, pnpm) is read first (see [`crate::shim`]). A shim for a native program gives
/// that program. A shim for a Node script gives the shim itself, which the spawner resolves to
/// Node and the script when it starts it; a shim that cannot be resolved is an error here.
pub fn find_program(name: &str) -> Result<PathBuf, AgentError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let resolved = find_resolved(name)?;
    if resolved.args.is_empty() {
        return Ok(resolved.program);
    }
    let cwd = std::env::current_dir()?;
    find_in(name, &path, &cwd).ok_or_else(|| AgentError::NotInstalled(name.to_owned()))
}

/// The program and the fixed arguments that start `name`, with a batch shim resolved.
pub fn find_resolved(name: &str) -> Result<Resolved, AgentError> {
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err(AgentError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "give a program name, not a path",
        )));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let cwd = std::env::current_dir()?;
    find_resolved_in(name, &path, &cwd)
}

/// [`find_resolved`] with PATH and the working folder given, so tests need not change the process.
pub(crate) fn find_resolved_in(
    name: &str,
    path: &OsStr,
    cwd: &Path,
) -> Result<Resolved, AgentError> {
    let found =
        find_in(name, path, cwd).ok_or_else(|| AgentError::NotInstalled(name.to_owned()))?;
    if !is_batch_file(&found) {
        return Ok(Resolved { program: found, args: Vec::new() });
    }
    let text = fs::read_to_string(&found)?;
    let find_node = || find_in("node", path, cwd);
    // The working folder is the only project folder this layer knows, so it is refused as one.
    let guard = Guard { project: cwd, cwd, find_node: &find_node };
    resolve_shim(&found, &text, &guard)
        .map_err(|reason| AgentError::Io(io::Error::new(io::ErrorKind::InvalidData, reason)))
}

/// The same program with a batch shim replaced by what it starts, so that no child is ever started
/// through cmd.exe. The child's working folder is its project: a shim or a target in it is refused.
pub(crate) fn unshim(mut spec: ProcessSpec, path: &OsStr) -> Result<ProcessSpec, AgentError> {
    if !is_batch_file(&spec.program) {
        return Ok(spec);
    }
    let text = fs::read_to_string(&spec.program)?;
    let own = std::env::current_dir()?;
    let find_node = || find_in("node", path, &spec.cwd);
    let guard = Guard { project: &spec.cwd, cwd: &own, find_node: &find_node };
    let resolved = resolve_shim(&spec.program, &text, &guard)
        .map_err(|reason| AgentError::Io(io::Error::new(io::ErrorKind::InvalidData, reason)))?;
    spec.program = resolved.program;
    spec.args.splice(0..0, resolved.args.into_iter().map(Into::into));
    Ok(spec)
}

/// The search itself, with the PATH and working folder given, so tests need not change the process.
pub(crate) fn find_in(name: &str, path: &OsStr, cwd: &Path) -> Option<PathBuf> {
    yukioshi_agent_resolve::find_in(name, path, Some(cwd), &yukioshi_agent_resolve::default_exts())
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
    fn a_native_shim_in_the_path_folder_resolves_to_its_exe() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        let cwd = root.path().join("cwd");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&cwd).unwrap();
        fs::write(bin.join("claude.exe"), "x").unwrap();
        let shim = bin.join("claude.cmd");
        fs::write(&shim, include_str!("../tests/fixtures/shim/native-claude.cmd")).unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
        let resolved =
            find_resolved_in("claude.cmd", &std::env::join_paths([&bin]).unwrap(), &cwd).unwrap();
        assert_eq!(resolved, Resolved { program: bin.join("claude.exe"), args: Vec::new() });
    }

    #[test]
    fn a_name_that_is_not_installed_is_reported_as_such() {
        let error = find_program("yukioshi-no-such-program-xyz").unwrap_err();
        assert!(
            matches!(error, AgentError::NotInstalled(name) if name == "yukioshi-no-such-program-xyz")
        );
    }

    #[test]
    fn a_shim_is_started_as_node_and_its_script_with_the_callers_arguments() {
        let root = tempfile::tempdir().unwrap();
        let [bin, project] = ["bin", "project"].map(|name| root.path().join(name));
        let script = bin.join("node_modules/@anthropic-ai/claude-code/cli.js");
        for dir in [script.parent().unwrap(), &project] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(&script, "x").unwrap();
        for file in ["node", "node.exe"] {
            fs::write(bin.join(file), "x").unwrap();
            fs::set_permissions(bin.join(file), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let shim = bin.join("claude.cmd");
        fs::write(
            &shim,
            "\"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n\
             SET \"_prog=%dp0%\\node.exe\"\r\n",
        )
        .unwrap();
        let spec = ProcessSpec {
            program: shim.clone(),
            args: vec!["--x".into()],
            cwd: project.clone(),
            env_set: Default::default(),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };
        let path = std::env::join_paths([&bin]).unwrap();
        let direct = unshim(spec.clone(), &path).unwrap();
        assert!(direct.program.starts_with(&bin) && direct.program != shim, "{direct:?}");
        assert_eq!(direct.args.len(), 2);
        assert_eq!(PathBuf::from(&direct.args[0]), script);
        // A shim inside the project is never followed.
        let inside = ProcessSpec { cwd: root.path().to_path_buf(), ..spec };
        assert!(unshim(inside, &path).is_err());
    }
}
