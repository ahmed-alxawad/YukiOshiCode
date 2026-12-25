//! The contract between the parts of the agent backend. Every other crate builds against this one.

mod browser;
mod data;
mod locate;
#[cfg(target_os = "macos")]
pub mod macos_env;
mod membership;
mod parts;
mod paths;
mod rules;
#[cfg(feature = "testing")]
pub mod testing;

pub use browser::*;
pub use data::*;
pub use locate::{named_path, named_target, project_root};
pub use membership::{Membership, ProcessId};
pub use parts::*;
pub use paths::{NamedPath, ProjectRoot, absolute_in};
pub use rules::decide_permission;

/// Goes up when a change would break an older client.
pub const PROTOCOL_VERSION: u32 = 1;

/// Set by the backend on every process it starts. A caller that carries it, or whose parent does,
/// was started by an agent and may not start jobs.
pub const AGENT_MARK_ENV: &str = "YUKIOSHI_AGENT_MARK";
