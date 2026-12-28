//! Turns the agent's permission and question requests into the contract's `Request`, and decides
//! which of them the policy answers by itself.

use std::path::Path;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{
    Action, Answer, Decision, Request, RequestKind, RequestOption, absolute_in,
};

use crate::{files, wire::clip};

const TARGET_LIMIT: usize = 512;
const TITLE_LIMIT: usize = 200;
const LISTED_LIMIT: usize = 20;
const NO_ONE_TIME_ALLOW: &str = "The agent offers no one-time allow for this request, so it was \
refused. An allow the agent keeps would outlast this job, so it is never chosen.";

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
    /// The id of the tool call the request is about, which the agent reports as it completes.
    pub tool_call: Option<String>,
}

/// Reads a `session/request_permission` request. `id` is the request id the backend keeps.
pub fn ask_from_permission(id: String, params: &Value, cwd: &Path) -> Ask {
    let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
    let kind = tool_call.get("kind").and_then(Value::as_str).unwrap_or("other");
    let action = action_for_kind(kind);
    let title = text_or(tool_call.get("title"), "Permission requested", TITLE_LIMIT);
    let named = named_targets(tool_call, action, cwd);
    let target = request_target(&named);
    let detail = listed_names(&named, target.as_ref());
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
    let tool_call = tool_call.get("toolCallId").and_then(Value::as_str).map(str::to_string);
    Ask {
        request: Request {
            id,
            kind: RequestKind::Permission,
            title,
            detail,
            action: Some(action),
            target,
            targets: Some(named.clone()),
            options,
        },
        choices,
        tool_call,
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
        targets: None,
        options: Vec::new(),
    }
}

/// The reply the agent expects for an answer to a permission request.
pub fn permission_outcome(choices: &[Choice], answer: &Answer) -> Option<Value> {
    let option_id = choose(choices, answer)?;
    Some(json!({ "outcome": { "outcome": "selected", "optionId": option_id } }))
}

/// The reply to the answer that the engine or the user gave to a permission request. An allow
/// needs the agent's one-time option: without one, the request is refused, and the notice says why.
#[derive(Debug, Clone)]
pub struct Reply {
    pub outcome: Value,
    /// The answer as the agent received it: an allow without a one-time option becomes a deny.
    pub answer: Answer,
    pub notice: Option<&'static str>,
}

/// The reply for an answer, or `None` when the answer is not allow or deny.
pub fn reply_for(choices: &[Choice], answer: &Answer) -> Option<Reply> {
    let has_one_time_allow = choices.iter().any(|choice| choice.kind == "allow_once");
    let (answer, notice) = if answer.decision == Decision::Allow && !has_one_time_allow {
        (Answer { decision: Decision::Deny, ..answer.clone() }, Some(NO_ONE_TIME_ALLOW))
    } else {
        (answer.clone(), None)
    };
    let outcome = match answer.decision {
        Decision::Reply => return None,
        _ => permission_outcome(choices, &answer).unwrap_or_else(cancelled),
    };
    Some(Reply { outcome, answer, notice })
}

