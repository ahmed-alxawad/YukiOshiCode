use std::{ffi::OsString, path::PathBuf};

use yukioshi_agent_protocol::AgentKind;

/// Whether `agy acp` asks before each command, file change and network access. Not proven yet:
/// the real run in reports/backend-2026-12/tasks/agy-1-report.md has to show it. Until then a job
/// is refused unless its policy already allows all three (see `adapter.rs`).
pub const ANTIGRAVITY_ASKS: bool = false;

/// How to start one ACP program and how to read its quota.
#[derive(Debug, Clone)]
pub struct Launch {
    pub kind: AgentKind,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Arguments that print the remaining quota, when the program has such a command.
    pub usage_args: Option<Vec<OsString>>,
    /// Variables the backend removes from the child's environment.
    pub env_remove: Vec<String>,
    /// Whether the program asks before it runs a command, changes a file or uses the network.
    /// When false, a job that does not already allow all three is refused.
    pub asks_before_actions: bool,
}

impl Launch {
    /// `agy acp` with the sandbox on. Sessions run in one process; the sandbox is a launch flag.
    pub fn antigravity(program: PathBuf, env_remove: Vec<String>) -> Self {
        Self {
            kind: AgentKind::Antigravity,
            program,
            args: vec!["acp".into(), "--sandbox".into()],
            usage_args: Some(vec!["usage".into()]),
            env_remove,
            asks_before_actions: ANTIGRAVITY_ASKS,
        }
    }

    /// `opencode acp`. OpenCode does not report its quota over ACP. Its recorded session asked
    /// before edits and commands; the network case was not recorded.
    pub fn opencode(program: PathBuf, env_remove: Vec<String>) -> Self {
        Self {
            kind: AgentKind::Opencode,
            program,
            args: vec!["acp".into()],
            usage_args: None,
            env_remove,
            asks_before_actions: true,
        }
    }
}
