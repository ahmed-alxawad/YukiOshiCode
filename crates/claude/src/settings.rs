//! Turns the policy of a job into Claude Code's own permission and sandbox settings.
//!
//! Claude Code checks deny rules first, then ask rules, then allow rules, and the settings from
//! the user's own files are merged in. The categories in `ask` therefore make Claude Code ask
//! for every such call, so that an allow rule elsewhere cannot skip the backend's answer.
//! Allow rules for commands, files and hosts are never handed over: Claude Code judges their
//! wildcards differently, so the backend's check decides those calls.
//!
//! The user's own settings are still merged in, and their allow rules would widen a job beyond its
//! policy. Each of them is therefore turned into an ask rule, which Claude Code checks before any
//! allow rule.

use std::io;
use std::path::PathBuf;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{Access, Action, Effect, Policy, ProjectRoot};

/// Categories that always get a permission request, whatever the user's own settings allow. Read
/// covers reads and searches of files, which Claude Code would otherwise allow without asking.
const ASK_TOOLS: [&str; 5] = ["Bash", "Edit", "Read", "WebFetch", "WebSearch"];

pub(crate) fn settings_for(
    policy: &Policy,
    project: &ProjectRoot,
    user_allow: &[String],
) -> Result<Value, String> {
    let mut allow = Vec::new();
    let mut deny = Vec::new();
    let mut ask: Vec<String> = ASK_TOOLS.iter().map(|tool| tool.to_string()).collect();
    for rule in user_allow {
        if !ask.contains(rule) {
            ask.push(rule.clone());
        }
    }
    for rule in &policy.rules {
        let text = rule_text(rule.action, &rule.pattern, project)?;
        match (rule.effect, rule.action) {
            (Effect::Allow, Action::Tool) => allow.push(text),
            (Effect::Allow, _) | (Effect::Ask, _) => ask.push(text),
            (Effect::Deny, _) => deny.push(text),
        }
    }
    if policy.access == Access::ReadOnly {
        deny.push("Edit".to_string());
    }
    if !policy.network.permitted() {
        deny.push("WebFetch".to_string());
        deny.push("WebSearch".to_string());
    }
    Ok(json!({
        "permissions": {
            "allow": allow,
            "deny": deny,
            "ask": ask,
            "disableBypassPermissionsMode": "disable",
        },
        "sandbox": sandbox_for(policy),
    }))
}

/// The allow rules of the user's own Claude Code settings. A file that is missing has no rules;
/// one that cannot be read or parsed is refused, because its rules would be unknown.
pub(crate) fn read_user_allow_rules() -> Result<Vec<String>, String> {
    let Some(path) = user_settings_file() else { return Ok(Vec::new()) };
    match std::fs::read_to_string(&path) {
        Ok(text) => user_allow_rules(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!(
            "cannot read the Claude Code settings file ({error}); fix its access before a job starts"
        )),
    }
}

fn user_settings_file() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
        return Some(PathBuf::from(dir).join("settings.json"));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".claude").join("settings.json"))
}

pub(crate) fn user_allow_rules(text: &str) -> Result<Vec<String>, String> {
    let value: Value = serde_json::from_str(text).map_err(|error| {
        format!(
            "the Claude Code settings file is not valid JSON ({error}); fix or remove it before a job starts"
        )
    })?;
    let Some(rules) = value.pointer("/permissions/allow") else { return Ok(Vec::new()) };
    let rules = rules
        .as_array()
        .ok_or_else(|| "permissions.allow in the Claude Code settings is not a list".to_string())?;
    rules
        .iter()
        .map(|rule| {
            rule.as_str().map(str::to_string).ok_or_else(|| {
                "a permissions.allow entry in the Claude Code settings is not text".to_string()
            })
        })
        .collect()
}

fn sandbox_for(policy: &Policy) -> Value {
    if policy.access == Access::Full {
        return json!({ "enabled": false });
    }
    let mut sandbox = json!({
        "enabled": true,
        "failIfUnavailable": true,
        "autoAllowBashIfSandboxed": false,
        "allowUnsandboxedCommands": false,
    });
    if policy.access == Access::ReadOnly {
        sandbox["filesystem"] = json!({ "allowWrite": [] });
    }
    if !policy.network.permitted() {
        sandbox["network"] = json!({ "allowedDomains": [] });
    }
    sandbox
}