fn cancelled() -> Value {
    json!({ "outcome": { "outcome": "cancelled" } })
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

/// The option id that carries the answer, or `None` when the agent offered no such option. An allow
/// is always the one-time option: the engine keeps session approvals, not the agent.
fn choose(choices: &[Choice], answer: &Answer) -> Option<String> {
    let wanted: &[&str] = match answer.decision {
        Decision::Allow => &["allow_once"],
        Decision::Deny => &["reject_once", "reject_always"],
        Decision::Reply => return None,
    };
    wanted.iter().find_map(|kind| {
        choices.iter().find(|choice| choice.kind == *kind).map(|choice| choice.option_id.clone())
    })
}

/// Whether a path the agent names lies outside the working folder. The backend never reads such a
/// file for the agent, whatever the policy says. Every other read goes to the engine, which decides
/// it with the rules: a link is resolved first, so a deny rule sees the file it leads to.
pub fn leaves_folder(cwd: &Path, action: Action, named: &[String]) -> bool {
    let is_path = matches!(action, Action::Edit | Action::Read);
    is_path
        && named
            .iter()
            .filter(|name| !name.trim().is_empty())
            .any(|path| !files::inside(cwd, Path::new(path)))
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

/// Every path or command a request names. A file change lists its paths in `locations` unless the
/// raw input names one. A tool has no target of its own, so its title stands in for its name.
fn named_targets(tool_call: &Value, action: Action, cwd: &Path) -> Vec<String> {
    let names = named_in(tool_call, action, cwd);
    names.into_iter().filter(|name| !name.trim().is_empty()).collect()
}

fn named_in(tool_call: &Value, action: Action, cwd: &Path) -> Vec<String> {
    let input = tool_call.get("rawInput");
    let from_input =
        |keys: &[&str]| keys.iter().find_map(|key| input?.get(*key)?.as_str().map(str::to_string));
    let from_locations = || {
        tool_call
            .get("locations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|location| location.get("path")?.as_str().map(str::to_string))
            .collect::<Vec<String>>()
    };
    match action {
        // Antigravity names the command line `CommandLine` (its recorded `session/request_permission`).
        Action::Command => from_input(&["command", "cmd", "CommandLine"]).into_iter().collect(),
        Action::Network => from_input(&["url"]).into_iter().collect(),
        Action::Edit | Action::Read => {
            let mut paths: Vec<String> =
                from_input(&["filePath", "filepath", "path", "file_path"]).into_iter().collect();
            for location in from_locations() {
                let known = paths.iter().any(|path| same_place(cwd, path, &location));
                if !known {
                    paths.push(location);
                }
            }
            paths
        }
        Action::Tool => {
            tool_call.get("title").and_then(Value::as_str).map(str::to_string).into_iter().collect()
        }
    }
}

/// Whether two paths of one call name the same place, judged from the working folder. A move
/// names its source and its destination, which are different places.
fn same_place(cwd: &Path, first: &str, second: &str) -> bool {
    absolute_in(&cwd.to_string_lossy(), first) == absolute_in(&cwd.to_string_lossy(), second)
}

/// The target the user and the engine see. It is given only when it names the whole request: one
/// name, not blank, and short enough to show whole, since a clipped text could hide a chained
/// command from the rules.
pub fn request_target(named: &[String]) -> Option<String> {
    match named {
        [only] if !only.trim().is_empty() && only.len() <= TARGET_LIMIT => Some(only.clone()),
        _ => None,
    }
}

/// Every name a request without a target touches, for the user to see. A target that names the
/// request already shows it, so there is nothing to list then.
fn listed_names(named: &[String], target: Option<&String>) -> Option<String> {
    if target.is_some() || named.is_empty() {
        return None;
    }
    let shown = named.iter().take(LISTED_LIMIT).cloned().collect::<Vec<_>>();
    let left = named.len() - shown.len();
    let mut text = shown.join("\n");
    if left > 0 {
        text.push_str(&format!("\n... and {left} more not listed"));
    }
    Some(text)
}

fn text_or(value: Option<&Value>, fallback: &str, limit: usize) -> String {
    match value.and_then(Value::as_str) {
        Some(text) if !text.trim().is_empty() => clip(text, limit),
        _ => fallback.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::{
        Access, Effect, NamedPath, Policy, PolicyRule, ProjectRoot, Scope, decide_permission,
        named_target,
    };

    use super::*;

    /// The answer the policy gives an action on what it names, as the engine gives it: `Deny` when
    /// a file lies outside the folder, otherwise the shared rules decide.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Verdict {
        Allow,
        Deny,
        Ask,
    }

    fn verdict(
        policy: &Policy,
        project: &ProjectRoot,
        action: Action,
        named: &[String],
        cwd: &Path,
    ) -> Verdict {
        let named: Vec<String> =
            named.iter().filter(|name| !name.trim().is_empty()).cloned().collect();
        if leaves_folder(cwd, action, &named) {
            return Verdict::Deny;
        }
        let targets: Vec<NamedPath> =
            named.iter().map(|text| named_target(project, action, text)).collect();
        match decide_permission(policy, project, action, &targets) {
            Some(Effect::Deny) => Verdict::Deny,
            Some(_) => Verdict::Allow,
            None => Verdict::Ask,
        }
    }

    /// The project of a job that starts in `cwd`, built the way a job builds it. The text of a
    /// canonical Windows path has a `\\?\` prefix, which `ProjectRoot::new` would keep: the root
    /// then matches nothing, and an edit inside the folder is asked instead of allowed.
    fn root_at(cwd: &Path) -> ProjectRoot {
        yukioshi_agent_protocol::project_root(cwd)
    }

    fn policy(
        access: Access,
        network: yukioshi_agent_protocol::Network,
        rules: Vec<PolicyRule>,
    ) -> Policy {
        Policy { access, network, rules }
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    fn named(text: &str) -> Vec<String> {
        vec![text.to_string()]
    }

    #[test]
    fn a_chained_command_under_an_allow_rule_is_a_question_to_the_user() {
        let params = json!({
            "toolCall": { "title": "run", "kind": "execute",
                "rawInput": { "command": "git status && rm -rf x" } },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/"));
        let p = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "git *", Effect::Allow)],
        );
        assert_eq!(
            verdict(
                &p,
                &root_at(Path::new("/")),
                Action::Command,
                &ask.request.targets.clone().unwrap_or_default(),
                Path::new("/")
            ),
            Verdict::Ask
        );
        assert_eq!(ask.request.target.as_deref(), Some("git status && rm -rf x"));
    }

    #[test]
    fn a_move_names_its_source_and_its_destination() {
        let params = json!({
            "toolCall": { "title": "move", "kind": "move",
                "rawInput": { "filePath": "/w/a.txt" },
                "locations": [{ "path": "/w/a.txt" }, { "path": "/w/b.txt" }] },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/w"));
        assert_eq!(
            ask.request.targets.clone().unwrap_or_default(),
            vec!["/w/a.txt".to_string(), "/w/b.txt".to_string()]
        );
    }

    #[test]
    fn a_file_change_with_one_path_outside_the_folder_is_denied() {
        let dir = tempfile::tempdir().expect("tempdir");
        let params = json!({
            "toolCall": { "title": "write", "kind": "edit",
                "locations": [{ "path": "inside.txt" }, { "path": "/definitely/outside/file" }] },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/"));
        assert_eq!(ask.request.targets.clone().unwrap_or_default().len(), 2);
        assert!(ask.request.target.is_none());
        let p = policy(
            Access::Full,
            yukioshi_agent_protocol::Network::Full,
            vec![rule(Action::Edit, "*", Effect::Allow)],
        );
        assert_eq!(
            verdict(
                &p,
                &root_at(dir.path()),
                Action::Edit,
                &ask.request.targets.clone().unwrap_or_default(),
                dir.path()
            ),
            Verdict::Deny
        );
    }

    #[test]
    fn a_command_too_long_to_show_whole_has_no_target() {
        let long = format!("git status {}", "x".repeat(TARGET_LIMIT));
        let params = json!({
            "toolCall": { "title": "run", "kind": "execute", "rawInput": { "command": long } },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/"));
        assert!(ask.request.target.is_none());
        assert_eq!(ask.request.targets.clone().unwrap_or_default(), vec![long]);
    }

    #[test]
    fn read_only_access_denies_every_edit_without_asking() {
        let cwd = Path::new("/").join("project-root-does-not-matter");
        let p = policy(
            Access::ReadOnly,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Edit, "*", Effect::Allow)],
        );
        assert_eq!(verdict(&p, &root_at(&cwd), Action::Edit, &named("a.txt"), &cwd), Verdict::Deny);
    }

    #[test]
    fn rules_decide_before_the_default_and_network_is_off_by_default() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cwd = dir.path();
        let p = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![
                rule(Action::Command, "git *", Effect::Allow),
                rule(Action::Command, "rm *", Effect::Deny),
            ],
        );
        assert_eq!(
            verdict(&p, &root_at(cwd), Action::Command, &named("git status"), cwd),
            Verdict::Allow
        );
        assert_eq!(
            verdict(&p, &root_at(cwd), Action::Command, &named("rm -rf x"), cwd),
            Verdict::Deny
        );
        assert_eq!(verdict(&p, &root_at(cwd), Action::Command, &named("make"), cwd), Verdict::Ask);
        let network = named("https://example.com");
        assert_eq!(verdict(&p, &root_at(cwd), Action::Network, &network, cwd), Verdict::Deny);
    }

    #[test]
    fn edits_and_reads_outside_the_folder_are_denied() {
        let dir = tempfile::tempdir().expect("tempdir");
        // `files::inside` needs a canonical root; on Windows the temp folder is often a short
        // name (RUNNER~1) while the resolved paths are long names, so the test must pass the real one.
        let real = std::fs::canonicalize(dir.path()).expect("canonical folder");
        let cwd = real.as_path();
        let p = policy(
            Access::Full,
            yukioshi_agent_protocol::Network::Full,
            vec![rule(Action::Edit, "*", Effect::Allow)],
        );
        let outside = named("/definitely/outside/file");
        assert_eq!(verdict(&p, &root_at(cwd), Action::Edit, &outside, cwd), Verdict::Deny);
        assert_eq!(verdict(&p, &root_at(cwd), Action::Read, &outside, cwd), Verdict::Deny);
        assert_eq!(
            verdict(&p, &root_at(cwd), Action::Edit, &named("inside.txt"), cwd),
            Verdict::Allow
        );
        assert_eq!(
            verdict(&p, &root_at(cwd), Action::Read, &named("inside.txt"), cwd),
            Verdict::Allow
        );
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
        let ask = ask_from_permission("perm-1".into(), &params, Path::new("/work"));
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
        let ask = ask_from_permission("p".into(), &params, Path::new("/"));
        assert_eq!(ask.request.action, Some(Action::Command));
        assert_eq!(ask.request.target.as_deref(), Some("cargo test"));
    }

    #[test]
    fn a_name_that_is_blank_is_not_named_nor_targeted() {
        let params = json!({
            "toolCall": { "title": "", "kind": "execute", "rawInput": { "command": "" } },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/"));
        assert!(ask.request.targets.clone().unwrap_or_default().is_empty());
        assert_eq!(ask.request.target, None);
    }

    #[test]
    fn a_blank_name_is_never_allowed_by_a_wildcard() {
        let p = policy(
            Access::Project,
            yukioshi_agent_protocol::Network::Off,
            vec![rule(Action::Command, "*", Effect::Allow)],
        );
        let root = root_at(Path::new("/"));
        assert_eq!(verdict(&p, &root, Action::Command, &named(""), Path::new("/")), Verdict::Ask);
    }

    #[test]
    fn a_file_change_of_several_files_lists_them_in_the_detail() {
        let params = json!({
            "toolCall": { "title": "write", "kind": "edit",
                "locations": [{ "path": "/w/a.txt" }, { "path": "/w/b.txt" }] },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/w"));
        assert_eq!(ask.request.target, None);
        let detail = ask.request.detail.unwrap_or_default();
        assert!(detail.contains("/w/a.txt") && detail.contains("/w/b.txt"), "{detail}");
    }

    #[test]
    fn a_file_change_of_many_files_says_how_many_are_left_out() {
        let locations: Vec<Value> =
            (0..25).map(|i| json!({ "path": format!("/w/f{i}.txt") })).collect();
        let params = json!({
            "toolCall": { "title": "write", "kind": "edit", "locations": locations },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/w"));
        let detail = ask.request.detail.unwrap_or_default();
        assert!(detail.contains("/w/f0.txt") && detail.contains("5 more"), "{detail}");
    }

    #[test]
    fn an_allow_is_only_ever_the_one_time_option() {
        let choices = vec![
            Choice { option_id: "always".into(), kind: "allow_always".into() },
            Choice { option_id: "once".into(), kind: "allow_once".into() },
        ];
        let session =
            Answer { decision: Decision::Allow, scope: Scope::Session, option: None, text: None };
        assert_eq!(
            permission_outcome(&choices, &session),
            Some(json!({ "outcome": { "outcome": "selected", "optionId": "once" } }))
        );
        let only_always = &choices[..1];
        assert_eq!(permission_outcome(only_always, &session), None);
        assert_eq!(
            permission_outcome(only_always, &Answer { scope: Scope::Once, ..session }),
            None
        );
    }

    #[test]
    fn a_request_without_a_one_time_allow_is_refused_with_a_notice() {
        let choices = vec![
            Choice { option_id: "always".into(), kind: "allow_always".into() },
            Choice { option_id: "reject".into(), kind: "reject_once".into() },
        ];
        let allow =
            Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
        let reply = reply_for(&choices, &allow).expect("a reply");
        assert_eq!(reply.answer.decision, Decision::Deny);
        assert_eq!(
            reply.outcome,
            json!({ "outcome": { "outcome": "selected", "optionId": "reject" } })
        );
        assert!(reply.notice.is_some());
    }

    #[test]
    fn a_request_with_a_one_time_allow_gets_the_answer_as_given() {
        let choices = vec![Choice { option_id: "once".into(), kind: "allow_once".into() }];
        let allow =
            Answer { decision: Decision::Allow, scope: Scope::Once, option: None, text: None };
        let reply = reply_for(&choices, &allow).expect("a reply");
        assert_eq!(reply.answer.decision, Decision::Allow);
        assert_eq!(reply.notice, None);
    }

    /// A link inside the folder that leads outside it counts as outside: the place it leads to is
    /// checked, not the link.
    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_folder_to_a_file_outside_leaves_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let outside = tempfile::tempdir().expect("a folder");
        // The root is canonical, as a session makes it. On macOS the temporary folder is behind a link.
        let root = std::fs::canonicalize(folder.path()).expect("canonical folder");
        let target = outside.path().join("secret.txt");
        std::fs::write(&target, "x").expect("a file");
        let link = folder.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).expect("a link");
        let through_link = vec![link.to_string_lossy().into_owned()];
        assert!(leaves_folder(&root, Action::Read, &through_link));
        let inside = vec![folder.path().join("notes.txt").to_string_lossy().into_owned()];
        assert!(!leaves_folder(&root, Action::Read, &inside));
    }

    /// Every name of a change is listed, so that the engine can judge each one.
    #[test]
    fn a_change_of_several_files_lists_every_name_as_its_targets() {
        let params = json!({
            "toolCall": { "toolCallId": "e", "title": "edit", "kind": "edit",
                "locations": [{ "path": "/work/a.rs" }, { "path": "/work/b.env" }] },
            "options": []
        });
        let ask = ask_from_permission("p".into(), &params, Path::new("/work"));
        assert_eq!(
            ask.request.targets,
            Some(vec!["/work/a.rs".to_string(), "/work/b.env".to_string()])
        );
        assert_eq!(ask.request.target, None);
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
