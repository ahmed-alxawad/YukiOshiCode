//! Turns the agent's permission and question requests into the contract's `Request`, and decides
//! which of them the policy answers by itself.

use std::path::Path;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{
    Access, Action, Answer, Decision, Effect, Policy, Request, RequestKind, RequestOption, Scope,
};

use crate::{files, wire::clip};

const TARGET_LIMIT: usize = 512;
const TITLE_LIMIT: usize = 200;

/// One choice the agent offered with a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub option_id: String,
    pub kind: String,
}

/// A permission request, read from the agent's message.
#[derive(Debug, Clone)]
pub struct Ask {
    pub request: Request,
    pub choices: Vec<Choice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny,
    Ask,
}

/// Reads a `session/request_permission` request. `id` is the request id the backend keeps.
pub fn ask_from_permission(id: String, params: &Value) -> Ask {
    let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
    let kind = tool_call.get("kind").and_then(Value::as_str).unwrap_or("other");
    let action = action_for_kind(kind);
    let title = text_or(tool_call.get("title"), "Permission requested", TITLE_LIMIT);
    let target = target_of(tool_call, action);
    let choices: Vec<Choice> = params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(Choice {
                option_id: option.get("optionId")?.as_str()?.to_string(),
                kind: option.get("kind")?.as_str()?.to_string(),
            })
        })
        .collect();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|option| {
            Some(RequestOption {
                id: option.get("optionId")?.as_str()?.to_string(),
                label: option.get("name")?.as_str()?.to_string(),
            })
        })
        .collect();
    Ask {
        request: Request {
            id,
            kind: RequestKind::Permission,
            title,
            detail: None,
            action: Some(action),
            target,
            options,
        },
        choices,
    }
}

/// Reads an `elicitation/create` request, a question from the agent.
pub fn question_from_elicitation(id: String, params: &Value) -> Request {
    Request {
        id,
        kind: RequestKind::Question,
        title: text_or(params.get("message"), "The agent asks a question", TITLE_LIMIT),
        detail: None,
        action: None,
        target: None,
        options: Vec::new(),
    }
}

/// The reply the agent expects for an answer to a permission request.
pub fn permission_outcome(choices: &[Choice], answer: &Answer) -> Option<Value> {
    let option_id = choose(choices, answer)?;
    Some(json!({ "outcome": { "outcome": "selected", "optionId": option_id } }))
}

/// The reply the agent expects for an answer to a question.
pub fn elicitation_result(answer: &Answer) -> Value {
    match answer.decision {
        Decision::Deny => json!({ "action": "decline" }),
        Decision::Allow => json!({ "action": "accept", "content": {} }),
        Decision::Reply => match &answer.text {
            Some(text) => json!({ "action": "accept", "content": { "answer": text } }),
            None => json!({ "action": "accept", "content": {} }),
        },
    }
}

/// The option id that carries the answer, or `None` when the agent offered no such option.
fn choose(choices: &[Choice], answer: &Answer) -> Option<String> {
    let wanted: &[&str] = match (answer.decision, answer.scope) {
        (Decision::Allow, Scope::Session) => &["allow_always", "allow_once"],
        (Decision::Allow, Scope::Once) => &["allow_once", "allow_always"],
        (Decision::Deny, _) => &["reject_once", "reject_always"],
        (Decision::Reply, _) => return None,
    };
    wanted.iter().find_map(|kind| {
        choices.iter().find(|choice| choice.kind == *kind).map(|choice| choice.option_id.clone())
    })
}

/// The answer the policy gives on its own, for a rule that decides.
pub fn automatic_answer(verdict: Verdict) -> Option<Answer> {
    let decision = match verdict {
        Verdict::Allow => Decision::Allow,
        Verdict::Deny => Decision::Deny,
        Verdict::Ask => return None,
    };
    Some(Answer { decision, scope: Scope::Once, option: None, text: None })
}

/// Decides one action on one target against the policy. Access and the working folder are hard
/// limits. Then the first matching rule decides. Reads inside the folder are allowed, and
/// everything else waits for the user.
pub fn verdict(policy: &Policy, action: Action, target: &str, cwd: &Path) -> Verdict {
    let is_path = matches!(action, Action::Edit | Action::Read);
    let outside = is_path && !target.is_empty() && !files::inside(cwd, Path::new(target));
    if outside || (action == Action::Edit && policy.access == Access::ReadOnly) {
        return Verdict::Deny;
    }
    if action == Action::Network && !policy.network {
        return Verdict::Deny;
    }
    for rule in &policy.rules {
        if rule.action == action && wildcard(&rule.pattern, target) {
            return match rule.effect {
                Effect::Allow => Verdict::Allow,
                Effect::Deny => Verdict::Deny,
                Effect::Ask => Verdict::Ask,
            };
        }
    }
    if action == Action::Read {
        return Verdict::Allow;
    }
    Verdict::Ask
}

fn action_for_kind(kind: &str) -> Action {
    match kind {
        "execute" => Action::Command,
        "edit" | "delete" | "move" => Action::Edit,
        "read" | "search" => Action::Read,
        "fetch" => Action::Network,
        _ => Action::Tool,
    }
}

