//! Starts agent programs so that each one ends with everything it started.
//!
//! A child leads its own process group (a job object on Windows) and carries a
//! mark in its environment. `stop` ends the whole tree. When the backend dies,
//! children end with it where the system allows, and the next start ends the
//! marked leftovers.

mod child;
mod env;
mod path;
mod platform;
mod registry;
mod shim;
mod spawner;
mod stderr;
mod sweep;
#[cfg(unix)]
mod watch;

pub use child::ChildPipe;
pub use env::clean_env;
pub use path::{find_program, find_resolved};
pub use platform::{PIPE_READ_PLACEHOLDER, PIPE_WRITE_PLACEHOLDER};
pub use shim::Resolved;
pub use spawner::{KeptEnv, Supervisor};
#[cfg(unix)]
pub use watch::{WATCH_ARG, run_watcher};
