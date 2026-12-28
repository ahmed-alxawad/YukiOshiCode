//! The sandbox every background agent runs in. It wraps the program a job starts so that the
//! program sees the project, its own sign-in folders and nothing else that is secret.
//!
//! Linux uses bubblewrap, macOS uses Seatbelt rules, and Windows uses an AppContainer through the
//! launcher `yukioshi-sandbox-windows`. The backend turns the launcher on by default on Windows; a job
//! there does not start without it (tasks/windows-sandbox-design.md). Only the user can turn the
//! sandbox off; a project, a model or an agent never can.

mod agent;
#[cfg(any(test, windows))]
mod cmd_script;
mod error;
mod hidden;
#[cfg(unix)]
mod job_helper;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod jobtemp;
mod placeholder;
#[cfg_attr(not(windows), allow(dead_code))]
mod plan;
mod profile;
#[cfg(any(test, windows))]
mod record;
#[cfg(unix)]
mod relay;
mod sandbox;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(test, target_os = "macos"))]
mod seatbelt;
#[cfg(target_os = "linux")]
mod seccomp;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;

pub use agent::{Agent, Homes};
pub use agent::{PROTECTED_GIT_NAMES, PROTECTED_PROJECT_NAMES, Part};
pub use error::SandboxError;
pub use hidden::HiddenFolders;
#[cfg(unix)]
pub use job_helper::{JOB_HELPER_ARG, run_job_helper};
pub use placeholder::{Lease, remove_placeholder};
pub use profile::server_folders;
pub use profile::{Jail, Layout, Profile, RelayEnd, Replacement, Root, Target, TargetKind};
#[cfg(unix)]
pub use relay::{Relay, RelayConfig, forward as forward_relay};
pub use sandbox::{RelayOptions, Sandbox, Setting, WindowsOptions, Wrapped};
#[cfg(windows)]
pub use windows::run_launcher;

/// The Windows launcher only runs on Windows. Anywhere else it says so and starts nothing.
#[cfg(not(windows))]
pub fn run_launcher(_args: &[std::ffi::OsString]) -> i32 {
    eprintln!(
        "yukioshi-sandbox-windows: the launcher runs only on Windows; the program was not run"
    );
    125
}

/// Where the Windows launcher keeps its grant records, inside the backend's data folder.
pub fn windows_state_folder(backend: &std::path::Path) -> std::path::PathBuf {
    backend.join("windows-launch")
}