/// The path or command a request is about, for the policy and the user.
fn target_of(tool_call: &Value, action: Action) -> Option<String> {
    let input = tool_call.get("rawInput");
    let from_input =
        |keys: &[&str]| keys.iter().find_map(|key| input?.get(*key)?.as_str().map(str::to_string));
    let from_location = tool_call
        .get("locations")
        .and_then(Value::as_array)
        .and_then(|locations| locations.first())
        .and_then(|first| first.get("path"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let found = match action {
        Action::Command => from_input(&["command", "cmd"]),
        Action::Network => from_input(&["url"]),
        Action::Edit | Action::Read => {
            from_input(&["filePath", "filepath", "path", "file_path"]).or(from_location)
        }
        Action::Tool => None,
    };
    let fallback = tool_call.get("title").and_then(Value::as_str).map(str::to_string);
    found.or(fallback).map(|text| clip(&text, TARGET_LIMIT))
}

fn text_or(value: Option<&Value>, fallback: &str, limit: usize) -> String {
    match value.and_then(Value::as_str) {
        Some(text) if !text.trim().is_empty() => clip(text, limit),
        _ => fallback.to_string(),
    }
}

/// Matches `text` against `pattern`, where `*` stands for any text and everything else is literal.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((star_p, star_t)) = star {
            p = star_p + 1;
            t = star_t + 1;
            star = Some((star_p, star_t + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::PolicyRule;

    use super::*;

    fn policy(access: Access, network: bool, rules: Vec<PolicyRule>) -> Policy {
        Policy { access, network, rules }
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    #[test]
    fn wildcard_matches_like_a_glob_with_star_only() {
        assert!(wildcard("git *", "git status"));
        assert!(wildcard("*.rs", "src/main.rs"));
        assert!(wildcard("a*b*c", "axxbyyc"));
        assert!(!wildcard("git *", "gitk"));
        assert!(!wildcard("a?c", "abc"), "only * is a wildcard");
        assert!(wildcard("*", ""));
    }

    #[test]
    fn read_only_access_denies_every_edit_without_asking() {
        let cwd = Path::new("/").join("project-root-does-not-matter");
        let p = policy(Access::ReadOnly, false, vec![rule(Action::Edit, "*", Effect::Allow)]);
        assert_eq!(verdict(&p, Action::Edit, "a.txt", &cwd), Verdict::Deny);
    }

    #[test]
    fn rules_decide_before_the_default_and_network_is_off_by_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path();
        let p = policy(
            Access::Project,
            false,
            vec![
                rule(Action::Command, "git *", Effect::Allow),
                rule(Action::Command, "rm *", Effect::Deny),
            ],
        );
        assert_eq!(verdict(&p, Action::Command, "git status", cwd), Verdict::Allow);
        assert_eq!(verdict(&p, Action::Command, "rm -rf x", cwd), Verdict::Deny);
        assert_eq!(verdict(&p, Action::Command, "make", cwd), Verdict::Ask);
        assert_eq!(verdict(&p, Action::Network, "https://example.com", cwd), Verdict::Deny);
    }

    #[test]
    fn edits_and_reads_outside_the_folder_are_denied() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path();
        let p = policy(Access::Full, true, vec![rule(Action::Edit, "*", Effect::Allow)]);
        assert_eq!(verdict(&p, Action::Edit, "/definitely/outside/file", cwd), Verdict::Deny);
        assert_eq!(verdict(&p, Action::Read, "/definitely/outside/file", cwd), Verdict::Deny);
        assert_eq!(verdict(&p, Action::Edit, "inside.txt", cwd), Verdict::Allow);
        assert_eq!(verdict(&p, Action::Read, "inside.txt", cwd), Verdict::Allow);
    }

    #[test]
    fn reads_the_request_and_maps_its_kind_and_target() {
        let params = json!({
            "sessionId": "s",
            "toolCall": {
                "toolCallId": "t1",
                "title": "write",
                "kind": "edit",
                "locations": [{ "path": "/work/hello.txt" }],
                "rawInput": { "filePath": "hello.txt" }
            },
            "options": [
                { "optionId": "once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
            ]
        });
        let ask = ask_from_permission("perm-1".into(), &params);
        assert_eq!(ask.request.action, Some(Action::Edit));
        assert_eq!(ask.request.target.as_deref(), Some("hello.txt"));
        assert_eq!(ask.request.title, "write");
        assert_eq!(ask.request.options.len(), 2);
        assert_eq!(ask.choices[0].option_id, "once");
    }

    #[test]
    fn a_command_request_uses_the_command_as_target() {
        let params = json!({
            "toolCall": { "title": "run", "kind": "execute", "rawInput": { "command": "cargo test" } },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params);
        assert_eq!(ask.request.action, Some(Action::Command));
        assert_eq!(ask.request.target.as_deref(), Some("cargo test"));
    }

    #[test]
    fn an_answer_picks_the_option_of_the_matching_kind_only() {
        let choices = vec![
            Choice { option_id: "reject".into(), kind: "reject_once".into() },
            Choice { option_id: "once".into(), kind: "allow_once".into() },
        ];
        let allow =
            Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
        let deny = Answer { decision: Decision::Deny, ..allow.clone() };
        let reply = Answer { decision: Decision::Reply, ..allow.clone() };
        assert_eq!(
            permission_outcome(&choices, &allow),
            Some(json!({ "outcome": { "outcome": "selected", "optionId": "once" } }))
        );
        assert_eq!(
            permission_outcome(&choices, &deny),
            Some(json!({ "outcome": { "outcome": "selected", "optionId": "reject" } }))
        );
        assert_eq!(permission_outcome(&choices, &reply), None);
        assert_eq!(permission_outcome(&[], &allow), None);
    }
}
