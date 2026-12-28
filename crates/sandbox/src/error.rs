//! Why a sandbox cannot be used. Every message says what the user can do about it.

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    /// The sandbox cannot run on this system, so the job must not start without it.
    #[error("the agent sandbox is not available: {why}. {fix}")]
    Unavailable { why: String, fix: String },
    /// The folders asked for cannot be shown safely, for example a project inside a secret folder.
    #[error("{0}")]
    Refused(String),
    #[error("cannot prepare the sandbox folders: {0}")]
    Io(#[from] io::Error),
}
