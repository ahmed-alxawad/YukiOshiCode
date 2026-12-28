//! The macOS sandbox: Seatbelt rules, written from the profile and run with `sandbox-exec`.
//! Not run on a Mac yet; see the notes in the plan file.

use std::ffi::OsString;
use std::path::PathBuf;

use yukioshi_agent_protocol::ProcessSpec;

use crate::error::SandboxError;
use crate::profile::Profile;
use crate::seatbelt::rules;

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Whether `sandbox-exec` is there to run jobs with.
pub(crate) fn usable(_tool_dirs: &[PathBuf]) -> bool {
    std::path::Path::new(SANDBOX_EXEC).is_file()
}

pub(crate) async fn wrap(
    profile: &Profile,
    spec: ProcessSpec,
    _tool_dirs: &[PathBuf],
    _backend: &std::path::Path,
) -> Result<ProcessSpec, SandboxError> {
    let program = PathBuf::from(SANDBOX_EXEC);
    if !program.is_file() {
        return Err(SandboxError::Unavailable {
            why: "sandbox-exec is missing".into(),
            fix: "Restore /usr/bin/sandbox-exec (macOS ships it), then start the job again".into(),
        });
    }
    let ProcessSpec { program: target, args, cwd, env_set, env_remove, env_keep } = spec;
    let mut wrapped: Vec<OsString> = vec!["-p".into(), rules(profile).into()];
    wrapped.push(target.into_os_string());
    wrapped.extend(args);
    Ok(ProcessSpec { program, args: wrapped, cwd, env_set, env_remove, env_keep })
}
