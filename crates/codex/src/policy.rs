//! Turns a job's `Policy` into Codex's own sandbox and approval settings, and matches permission
//! requests against the policy rules. Never looser than the policy asks for.

use std::path::Path;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{Access, Network, Policy};

/// Codex's settings for one job, in the forms the app-server takes them.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexSettings {
    /// `untrusted`: Codex asks before anything that is not known to be safe.
    pub approval_policy: &'static str,
    /// The mode name used by `thread/start` and `thread/resume`.
    pub sandbox_mode: &'static str,
    /// The full policy, sent with every turn, because the mode name does not name the writable folder.
    pub sandbox_policy: Value,
    /// Set when the policy asks for something the adapter gives less of, in words for the user.
    pub notice: Option<String>,
}

impl CodexSettings {
    /// Turns Codex's own sandbox off, for a system where it cannot start inside YukiOshi's. The
    /// approval policy stays.
    pub fn only_outer_sandbox(&mut self) {
        self.sandbox_mode = "danger-full-access";
        self.sandbox_policy = json!({"type": "dangerFullAccess"});
    }
}

/// Codex's settings for one job. `sandboxed` says whether the outer sandbox enforces the network:
/// `service` is then on, because the sandbox's relay limits it. Without the sandbox, codex has no
/// relay of its own, so `service` is off.
pub fn settings_for(policy: &Policy, cwd: &Path, sandboxed: bool) -> CodexSettings {
    let network = network_switch(policy.network, sandboxed);
    let project = || project_sandbox(cwd, network);
    match policy.access {
        Access::ReadOnly => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "read-only",
            sandbox_policy: json!({"type": "readOnly", "networkAccess": network}),
            notice: None,
        },
        Access::Project => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "workspace-write",
            sandbox_policy: project(),
            notice: None,
        },
        Access::Full if network => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "danger-full-access",
            sandbox_policy: json!({"type": "dangerFullAccess"}),
            notice: None,
        },
        Access::Full => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "workspace-write",
            sandbox_policy: project(),
            notice: Some(
                "Full access without network is run as project access: the job may write only in its folder."
                    .into(),
            ),
        },
    }
}

/// Codex's own network switch for a level: `full` is on, `off` is off, `service` is on only
/// inside the outer sandbox.
pub fn network_switch(level: Network, sandboxed: bool) -> bool {
    match level {
        Network::Full => true,
        Network::Service => sandboxed,
        Network::Off => false,
    }
}

fn project_sandbox(cwd: &Path, network: bool) -> Value {
    json!({
        "type": "workspaceWrite",
        "writableRoots": [cwd],
        "networkAccess": network,
        "excludeSlashTmp": true,
        "excludeTmpdirEnvVar": true,
    })
}

/// Checks the settings that the app-server reports for a thread. A reply without either setting
/// is refused, and so is one that differs from the asked settings in a way that loosens them.
pub fn check_reported(
    asked: &CodexSettings,
    reported_approval: Option<&Value>,
    reported_sandbox: Option<&Value>,
) -> Result<(), String> {
    let approval = reported_approval
        .ok_or("codex did not report its approval policy, so the session is refused")?;
    if approval_rank(approval) > approval_rank(&json!(asked.approval_policy)) {
        return Err(format!("codex reports approval policy {approval}, looser than asked"));
    }
    let sandbox =
        reported_sandbox.ok_or("codex did not report its sandbox, so the session is refused")?;
    sandbox_matches(&asked.sandbox_policy, sandbox)
}

/// Every field the asked sandbox names must be reported, and the reply may not grant more.
fn sandbox_matches(asked: &Value, reported: &Value) -> Result<(), String> {
    let refused = || format!("codex reports sandbox {reported}, looser than asked ({asked})");
    if reported.get("type") != asked.get("type") {
        return Err(refused());
    }
    for key in ["networkAccess", "excludeSlashTmp", "excludeTmpdirEnvVar"] {
        if let Some(wanted) = asked.get(key)
            && !as_tight_as_asked(key, wanted, reported.get(key))
        {
            return Err(refused());
        }
    }
    if asked.get("type") == Some(&json!("workspaceWrite")) && !roots_within(asked, reported) {
        return Err(refused());
    }
    Ok(())
}

/// Whether a reported switch is at least as tight as the asked one. Codex may answer with a
/// tighter value than asked, for instance no network where `service` was asked, because its
/// reply does not name the network for a read-only sandbox. A looser value is refused.
fn as_tight_as_asked(key: &str, wanted: &Value, reported: Option<&Value>) -> bool {
    match (wanted.as_bool(), reported.and_then(Value::as_bool)) {
        // Network access is on for `true`; the exclusions are on for `true`, which is the tighter one.
        (Some(wanted), Some(reported)) if key == "networkAccess" => !reported || wanted,
        (Some(wanted), Some(reported)) => !wanted || reported,
        _ => reported == Some(wanted),
    }
}

