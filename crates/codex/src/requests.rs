//! Permission requests of `codex app-server`: what they ask, and how the answer is sent back.

use std::path::PathBuf;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{Action, AgentError, Answer, Decision, Request, RequestKind};

/// Builds the request for a command approval. The target is the command itself, without a
/// `bash -lc '...'` wrapper, so that a rule such as `git *` matches what the user reads.
pub fn command_approval(id: &str, params: &Value) -> Request {
    if let Some(host) = params.pointer("/networkApprovalContext/host").and_then(Value::as_str) {
        return permission(
            id,
            Action::Network,
            Some(host.to_string()),
            format!("Network access to {host}"),
            reason_detail(params, host.to_string()),
        );
    }
    let command = params.get("command").and_then(Value::as_str).unwrap_or_default();
    let target = shell_inner(command).to_string();
    let detail = reason_detail(params, format!("{command}\nfolder: {}", folder(params)));
    permission(
        id,
        Action::Command,
        Some(target),
        format!("Run a command: {}", first_line(command)),
        detail,
    )
}

/// Builds the request for a file change approval. The approval carries no paths, so they come from
/// the `fileChange` item that started earlier. Only one named path is the target; several leave it
/// unknown, so that the policy cannot judge one of them by mistake.
pub fn file_change_approval(id: &str, params: &Value, files: &[PathBuf]) -> Request {
    let named = named_paths(params, files);
    let target = match named.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    };
    let listed: Vec<String> = files.iter().map(|path| path.display().to_string()).collect();
    let detail = reason_detail(params, format!("files:\n{}", listed.join("\n")));
    let mut request = permission(id, Action::Edit, target, "Change files".into(), detail);
    request.targets = Some(named);
    request
}

/// Every path a file change approval names, for the policy to judge. A grant of a whole folder
/// reaches past the listed files, so it names nothing and only a deny rule can answer it.
pub fn named_paths(params: &Value, files: &[PathBuf]) -> Vec<String> {
    if params.get("grantRoot").is_some_and(|root| root.is_string()) {
        return Vec::new();
    }
    files.iter().map(|path| path.display().to_string()).collect()
}

/// The paths of a `fileChange` item, from its `item/started` notification. A move names its
/// destination as well as its source.
pub fn file_change_paths(item: &Value) -> Vec<PathBuf> {
    let Some(changes) = item.get("changes").and_then(Value::as_array) else {
        return Vec::new();
    };
    changes
        .iter()
        .flat_map(|change| {
            let source = change.get("path").and_then(Value::as_str);
            let destination = change.pointer("/kind/move_path").and_then(Value::as_str);
            source.into_iter().chain(destination).map(PathBuf::from)
        })
        .collect()
}

fn permission(
    id: &str,
    action: Action,
    target: Option<String>,
    title: String,
    detail: String,
) -> Request {
    Request {
        id: id.to_string(),
        kind: RequestKind::Permission,
        title,
        detail: Some(detail),
        action: Some(action),
        target: target.filter(|target| !target.trim().is_empty()),
        targets: None,
        options: Vec::new(),
    }
}

/// The JSON-RPC result that answers a permission request. An allow is always a one-time accept:
/// Codex must not keep it, and the engine keeps the session approvals itself.
pub fn decision_result(answer: &Answer) -> Result<Value, AgentError> {
    let decision = match answer.decision {
        Decision::Allow => "accept",
        Decision::Deny => "decline",
        Decision::Reply => {
            return Err(AgentError::Unsupported("replies to permission requests"));
        }
    };
    Ok(json!({"decision": decision}))
}

/// Removes one exact shell wrapper such as `/bin/bash -lc '...'`. Anything else is returned unchanged.
pub fn shell_inner(command: &str) -> &str {
    for flag in [" -lc '", " -c '"] {
        let Some(at) = command.find(flag) else {
            continue;
        };
        let shell = &command[..at];
        let rest = &command[at + flag.len()..];
        if !shell.contains(' ')
            && !shell.is_empty()
            && let Some(inner) = rest.strip_suffix('\'')
        {
            return inner;
        }
    }
    command
}

