//! Turns a job's `Policy` into Codex's own sandbox and approval settings, and matches permission
//! requests against the policy rules. Never looser than the policy asks for.

use std::path::Path;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{Access, Action, Effect, Policy};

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

/// The first rule that matches decides. Without a match the answer belongs to the user.
///
/// A rule with `*` in it matches the empty target too, so that `Allow` rules cannot approve a change
/// whose files are unknown: only `Deny` rules apply then.
pub fn rule_effect(policy: &Policy, action: Action, target: Option<&str>) -> Option<Effect> {
    policy.rules.iter().find_map(|rule| {
        if rule.action != action {
            return None;
        }
        match target {
            Some(text) if matches_pattern(&rule.pattern, text) => Some(rule.effect),
            None if rule.effect == Effect::Deny && matches_pattern(&rule.pattern, "") => {
                Some(Effect::Deny)
            }
            _ => None,
        }
    })
}

/// `*` stands for any text, everything else is literal.
pub fn matches_pattern(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if parts.len() == 1 {
        return pattern == text;
    }
    let Some(rest) = text.strip_prefix(first) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(last) else {
        return false;
    };
    let mut remaining = rest;
    for middle in &parts[1..parts.len() - 1] {
        match remaining.find(middle) {
            Some(at) => remaining = &remaining[at + middle.len()..],
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use yukioshi_agent_protocol::PolicyRule;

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

    #[test]
    fn patterns_match_like_the_policy_describes() {
        assert!(matches_pattern("git *", "git status"));
        assert!(matches_pattern("*.rs", "src/main.rs"));
        assert!(matches_pattern("a*c*e", "abcde"));
        assert!(!matches_pattern("git *", "gitk"));
        assert!(!matches_pattern("rm", "rm -rf"));
        assert!(matches_pattern("*", ""));
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    #[test]
    fn first_matching_rule_decides_and_unknown_targets_cannot_be_allowed() {
        let mut p = policy(Access::Project, false);
        p.rules = vec![
            rule(Action::Command, "rm *", Effect::Deny),
            rule(Action::Command, "*", Effect::Allow),
            rule(Action::Edit, "*", Effect::Allow),
            rule(Action::Edit, "*.env", Effect::Deny),
        ];
        assert_eq!(rule_effect(&p, Action::Command, Some("rm -rf x")), Some(Effect::Deny));
        assert_eq!(rule_effect(&p, Action::Command, Some("ls")), Some(Effect::Allow));
        assert_eq!(rule_effect(&p, Action::Edit, None), None);
        assert_eq!(rule_effect(&p, Action::Read, Some("x")), None);
    }
}
