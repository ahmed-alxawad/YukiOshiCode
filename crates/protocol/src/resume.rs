//! How each agent's own interface is told to continue a session. A job is opened in the user's
//! terminal with these arguments, so the backend, not the client, decides them. Claude's and
//! Codex's were tried with the real programs; Antigravity's and OpenCode's follow Herdr's table
//! and are not tried yet.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::AgentKind;

/// The command that continues a job's session in the agent's own interface, run in `cwd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeCommand {
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

/// The arguments that continue `session` in the agent's interface. The id comes from the agent,
/// so an id that reads as an option is refused.
pub fn resume_args(agent: AgentKind, session: &str) -> Result<Vec<String>, String> {
    let flags: &[&str] = match agent {
        AgentKind::Claude => &["--resume"],
        AgentKind::Codex => &["resume"],
        AgentKind::Antigravity => &["--conversation"],
        AgentKind::Opencode => &["--session"],
    };
    if session.starts_with('-') {
        return Err("that is no session id".into());
    }
    Ok(flags.iter().copied().chain([session]).map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_gets_its_own_way_to_continue_a_session() {
        let argv = |agent| resume_args(agent, "s-1").unwrap();
        assert_eq!(argv(AgentKind::Claude), ["--resume", "s-1"]);
        assert_eq!(argv(AgentKind::Codex), ["resume", "s-1"]);
        assert_eq!(argv(AgentKind::Antigravity), ["--conversation", "s-1"]);
        assert_eq!(argv(AgentKind::Opencode), ["--session", "s-1"]);
    }

    #[test]
    fn an_id_that_reads_as_an_option_is_refused() {
        assert!(resume_args(AgentKind::Opencode, "-x").is_err());
        assert!(resume_args(AgentKind::Claude, "--all").is_err());
    }
}
