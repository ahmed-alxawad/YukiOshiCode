//! The contract between the parts of the agent backend. Every other crate builds against this one.

mod container;
mod data;
mod locate;
#[cfg(target_os = "macos")]
pub mod macos_env;
mod membership;
mod parts;
mod paths;
mod resume;
mod rules;
mod session_id;
mod settings;
#[cfg(feature = "testing")]
pub mod testing;

pub use container::{job_container_name, job_container_slots};
pub use data::*;
pub use locate::{named_path, named_target, project_root};
pub use membership::{Membership, ProcessId};
pub use parts::*;
pub use paths::{NamedPath, ProjectRoot, absolute_in};
pub use resume::{ResumeCommand, resume_args};
pub use rules::{approval_reaches, decide_permission};
pub use session_id::valid_session_id;
pub use settings::{Safety, SafetyControl, Switch};

/// Goes up when a change would break an older client.
pub const PROTOCOL_VERSION: u32 = 1;

/// Set by the backend on every process it starts. A caller that carries it, or whose parent does,
/// was started by an agent and may not start jobs.
pub const AGENT_MARK_ENV: &str = "YUKIOSHI_AGENT_MARK";
