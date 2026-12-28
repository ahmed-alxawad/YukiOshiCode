//! Adapter for Claude Code. One `claude` process per session, kept open between turns, driven
//! with `--input-format stream-json` and `--output-format stream-json` over its stdio. Permission
//! requests arrive as `control_request` messages and are answered here or handed to the user.
//! The message shapes are recorded in analysis/agent-protocols.md, section 2.13.

mod adapter;
mod args;
mod job_tools;
mod lines;
mod session;
mod sessions;
mod settings;
mod state;
mod translate;
mod usage;

pub use adapter::ClaudeAdapter;
