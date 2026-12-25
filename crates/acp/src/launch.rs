use std::{ffi::OsString, path::PathBuf};

use yukioshi_agent_protocol::AgentKind;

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
        }
    }

    /// `opencode acp`. OpenCode does not report its quota over ACP.
    pub fn opencode(program: PathBuf, env_remove: Vec<String>) -> Self {
        Self {
            kind: AgentKind::Opencode,
            program,
            args: vec!["acp".into()],
            usage_args: None,
            env_remove,
        }
    }
}