fn roots_within(asked: &Value, reported: &Value) -> bool {
    let allowed = asked.get("writableRoots").and_then(Value::as_array);
    let granted = reported.get("writableRoots").and_then(Value::as_array);
    match (allowed, granted) {
        (Some(allowed), Some(granted)) => granted.iter().all(|root| allowed.contains(root)),
        _ => false,
    }
}

fn approval_rank(value: &Value) -> u8 {
    match value.as_str() {
        Some("untrusted") => 0,
        Some("on-request") => 1,
        Some("never") => 2,
        // Granular or unknown settings may skip questions, so they count as the loosest.
        _ => 3,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::requests;
    use yukioshi_agent_protocol::{
        Action, Effect, NamedPath, PolicyRule, ProjectRoot, Request, decide_permission,
        named_target,
    };

    fn policy(access: Access, network: yukioshi_agent_protocol::Network) -> Policy {
        Policy { access, network, rules: Vec::new() }
    }

    #[test]
    fn without_its_own_sandbox_codex_still_asks_for_approval() {
        for access in [Access::ReadOnly, Access::Project] {
            let policy = Policy { access, ..Policy::default() };
            let mut settings = settings_for(&policy, Path::new("/work"), true);
            let asks = settings.approval_policy;
            settings.only_outer_sandbox();
            assert_eq!(settings.approval_policy, asks);
            assert_eq!(settings.approval_policy, "untrusted");
            assert_eq!(settings.sandbox_mode, "danger-full-access");
            assert_eq!(settings.sandbox_policy, json!({"type": "dangerFullAccess"}));
        }
    }

    #[test]
    fn project_access_writes_only_in_the_folder_and_not_in_temp_folders() {
        let cwd = Path::new("/work/project");
        let settings = settings_for(
            &policy(Access::Project, yukioshi_agent_protocol::Network::Off),
            cwd,
            true,
        );
        assert_eq!(settings.approval_policy, "untrusted");
        assert_eq!(settings.sandbox_mode, "workspace-write");
        assert_eq!(settings.sandbox_policy["writableRoots"], json!(["/work/project"]));
        assert_eq!(settings.sandbox_policy["networkAccess"], json!(false));
        assert_eq!(settings.sandbox_policy["excludeSlashTmp"], json!(true));
        assert_eq!(settings.sandbox_policy["excludeTmpdirEnvVar"], json!(true));
        assert!(settings.notice.is_none());
    }

    #[test]
    fn read_only_access_is_read_only() {
        let settings = settings_for(
            &policy(Access::ReadOnly, yukioshi_agent_protocol::Network::Full),
            Path::new("/w"),
            true,
        );
        assert_eq!(settings.sandbox_mode, "read-only");
        assert_eq!(settings.sandbox_policy, json!({"type": "readOnly", "networkAccess": true}));
    }

    #[test]
    fn full_access_with_network_is_the_only_danger_mode() {
        let settings = settings_for(
            &policy(Access::Full, yukioshi_agent_protocol::Network::Full),
            Path::new("/w"),
            true,
        );
        assert_eq!(settings.sandbox_policy, json!({"type": "dangerFullAccess"}));
        assert!(settings.notice.is_none());
    }

    #[test]
    fn full_access_without_network_is_narrowed_and_says_so() {
        let settings = settings_for(
            &policy(Access::Full, yukioshi_agent_protocol::Network::Off),
            Path::new("/w"),
            true,
        );
        assert_eq!(settings.sandbox_mode, "workspace-write");
        assert_eq!(settings.sandbox_policy["writableRoots"], json!(["/w"]));
        assert!(settings.notice.is_some());
    }

    fn project_asked() -> CodexSettings {
        settings_for(
            &policy(Access::Project, yukioshi_agent_protocol::Network::Off),
            Path::new("/w/project"),
            true,
        )
    }

    fn project_reply() -> Value {
        json!({
            "type": "workspaceWrite",
            "writableRoots": ["/w/project"],
            "networkAccess": false,
            "excludeTmpdirEnvVar": true,
            "excludeSlashTmp": true,
        })
    }

    #[test]
    fn a_reply_that_matches_the_asked_sandbox_is_accepted() {
        let asked = project_asked();
        assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&project_reply())).is_ok());
        let read_only = settings_for(
            &policy(Access::ReadOnly, yukioshi_agent_protocol::Network::Off),
            Path::new("/w"),
            true,
        );
        let reply = json!({"type": "readOnly", "networkAccess": false});
        assert!(check_reported(&read_only, Some(&json!("untrusted")), Some(&reply)).is_ok());
    }

    #[test]
    fn a_reply_without_its_approval_policy_or_sandbox_is_refused() {
        let asked = project_asked();
        assert!(check_reported(&asked, None, Some(&project_reply())).is_err());
        assert!(check_reported(&asked, Some(&json!("untrusted")), None).is_err());
    }

    #[test]
    fn a_reply_with_a_looser_approval_policy_is_refused() {
        let asked = project_asked();
        assert!(check_reported(&asked, Some(&json!("never")), Some(&project_reply())).is_err());
        assert!(
            check_reported(&asked, Some(&json!({"granular": {}})), Some(&project_reply())).is_err()
        );
    }

    #[test]
    fn a_reply_with_a_different_sandbox_type_is_refused() {
        let asked = project_asked();
        let full = json!({"type": "dangerFullAccess"});
        assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&full)).is_err());
    }

    #[test]
    fn a_reply_with_a_field_looser_than_asked_is_refused() {
        let asked = project_asked();
        let network = json!({"networkAccess": true});
        let tmp = json!({"excludeSlashTmp": false});
        let env = json!({"excludeTmpdirEnvVar": false});
        for looser in [network, tmp, env] {
            let mut reply = project_reply();
            reply
                .as_object_mut()
                .expect("object")
                .extend(looser.as_object().expect("object").clone());
            assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&reply)).is_err());
        }
    }

    #[test]
    fn a_reply_tighter_than_asked_on_network_is_accepted_and_a_looser_one_is_refused() {
        let asked = json!({"type": "readOnly", "networkAccess": true});
        let tighter = json!({"type": "readOnly", "networkAccess": false});
        assert!(sandbox_matches(&asked, &tighter).is_ok());
        assert!(sandbox_matches(&tighter, &asked).is_err());
    }

    #[test]
    fn a_reply_missing_a_field_the_policy_names_is_refused() {
        let asked = project_asked();
        let mut reply = project_reply();
        reply.as_object_mut().expect("object").remove("excludeSlashTmp");
        assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&reply)).is_err());
        let mut reply = project_reply();
        reply.as_object_mut().expect("object").remove("writableRoots");
        assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&reply)).is_err());
    }

    #[test]
    fn a_reply_with_a_root_outside_the_folder_is_refused() {
        let asked = project_asked();
        let mut reply = project_reply();
        reply["writableRoots"] = json!(["/w/project", "/home/user"]);
        assert!(check_reported(&asked, Some(&json!("untrusted")), Some(&reply)).is_err());
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    fn named(targets: &[&str]) -> Vec<String> {
        targets.iter().map(|target| target.to_string()).collect()
    }

    /// What the policy rules say about a request, judged in the project `/w`. Only the engine
    /// decides requests (the adapter never does); this checks the rules it uses on the same names.
    fn rule_effect(policy: &Policy, request: &Request, named: &[String]) -> Option<Effect> {
        let project = ProjectRoot::new("/w", "/w");
        let action = request.action?;
        let targets: Vec<NamedPath> =
            named.iter().map(|text| named_target(&project, action, text)).collect();
        decide_permission(policy, &project, action, &targets)
    }

    #[test]
    fn a_chained_command_under_an_allow_rule_is_left_to_the_user() {
        let mut p = policy(Access::Project, yukioshi_agent_protocol::Network::Off);
        p.rules = vec![rule(Action::Command, "git *", Effect::Allow)];
        let plain = requests::command_approval("1", &json!({"command": "git status"}));
        assert_eq!(rule_effect(&p, &plain, &named(&["git status"])), Some(Effect::Allow));
        let chained = requests::command_approval(
            "2",
            &json!({"command": "/bin/bash -lc 'git status && rm -rf x'"}),
        );
        assert_eq!(rule_effect(&p, &chained, &named(&["git status && rm -rf x"])), None);
    }

    #[test]
    fn a_change_is_allowed_only_when_every_path_it_names_is_allowed() {
        let mut p = policy(Access::Project, yukioshi_agent_protocol::Network::Off);
        p.rules = vec![
            rule(Action::Edit, "/w/*", Effect::Allow),
            rule(Action::Edit, "*.env", Effect::Deny),
        ];
        let change = requests::file_change_approval(
            "3",
            &json!({}),
            &[PathBuf::from("/w/a"), PathBuf::from("/w/b.env")],
        );
        let paths =
            requests::named_paths(&json!({}), &[PathBuf::from("/w/a"), PathBuf::from("/w/b.env")]);
        assert_eq!(rule_effect(&p, &change, &paths), Some(Effect::Deny));
        let moved = requests::named_paths(
            &json!({}),
            &[PathBuf::from("/w/a"), PathBuf::from("/elsewhere/b")],
        );
        assert_eq!(rule_effect(&p, &change, &moved), None);
    }

    #[test]
    fn a_grant_of_a_folder_can_only_be_denied_by_a_rule() {
        let mut p = policy(Access::Project, yukioshi_agent_protocol::Network::Off);
        p.rules = vec![rule(Action::Edit, "*", Effect::Allow)];
        let params = json!({"grantRoot": "/w"});
        let grant = requests::file_change_approval("4", &params, &[PathBuf::from("/w/a")]);
        let paths = requests::named_paths(&params, &[PathBuf::from("/w/a")]);
        assert_eq!(rule_effect(&p, &grant, &paths), None);
    }
}
