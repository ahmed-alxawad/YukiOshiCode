//! Turns a job's `Policy` into Codex's own sandbox and approval settings, and matches permission
//! requests against the policy rules. Never looser than the policy asks for.

use std::path::Path;

use crate::route::SessionConfig;
use serde_json::{Value, json};
use yukioshi_agent_protocol::{
    Access, Effect, NamedPath, Policy, Request, decide_permission, named_target,
};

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

pub fn settings_for(policy: &Policy, cwd: &Path) -> CodexSettings {
    let project = || project_sandbox(cwd, policy.network);
    match policy.access {
        Access::ReadOnly => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "read-only",
            sandbox_policy: json!({"type": "readOnly", "networkAccess": policy.network}),
            notice: None,
        },
        Access::Project => CodexSettings {
            approval_policy: "untrusted",
            sandbox_mode: "workspace-write",
            sandbox_policy: project(),
            notice: None,
        },
        Access::Full if policy.network => CodexSettings {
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

fn project_sandbox(cwd: &Path, network: bool) -> Value {
    json!({
        "type": "workspaceWrite",
        "writableRoots": [cwd],
        "networkAccess": network,
        "excludeSlashTmp": true,
        "excludeTmpdirEnvVar": true,
    })
}

/// What the app-server reports back for a thread: the settings that really apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    ReadOnly,
    Project,
    Full,
}

/// Checks the settings that the app-server reports for a thread. Errors when they are looser than asked.
pub fn check_reported(
    asked: &CodexSettings,
    reported_approval: Option<&Value>,
    reported_sandbox: Option<&Value>,
) -> Result<(), String> {
    if let Some(approval) = reported_approval
        && approval_rank(approval) > approval_rank(&json!(asked.approval_policy))
    {
        return Err(format!("codex reports approval policy {approval}, looser than asked"));
    }
    if let Some(sandbox) = reported_sandbox
        && sandbox_rank(sandbox) > sandbox_rank(&asked.sandbox_policy)
    {
        return Err(format!("codex reports sandbox {sandbox}, looser than asked"));
    }
    Ok(())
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

fn sandbox_rank(value: &Value) -> Rank {
    match value.get("type").and_then(Value::as_str) {
        Some("readOnly") => Rank::ReadOnly,
        Some("workspaceWrite") => Rank::Project,
        // Anything else, such as dangerFullAccess or an external sandbox, counts as the loosest.
        _ => Rank::Full,
    }
}

/// The effect the policy gives a request. `named` holds every path or command the request names;
/// an empty list means the request names nothing, which only a deny rule can answer.
pub fn rule_effect(config: &SessionConfig, request: &Request, named: &[String]) -> Option<Effect> {
    let action = request.action?;
    let targets: Vec<NamedPath> =
        named.iter().map(|text| named_target(&config.project, action, text)).collect();
    decide_permission(&config.policy, &config.project, action, &targets)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::requests;
    use yukioshi_agent_protocol::{Action, PolicyRule, ProjectRoot};

    fn config_of(policy: &Policy) -> SessionConfig {
        let cwd = PathBuf::from("/w");
        SessionConfig {
            cwd: cwd.clone(),
            project: ProjectRoot::new("/w", "/w"),
            model: None,
            effort: None,
            output_schema: None,
            policy: policy.clone(),
            settings: settings_for(policy, &cwd),
        }
    }

    fn policy(access: Access, network: bool) -> Policy {
        Policy { access, network, rules: Vec::new() }
    }

    #[test]
    fn project_access_writes_only_in_the_folder_and_not_in_temp_folders() {
        let cwd = Path::new("/work/project");
        let settings = settings_for(&policy(Access::Project, false), cwd);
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
        let settings = settings_for(&policy(Access::ReadOnly, true), Path::new("/w"));
        assert_eq!(settings.sandbox_mode, "read-only");
        assert_eq!(settings.sandbox_policy, json!({"type": "readOnly", "networkAccess": true}));
    }

    #[test]
    fn full_access_with_network_is_the_only_danger_mode() {
        let settings = settings_for(&policy(Access::Full, true), Path::new("/w"));
        assert_eq!(settings.sandbox_policy, json!({"type": "dangerFullAccess"}));
        assert!(settings.notice.is_none());
    }

    #[test]
    fn full_access_without_network_is_narrowed_and_says_so() {
        let settings = settings_for(&policy(Access::Full, false), Path::new("/w"));
        assert_eq!(settings.sandbox_mode, "workspace-write");
        assert_eq!(settings.sandbox_policy["writableRoots"], json!(["/w"]));
        assert!(settings.notice.is_some());
    }

    #[test]
    fn reported_looser_settings_are_refused() {
        let asked = settings_for(&policy(Access::ReadOnly, false), Path::new("/w"));
        assert!(
            check_reported(&asked, Some(&json!("untrusted")), Some(&json!({"type": "readOnly"})))
                .is_ok()
        );
        assert!(check_reported(&asked, Some(&json!("never")), None).is_err());
        assert!(check_reported(&asked, None, Some(&json!({"type": "workspaceWrite"}))).is_err());
        assert!(check_reported(&asked, None, Some(&json!({"type": "dangerFullAccess"}))).is_err());
        assert!(check_reported(&asked, Some(&json!({"granular": {}})), None).is_err());
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    fn named(targets: &[&str]) -> Vec<String> {
        targets.iter().map(|target| target.to_string()).collect()
    }

    #[test]
    fn a_chained_command_under_an_allow_rule_is_left_to_the_user() {
        let mut p = policy(Access::Project, false);
        p.rules = vec![rule(Action::Command, "git *", Effect::Allow)];
        let plain = requests::command_approval("1", &json!({"command": "git status"}));
        assert_eq!(
            rule_effect(&config_of(&p), &plain, &named(&["git status"])),
            Some(Effect::Allow)
        );
        let chained = requests::command_approval(
            "2",
            &json!({"command": "/bin/bash -lc 'git status && rm -rf x'"}),
        );
        assert_eq!(
            rule_effect(&config_of(&p), &chained, &named(&["git status && rm -rf x"])),
            None
        );
    }

    #[test]
    fn a_change_is_allowed_only_when_every_path_it_names_is_allowed() {
        let mut p = policy(Access::Project, false);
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
        assert_eq!(rule_effect(&config_of(&p), &change, &paths), Some(Effect::Deny));
        let moved = requests::named_paths(
            &json!({}),
            &[PathBuf::from("/w/a"), PathBuf::from("/elsewhere/b")],
        );
        assert_eq!(rule_effect(&config_of(&p), &change, &moved), None);
    }

    #[test]
    fn a_grant_of_a_folder_can_only_be_denied_by_a_rule() {
        let mut p = policy(Access::Project, false);
        p.rules = vec![rule(Action::Edit, "*", Effect::Allow)];
        let params = json!({"grantRoot": "/w"});
        let grant = requests::file_change_approval("4", &params, &[PathBuf::from("/w/a")]);
        let paths = requests::named_paths(&params, &[PathBuf::from("/w/a")]);
        assert_eq!(rule_effect(&config_of(&p), &grant, &paths), None);
    }
}
