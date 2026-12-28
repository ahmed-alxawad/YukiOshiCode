//! The optional agent VM. Background agents can run in a container (Podman or Docker) with their
//! own network, limits and user mapping, instead of the agent sandbox. It is only for agents, and
//! only when the user chose it; the agent sandbox stays the default. A missing VM is an error for
//! the user to decide on, never a silent fallback.
//!
//! Strength: a container shares this computer's kernel. A virtual machine with its own kernel
//! (Docker Sandboxes, libkrun) is stronger. Detection and the plan say which one is in use.
//!
//! Nothing here installs, downloads, pulls or builds. The plan is data that the program shows, and
//! the user confirms each step.

mod commands;
mod detect;
mod engine;
mod error;
mod home;
mod host;
mod mounts;
mod placeholders;
mod plan;
mod recipe;
mod run;
pub mod signin;
mod spawner;
mod sweep;

pub use commands::{LABEL, NAME_PREFIX, sbx};
pub use detect::{detect, find_in, owner_ids, search_dirs};
pub use engine::{Detection, EngineKind, EngineStatus, Kvm};
pub use error::VmError;
pub use host::host_label;
pub use mounts::{
    Mount, RELAY_SOCKET_NAME, StateRule, refuse_server_folders, state_mounts, validate_mounts,
};
pub use plan::{Step, plan, plan_network_reach, plan_real_vm};
pub use recipe::containerfile;
pub use run::{
    Forwarder, Isolation, Limits, Network, RELAY_PORT, RESERVED_ENV, RunSpec, UserMap, client_env,
    run_args,
};
pub use spawner::{AgentProfile, VmConfig, VmSpawner};
pub use sweep::{backend_of, leftovers, parse_names};

/// The sentences the program shows about what the VM does and does not stop. Only what the engine
/// enforces is claimed here.
pub const STRENGTH_NOTE: &str = "A container shares this computer's Linux kernel; a kernel bug can cross it. \
A real virtual machine (Podman with libkrun) has its own kernel, and only that is called a virtual machine. \
A job with network access gets its own network. Without administrator rights no firewall rule is set, \
so private addresses, loopback of this computer and cloud metadata addresses may be reachable; \
the user must accept this in the plan. The one route meant for the job is its endpoint socket.";
