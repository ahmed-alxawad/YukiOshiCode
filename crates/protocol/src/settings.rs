//! The safety settings of a running backend as plain values. `hello` reports them and
//! `settings.apply` sets them. They are the user's own settings: only the user's own client may
//! change them, and no value here is ever a secret (environment names are kept, never values).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::AgentKind;

/// Whether background agents run in the sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Switch {
    On,
    Off,
}

/// The safety settings in force. A `settings.apply` call sends all of them, not a part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Safety {
    /// `on` or `off`: whether background agents run in the sandbox.
    pub agent_sandbox: Switch,
    /// Extra hosts for the `service` network level: an exact name, or `.suffix` for every name under it.
    pub allow_hosts: Vec<String>,
    /// Environment names that each agent keeps although they look like secrets. Names only.
    pub env_keep: BTreeMap<AgentKind, Vec<String>>,
    /// The program of an agent, from the user's configuration. An agent without one is looked up in PATH.
    pub programs: BTreeMap<AgentKind, String>,
    /// Jobs that run at the same time. The rest wait in the queue. At least 1.
    pub max_running: usize,
    /// The revision of these settings. `hello` and an accepted `settings.apply` report it; it goes up
    /// on every accepted apply. A `settings.apply` request must carry the revision it was based on:
    /// a missing or old one is refused with `RpcError::REVISION_STALE`, and nothing changes.
    #[serde(default)]
    pub revision: Option<u64>,
    /// Refuse a job whose agent's own sandbox cannot start inside YukiOshi's, instead of running it
    /// with YukiOshi's sandbox only.
    #[serde(default)]
    pub require_agent_sandbox: bool,
}

impl Safety {
    /// Whether this takes away something that `before` allows: the sandbox is turned on, or a host
    /// or a kept name is dropped. Only then must the running sessions be closed. Adding a host or a
    /// name, changing a program and changing the job limit are looser or not comparable, so they
    /// reach the running sessions only from their next start.
    pub fn is_stricter_than(&self, before: &Safety) -> bool {
        let sandbox_on = self.agent_sandbox == Switch::On && before.agent_sandbox == Switch::Off;
        let host_dropped = before.allow_hosts.iter().any(|host| !self.allow_hosts.contains(host));
        let name_dropped = before.env_keep.iter().any(|(agent, names)| {
            let now = self.env_keep.get(agent);
            names.iter().any(|name| !now.is_some_and(|now| now.contains(name)))
        });
        let both_demanded = self.require_agent_sandbox && !before.require_agent_sandbox;
        sandbox_on || host_dropped || name_dropped || both_demanded
    }

    /// The facts that `hello` answers: these settings as they are, plus whether the backend keeps
    /// running while it is idle. The keys are the names the start options use.
    pub fn for_hello(&self, keep_running: bool) -> Map<String, Value> {
        let mut facts = match serde_json::to_value(self) {
            Ok(Value::Object(facts)) => facts,
            _ => Map::new(),
        };
        facts.insert("keep_running".into(), Value::Bool(keep_running));
        facts
    }
}

/// Holds the safety settings and changes them. Implemented by the program that starts the backend,
/// because only it knows the parts that the settings reach. The engine calls it and nothing else does.
pub trait SafetyControl: Send + Sync {
    /// The settings in force now.
    fn current(&self) -> Safety;
    /// Whether the backend was started with `--keep-running`. A start option: `settings.apply` does not change it.
    fn keep_running(&self) -> bool;
    /// What else `hello` says about how the backend was started: options that `settings.apply`
    /// cannot change, so that a client can tell whether they are what its user asks for.
    fn start_facts(&self) -> Map<String, Value> {
        Map::new()
    }
    /// Checks `next` as a whole and, when it is valid, puts it in force for new starts. Nothing
    /// changes when it is refused. Returns whether it is stricter than the settings before, so
    /// that the engine closes the running sessions.
    fn apply(&self, next: &Safety) -> Result<bool, String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Safety {
        Safety {
            require_agent_sandbox: false,
            agent_sandbox: Switch::On,
            allow_hosts: vec!["cdn.example.com".into(), ".example.org".into()],
            env_keep: BTreeMap::from([(AgentKind::Claude, vec!["AWS_PROFILE".into()])]),
            programs: BTreeMap::new(),
            max_running: 4,
            revision: Some(1),
        }
    }

    #[test]
    fn only_less_access_or_fewer_names_is_stricter() {
        let before = settings();
        let mut next = before.clone();
        next.max_running = 1;
        next.programs.insert(AgentKind::Codex, "/opt/codex".into());
        next.allow_hosts.push("new.example.net".into());
        next.env_keep.get_mut(&AgentKind::Claude).expect("kept").push("AWS_REGION".into());
        assert!(!next.is_stricter_than(&before), "looser or not comparable changes wait");

        let mut fewer = before.clone();
        fewer.allow_hosts.pop();
        assert!(fewer.is_stricter_than(&before), "a host dropped");
        let mut no_name = before.clone();
        no_name.env_keep.clear();
        assert!(no_name.is_stricter_than(&before), "a kept name dropped");
        let mut off = before.clone();
        off.agent_sandbox = Switch::Off;
        assert!(!off.is_stricter_than(&before), "sandbox off is looser");
        assert!(before.is_stricter_than(&off), "sandbox on is stricter");
    }

    #[test]
    fn hello_reports_the_names_and_values_of_the_settings() {
        let facts = settings().for_hello(false);
        assert_eq!(facts["agent_sandbox"], "on");
        assert_eq!(facts["allow_hosts"][1], ".example.org");
        assert_eq!(facts["env_keep"]["claude"][0], "AWS_PROFILE");
        assert_eq!(facts["max_running"], 4);
        assert_eq!(facts["keep_running"], false);
        assert_eq!(facts["revision"], 1);
        assert!(facts.contains_key("programs"));
    }
}
