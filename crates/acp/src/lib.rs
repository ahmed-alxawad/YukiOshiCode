//! Adapter for agents that speak the Agent Client Protocol (ACP) over stdin and stdout:
//! Antigravity (`agy acp`) and OpenCode (`opencode acp`). One process per program serves several
//! sessions. The protocol facts it relies on are in the backend's agent-protocols notes
//! (sections 3 and 4.3) and in the ACP schema v1 that the clients of the fork use.

mod adapter;
mod files;
mod host;
mod launch;
mod lines;
mod locate;
mod map;
mod permission;
mod platform;
mod rpc;
mod session;
mod usage;
mod wire;

pub use adapter::AcpAdapter;
pub use launch::Launch;
pub use locate::find_program;
