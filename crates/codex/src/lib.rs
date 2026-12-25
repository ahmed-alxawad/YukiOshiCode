//! Adapter for Codex: drives `codex app-server` over stdin and stdout, one process for all sessions.
//! The protocol facts it relies on are recorded in the backend's agent-protocols notes (section 1).

mod adapter;
mod conn;
mod events;
mod hub;
mod params;
mod policy;
mod requests;
mod route;
mod session;
mod usage;
mod wire;

pub use adapter::CodexAdapter;
