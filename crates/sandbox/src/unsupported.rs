//! Systems with no sandbox yet (Windows). A job there does not start, and the message says so.

use std::path::PathBuf;

use yukioshi_agent_protocol::ProcessSpec;

use crate::error::SandboxError;
use crate::profile::Profile;

/// No sandbox on this system, so none is usable.
pub(crate) fn usable(_tool_dirs: &[PathBuf]) -> bool {
    false
}

pub(crate) async fn wrap(
    _profile: &Profile,
    _spec: ProcessSpec,
    _tool_dirs: &[PathBuf],
    _backend: &std::path::Path,
) -> Result<ProcessSpec, SandboxError> {
    Err(SandboxError::Unavailable {
        why: "the sandbox for background agents is not possible on this system yet".into(),
        fix: "Use a Linux or macOS computer, or wait for the Windows sandbox (crates/windows-sandbox); the job is not started without a sandbox".into(),
    })
}
