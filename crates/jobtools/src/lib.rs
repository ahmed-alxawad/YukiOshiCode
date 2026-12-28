//! The job tools of the agent backend: one small MCP server that lets Claude Code, Codex,
//! Antigravity and OpenCode start and steer jobs of the other agents, under the rights of the
//! job that started them.
//!
//! The server (`mcp`) only relays. The backend holds the job tree (`guard`) and runs the tools
//! (`tools`), so a child can never get more than its parent, whatever it sends.

pub mod client;
pub mod gate;
pub mod guard;
pub mod handbook_tool;
pub mod handover;
pub mod mcp;
pub mod redact;
pub mod sanitize;
pub mod secret;
pub mod stdio;
pub mod tools;
pub mod wire;
