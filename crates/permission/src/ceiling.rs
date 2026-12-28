//! The ceiling of the read-only modes: a session that runs Plan, Reasoning or Research, or sits under one, may not do what
//! that mode may not, and a subagent may only narrow the rules of its restricted parent.
//!
//! The walk up the sessions needs the stored sessions and the agent registry. Those belong to the session store and the
//! agent service, so this module reads them through the `SessionTree` trait. The service implements it.

use std::collections::HashSet;

use crate::mode::{self, StoredSession};
use crate::rule::{Mode, Rule};

/// Marks the request of a shell command in a restricted mode that no OS sandbox confines. A person answers it.
pub const UNCONFINED_SHELL: &str = "read_only_unsandboxed";

/// What a person is told about an unconfined shell command in a restricted mode.
pub const UNCONFINED_NOTICE: &str = "Plan, Reasoning and Research mode ask before every shell command that runs without an OS sandbox, because it could sign in to the local server. Turn on the sandbox or use Build mode.";

/// An agent a session ran, with the permissions it was registered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRef {
    pub id: String,
    pub permissions: Vec<Rule>,
}

/// The stored sessions and their agents, as the ceiling reads them.
pub trait SessionTree {
    /// The stored session, or `None` when no session has that id.
    fn session(&self, id: &str) -> Option<StoredSession>;

    /// The agents a session ran: its selected agent, then the agent of its latest reply. An agent that is not registered
    /// is left out.
    fn agents(&self, id: &str) -> Vec<AgentRef>;
}

/// A restricted mode, named as the messages name it, for an agent id.
pub fn restricted_name(agent_id: &str) -> Option<&'static str> {
    match agent_id {
        "plan" => Some("Plan"),
        "reasoning" => Some("Reasoning"),
        "research" => Some("Research"),
        _ => None,
    }
}

/// The name of the mode that keeps a session read-only, its own or one above it: a restricted agent or the plan
/// permission mode. `None` when the session may do what its rules allow.
pub fn restriction(tree: &impl SessionTree, session_id: &str) -> Option<&'static str> {
    let mut seen = HashSet::new();
    let mut current = Some(session_id.to_string());
    while let Some(id) = current.take() {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(stored) = tree.session(&id) else {
            break;
        };
        if let Some(name) = tree.agents(&id).iter().find_map(|agent| restricted_name(&agent.id)) {
            return Some(name);
        }
        current = stored.parent_id;
    }
    if mode::resolve(|id| tree.session(id), session_id) == Mode::Plan {
        return Some("Plan");
    }
    None
}

/// Why a session may not start, prompt or steer `target`, or work that has no session yet. A read-only session reaches
/// only itself and its own subagents, which carry its ceiling.
pub fn outside(tree: &impl SessionTree, session_id: &str, target: Option<&str>) -> Option<String> {
    let mode_name = restriction(tree, session_id)?;
    let mut seen = HashSet::new();
    let mut current = target.map(str::to_string);
    while let Some(id) = current.take() {
        if seen.contains(&id) {
            break;
        }
        if id == session_id {
            return None;
        }
        seen.insert(id.clone());
        current = tree.session(&id).and_then(|stored| stored.parent_id);
    }
    Some(format!(
        "{mode_name} mode refused: this session may not start or steer work outside itself. Ask the user to leave {mode_name} mode."
    ))
}

/// The rules of one restricted mode above a session, with the message of a refused call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ceiling {
    pub mode_name: &'static str,
    pub rules: Vec<Rule>,
    pub message: String,
}

/// The rules of the restricted modes above a session, one ceiling per mode. A subagent's own agent can only narrow them.
/// Read from the stored sessions on every request, so leaving the mode in the parent frees the subagent.
pub fn resolve(tree: &impl SessionTree, session_id: &str) -> Vec<Ceiling> {
    let mut seen = HashSet::new();
    seen.insert(session_id.to_string());
    let mut found: Vec<AgentRef> = Vec::new();
    let mut current = tree.session(session_id).and_then(|stored| stored.parent_id);
    while let Some(id) = current.take() {
        if seen.contains(&id) {
            break;
        }
        seen.insert(id.clone());
        if tree.session(&id).is_none() {
            break;
        }
        for agent in tree.agents(&id) {
            if restricted_name(&agent.id).is_none() {
                continue;
            }
            match found.iter_mut().find(|known| known.id == agent.id) {
                Some(known) => *known = agent,
                None => found.push(agent),
            }
        }
        current = tree.session(&id).and_then(|stored| stored.parent_id);
    }
    found
        .into_iter()
        .filter_map(|agent| {
            let mode_name = restricted_name(&agent.id)?;
            Some(Ceiling {
                mode_name,
                message: format!(
                    "{mode_name} mode refused this tool call: a subagent may do nothing that {mode_name} mode may not. Stay read-only, or ask the user to leave {mode_name} mode."
                ),
                rules: agent.permissions,
            })
        })
        .collect()
}