/// The text of one rule in Claude Code's own rule syntax, for example `Bash(npm test *)`.
fn rule_text(action: Action, pattern: &str, project: &ProjectRoot) -> Result<String, String> {
    if pattern.is_empty() {
        return Err("a policy rule has an empty pattern".to_string());
    }
    if pattern.contains(['(', ')']) {
        return Err(format!("policy pattern `{pattern}` may not contain parentheses"));
    }
    let tool = match action {
        Action::Command => "Bash",
        Action::Edit => "Edit",
        Action::Read => "Read",
        Action::Network => "WebFetch",
        Action::Tool => return Ok(pattern.to_string()),
    };
    if pattern == "*" {
        return Ok(tool.to_string());
    }
    match action {
        Action::Edit | Action::Read => Ok(format!("{tool}({})", anchored(project, pattern))),
        _ => Ok(format!("{tool}({pattern})")),
    }
}

/// Claude Code reads a path without a leading slash from the working folder, and a job in a
/// subfolder or a worktree has a different folder than its project root. The rule is anchored at
/// the root with `//`, which is an absolute path.
fn anchored(project: &ProjectRoot, pattern: &str) -> String {
    format!("/{}/{pattern}", project.root().trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yukioshi_agent_protocol::PolicyRule;

    fn project() -> ProjectRoot {
        ProjectRoot::new("/w/project", "/w/project")
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.to_string(), effect }
    }

    #[test]
    fn default_policy_asks_for_commands_and_writes() {
        let settings = settings_for(&Policy::default(), &project(), &[]).expect("valid");
        assert_eq!(
            settings["permissions"]["ask"],
            json!(["Bash", "Edit", "Read", "WebFetch", "WebSearch"])
        );
        assert_eq!(settings["permissions"]["allow"], json!([]));
        assert_eq!(settings["sandbox"]["enabled"], json!(true));
        assert_eq!(settings["sandbox"]["autoAllowBashIfSandboxed"], json!(false));
        assert_eq!(settings["sandbox"]["allowUnsandboxedCommands"], json!(false));
        assert!(settings["sandbox"].get("filesystem").is_none());
    }

    #[test]
    fn read_only_denies_edits_and_empties_the_write_list() {
        let policy = Policy { access: Access::ReadOnly, ..Policy::default() };
        let settings = settings_for(&policy, &project(), &[]).expect("valid");
        // The default network level keeps the web tools: the relay of the sandbox lets only the
        // service's hosts through.
        assert_eq!(settings["permissions"]["deny"], json!(["Edit"]));
        assert_eq!(settings["sandbox"]["filesystem"]["allowWrite"], json!([]));
        let off = Policy { network: yukioshi_agent_protocol::Network::Off, ..policy };
        let settings = settings_for(&off, &project(), &[]).expect("valid");
        assert_eq!(settings["permissions"]["deny"], json!(["Edit", "WebFetch", "WebSearch"]));
    }

    #[test]
    fn no_network_denies_web_tools_and_closes_domains() {
        let policy = Policy { network: yukioshi_agent_protocol::Network::Off, ..Policy::default() };
        let settings = settings_for(&policy, &project(), &[]).expect("valid");
        assert_eq!(settings["permissions"]["deny"], json!(["WebFetch", "WebSearch"]));
        assert_eq!(settings["sandbox"]["network"]["allowedDomains"], json!([]));
    }

    #[test]
    fn full_access_turns_the_sandbox_off_but_keeps_the_prompts() {
        let policy = Policy { access: Access::Full, ..Policy::default() };
        let settings = settings_for(&policy, &project(), &[]).expect("valid");
        assert_eq!(settings["sandbox"], json!({ "enabled": false }));
        assert_eq!(
            settings["permissions"]["ask"],
            json!(["Bash", "Edit", "Read", "WebFetch", "WebSearch"])
        );
    }

    #[test]
    fn rules_are_written_in_claude_code_syntax() {
        // The default policy has no network, so the web tools are denied in it.
        let policy = Policy {
            network: yukioshi_agent_protocol::Network::Full,
            rules: vec![
                rule(Action::Command, "npm test *", Effect::Allow),
                rule(Action::Edit, "src/*", Effect::Deny),
                rule(Action::Read, "*", Effect::Ask),
                rule(Action::Network, "domain:example.com", Effect::Allow),
                rule(Action::Tool, "mcp__docs__*", Effect::Allow),
            ],
            ..Policy::default()
        };
        let settings = settings_for(&policy, &project(), &[]).expect("valid");
        assert_eq!(settings["permissions"]["allow"], json!(["mcp__docs__*"]));
        assert_eq!(settings["permissions"]["deny"], json!(["Edit(//w/project/src/*)"]));
        assert_eq!(
            settings["permissions"]["ask"],
            json!([
                "Bash",
                "Edit",
                "Read",
                "WebFetch",
                "WebSearch",
                "Bash(npm test *)",
                "Read",
                "WebFetch(domain:example.com)"
            ])
        );
    }

    #[test]
    fn an_allow_for_a_command_is_never_handed_over_as_an_allow() {
        let policy = Policy {
            rules: vec![rule(Action::Command, "git *", Effect::Allow)],
            ..Policy::default()
        };
        let settings = settings_for(&policy, &project(), &[]).expect("valid");
        assert_eq!(settings["permissions"]["allow"], json!([]));
        assert!(
            settings["permissions"]["ask"]
                .as_array()
                .is_some_and(|ask| { ask.contains(&json!("Bash(git *)")) })
        );
    }

    #[test]
    fn a_path_rule_is_anchored_at_the_project_root_not_the_folder() {
        let policy = Policy {
            rules: vec![rule(Action::Edit, "secrets/*", Effect::Deny)],
            network: yukioshi_agent_protocol::Network::Full,
            ..Policy::default()
        };
        let project = ProjectRoot::new("/w/project", "/w/project/sub");
        let settings = settings_for(&policy, &project, &[]).expect("valid");
        assert_eq!(settings["permissions"]["deny"], json!(["Edit(//w/project/secrets/*)"]));
    }

    #[test]
    fn a_pattern_with_parentheses_is_refused() {
        let policy = Policy {
            rules: vec![rule(Action::Command, "echo (hi)", Effect::Allow)],
            ..Policy::default()
        };
        assert!(settings_for(&policy, &project(), &[]).is_err());
    }

    #[test]
    fn a_user_allow_rule_becomes_an_ask_rule_and_never_an_allow() {
        let policy =
            Policy { network: yukioshi_agent_protocol::Network::Full, ..Policy::default() };
        let user = vec!["mcp__docs__*".to_string(), "Agent".to_string()];
        let settings = settings_for(&policy, &project(), &user).expect("valid");
        assert_eq!(settings["permissions"]["allow"], json!([]));
        let ask = settings["permissions"]["ask"].as_array().expect("array");
        assert!(ask.contains(&json!("mcp__docs__*")));
        assert!(ask.contains(&json!("Agent")));
    }

    #[test]
    fn user_allow_rules_are_read_from_the_settings_text() {
        let text = r#"{"permissions":{"allow":["Agent","Bash(ls)"]}}"#;
        assert_eq!(user_allow_rules(text).expect("valid"), vec!["Agent", "Bash(ls)"]);
        assert_eq!(user_allow_rules("{}").expect("valid"), Vec::<String>::new());
    }

    #[test]
    fn an_unreadable_user_settings_file_is_refused() {
        assert!(user_allow_rules("{ not json").is_err());
    }

    #[test]
    fn an_empty_pattern_is_refused() {
        let policy =
            Policy { rules: vec![rule(Action::Command, "", Effect::Deny)], ..Policy::default() };
        assert!(settings_for(&policy, &project(), &[]).is_err());
    }
}