fn folder(params: &Value) -> &str {
    params.get("cwd").and_then(Value::as_str).unwrap_or("(unknown)")
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn reason_detail(params: &Value, body: String) -> String {
    match params.get("reason").and_then(Value::as_str) {
        Some(reason) => format!("{body}\nreason: {reason}"),
        None => body,
    }
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::Scope;

    use super::*;

    #[test]
    fn exact_shell_wrapper_is_removed_and_nothing_else() {
        assert_eq!(shell_inner("/bin/bash -lc 'touch a.txt'"), "touch a.txt");
        assert_eq!(shell_inner("/bin/bash -lc 'echo \"it's\" > x'"), "echo \"it's\" > x");
        assert_eq!(shell_inner("touch a.txt"), "touch a.txt");
        assert_eq!(shell_inner("my shell -lc 'x'"), "my shell -lc 'x'");
        assert_eq!(shell_inner("/bin/bash -lc 'unclosed"), "/bin/bash -lc 'unclosed");
    }

    #[test]
    fn an_empty_command_names_no_target() {
        let p = command_approval("1", &json!({ "command": "" }));
        assert_eq!(p.target, None);
    }

    #[test]
    fn command_approval_targets_the_inner_command_and_network_uses_the_host() {
        let params = json!({"command": "/bin/bash -lc 'git status'", "cwd": "/w"});
        let p = command_approval("1-0", &params);
        assert_eq!(p.action, Some(Action::Command));
        assert_eq!(p.target.as_deref(), Some("git status"));
        let net = json!({"command": "curl x", "networkApprovalContext": {"host": "example.com", "protocol": "https"}});
        let n = command_approval("1-1", &net);
        assert_eq!(n.action, Some(Action::Network));
        assert_eq!(n.target.as_deref(), Some("example.com"));
    }

    #[test]
    fn a_move_names_its_destination_and_a_grant_names_nothing() {
        let item = json!({"changes": [
            {"path": "/w/a", "kind": {"type": "update", "move_path": "/w/b"}},
            {"path": "/w/c", "kind": {"type": "add"}},
        ]});
        assert_eq!(
            file_change_paths(&item),
            vec![PathBuf::from("/w/a"), PathBuf::from("/w/b"), PathBuf::from("/w/c")]
        );
        let grant = json!({"grantRoot": "/w"});
        assert!(named_paths(&grant, &[PathBuf::from("/w/a")]).is_empty());
        let one = file_change_approval("1-4", &grant, &[PathBuf::from("/w/a")]);
        assert!(one.target.is_none());
    }

    #[test]
    fn several_files_leave_the_target_unknown() {
        let params = json!({});
        let one = file_change_approval("1-2", &params, &[PathBuf::from("/w/a")]);
        assert_eq!(one.target.as_deref(), Some("/w/a"));
        let two =
            file_change_approval("1-3", &params, &[PathBuf::from("/w/a"), PathBuf::from("/w/b")]);
        assert!(two.target.is_none());
        assert!(two.detail.unwrap_or_default().contains("/w/b"));
    }

    #[test]
    fn answers_become_decisions_and_replies_are_refused() {
        let allow =
            Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
        assert_eq!(decision_result(&allow).ok(), Some(json!({"decision": "accept"})));
        let session =
            Answer { decision: Decision::Allow, scope: Scope::Session, option: None, text: None };
        assert_eq!(decision_result(&session).ok(), Some(json!({"decision": "accept"})));
        let deny =
            Answer { decision: Decision::Deny, scope: Scope::Once, option: None, text: None };
        assert_eq!(decision_result(&deny).ok(), Some(json!({"decision": "decline"})));
        let reply = Answer {
            decision: Decision::Reply,
            scope: Scope::Once,
            option: None,
            text: Some("x".into()),
        };
        assert!(decision_result(&reply).is_err());
    }
}
