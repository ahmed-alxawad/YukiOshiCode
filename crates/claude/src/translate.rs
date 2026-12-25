//! Turns one line of Claude Code's output into events, and into the answers it is waiting for.
//! Message shapes are recorded in analysis/agent-protocols.md, section 2.13.

use std::path::PathBuf;

use serde_json::{Value, json};
use yukioshi_agent_protocol::{
    Action, AdapterEvent, Answer, ChangeKind, Decision, Effect, EventBody, FileChange, Level,
    NamedPath, Outcome, Policy, ProjectRoot, Request, RequestKind, RequestOption, Scope, Tokens,
    ToolCall, ToolStatus, TurnEnd, decide_permission, named_target,
};

use crate::state::{OpenRequest, State, ToolUse};
use crate::usage::{parse_rfc3339_millis, unified_usage};

/// Longest tool output kept in one event. The store keeps the events, so this bounds them.
const MAX_OUTPUT: usize = 64 * 1024;

static NULL: Value = Value::Null;

#[derive(Default)]
pub(crate) struct Translation {
    pub(crate) events: Vec<AdapterEvent>,
    /// Lines to write back to Claude Code, for example answers that the policy decided.
    pub(crate) replies: Vec<Value>,
}

impl Translation {
    fn event(&mut self, parent: Option<String>, body: EventBody) {
        self.events.push(AdapterEvent { parent_tool: parent, body });
    }

    fn notice(&mut self, level: Level, text: impl Into<String>) {
        self.event(None, EventBody::Notice { level, text: text.into() });
    }
}

pub(crate) fn notice_translation(level: Level, text: impl Into<String>) -> Translation {
    let mut out = Translation::default();
    out.notice(level, text);
    out
}

pub(crate) fn notice_event(level: Level, text: impl Into<String>) -> AdapterEvent {
    AdapterEvent::from(EventBody::Notice { level, text: text.into() })
}

pub(crate) fn translate_line(
    line: &str,
    state: &mut State,
    policy: &Policy,
    project: &ProjectRoot,
) -> Translation {
    match serde_json::from_str::<Value>(line) {
        Ok(message @ Value::Object(_)) => translate_message(&message, state, policy, project),
        _ => {
            let mut out = Translation::default();
            out.notice(
                Level::Warning,
                format!("claude printed a line that is not a message: {}", preview(line)),
            );
            out
        }
    }
}

fn translate_message(
    message: &Value,
    state: &mut State,
    policy: &Policy,
    project: &ProjectRoot,
) -> Translation {
    let mut out = Translation::default();
    match text(message, "type") {
        Some("system") => system(message, state, &mut out),
        Some("assistant") => assistant(message, state, &mut out),
        Some("user") => user(message, state, &mut out),
        Some("stream_event") => stream_event(message, &mut out),
        Some("result") => result(message, state, &mut out),
        Some("control_request") => control_request(message, state, policy, project, &mut out),
        Some("control_response") => control_response(message, state, &mut out),
        Some("control_cancel_request") => cancel_request(message, state, &mut out),
        Some("rate_limit_event") => rate_limit(message, state, &mut out),
        Some("keep_alive") => {}
        Some(other) => out.notice(
            Level::Info,
            format!("claude sent a message of a kind YukiOshi does not know: {other}"),
        ),
        None => out.notice(Level::Info, "claude sent a message without a kind"),
    }
    out
}

fn system(message: &Value, state: &mut State, out: &mut Translation) {
    match text(message, "subtype") {
        Some("init") => init(message, state, out),
        Some("status") => match text(message, "status") {
            Some("requesting") | None => {}
            Some(status) => out.notice(Level::Info, format!("status: {status}")),
        },
        Some("task_notification") => out.notice(Level::Info, task_text(message)),
        Some("api_retry") => out.notice(Level::Warning, retry_text(message)),
        Some("task_started" | "task_updated" | "background_tasks_changed" | "thinking_tokens") => {}
        Some(other) => out.notice(
            Level::Info,
            format!("claude sent a system message of a kind YukiOshi does not know: {other}"),
        ),
        None => out.notice(Level::Info, "claude sent a system message without a kind"),
    }
}

/// Every turn starts with an `init`, also a turn that a finished subagent starts.
fn init(message: &Value, state: &mut State, out: &mut Translation) {
    let session_id = text(message, "session_id").map(str::to_string);
    state.turn_open = true;
    state.native_session_id = session_id.clone();
    if state.started {
        return;
    }
    state.started = true;
    out.event(
        None,
        EventBody::Started {
            native_session_id: session_id,
            model: text(message, "model").map(str::to_string),
        },
    );
}

fn task_text(message: &Value) -> String {
    let status = text(message, "status").unwrap_or("finished");
    let summary = text(message, "summary").unwrap_or("");
    format!("background task {status}: {summary}")
}

fn retry_text(message: &Value) -> String {
    let attempt = number(message, "attempt");
    let max = number(message, "max_retries");
    let error = text(message, "error").unwrap_or("unknown error");
    format!("retrying the model request ({attempt} of {max}): {error}")
}

fn assistant(message: &Value, state: &mut State, out: &mut Translation) {
    let parent = parent_of(message);
    if let Some(error) = text(message, "error") {
        out.notice(Level::Error, format!("the model reported an error: {error}"));
    }
    for block in content_blocks(child(message, "message")) {
        match text(block, "type") {
            Some("text") => match text(block, "text") {
                Some(body) if !body.is_empty() => {
                    out.event(parent.clone(), EventBody::Message { text: body.to_string() });
                }
                _ => {}
            },
            Some("tool_use") => tool_use(block, parent.clone(), state, out),
            Some("thinking" | "redacted_thinking") => {}
            other => out.notice(
                Level::Info,
                format!(
                    "claude sent a content block of a kind YukiOshi does not know: {}",
                    other.unwrap_or("unknown")
                ),
            ),
        }
    }
}

fn tool_use(block: &Value, parent: Option<String>, state: &mut State, out: &mut Translation) {
    let name = text(block, "name").unwrap_or("unknown");
    // Its arguments are the final answer, and the result carries them. Nothing to show.
    if name == "StructuredOutput" {
        return;
    }
    let id = text(block, "id").unwrap_or_default().to_string();
    let input = child(block, "input").clone();
    let path = edit_path(name, &input);
    state.tools.insert(id.clone(), ToolUse { name: name.to_string(), path, denied: false });
    out.event(
        parent,
        EventBody::Tool(ToolCall {
            id,
            name: name.to_string(),
            title: None,
            status: ToolStatus::Running,
            input: Some(input),
            output: None,
        }),
    );
}

fn user(message: &Value, state: &mut State, out: &mut Translation) {
    if child(message, "isSynthetic").as_bool() == Some(true) {
        return;
    }
    let parent = parent_of(message);
    let content = child(child(message, "message"), "content");
    if let Some(body) = content.as_str() {
        if !body.is_empty() {
            out.notice(Level::Info, body);
        }
        return;
    }
    for block in content_blocks(child(message, "message")) {
        match text(block, "type") {
            Some("tool_result") => tool_result(block, parent.clone(), state, out),
            Some("text") => match text(block, "text") {
                Some(body) if !body.is_empty() => out.notice(Level::Info, body),
                _ => {}
            },
            _ => out.notice(Level::Info, "claude sent a user message block YukiOshi does not know"),
        }
    }
}

fn tool_result(block: &Value, parent: Option<String>, state: &mut State, out: &mut Translation) {
    let id = text(block, "tool_use_id").unwrap_or_default().to_string();
    let (name, path, denied) = match state.tools.remove(&id) {
        Some(tool) => (tool.name, tool.path, tool.denied),
        None => ("unknown".to_string(), None, false),
    };
    let is_error = child(block, "is_error").as_bool() == Some(true);
    let status = match (is_error, denied) {
        (false, _) => ToolStatus::Done,
        (true, true) => ToolStatus::Denied,
        (true, false) => ToolStatus::Failed,
    };
    let output = tool_output(child(block, "content"));
    out.event(
        parent.clone(),
        EventBody::Tool(ToolCall {
            id,
            name,
            title: None,
            status,
            input: None,
            output: Some(output),
        }),
    );
    if let (ToolStatus::Done, Some(path)) = (status, path) {
        out.event(parent, EventBody::FileChange(FileChange { path, kind: ChangeKind::Changed }));
    }
}

fn stream_event(message: &Value, out: &mut Translation) {
    let event = child(message, "event");
    if text(event, "type") != Some("content_block_delta") {
        return;
    }
    let delta = child(event, "delta");
    let parent = parent_of(message);
    match text(delta, "type") {
        Some("text_delta") => {
            let body = text(delta, "text").unwrap_or_default().to_string();
            out.event(parent, EventBody::Text { delta: body });
        }
        Some("thinking_delta") => {
            let body = text(delta, "thinking").unwrap_or_default().to_string();
            out.event(parent, EventBody::Thinking { delta: body });
        }
        _ => {}
    }
}

fn result(message: &Value, state: &mut State, out: &mut Translation) {
    if let Some(turn) = turn_usage(message) {
        state.usage = state.usage + turn;
        out.event(None, EventBody::Tokens(state.usage));
    }
    let subtype = text(message, "subtype").unwrap_or("unknown");
    let is_error = child(message, "is_error").as_bool() == Some(true);
    let (outcome, error, resets_at) = if matches!(
        text(message, "terminal_reason"),
        Some("aborted_streaming" | "aborted_tools")
    ) {
        (Outcome::Interrupted, None, None)
    } else if subtype == "success" && !is_error {
        (Outcome::Done, None, None)
    } else if child(message, "api_error_status").as_u64() == Some(429) {
        (Outcome::Limit, Some(result_error(message)), state.limit_reset)
    } else {
        (Outcome::Failed, Some(result_error(message)), None)
    };
    let structured = child(message, "structured_output").clone();
    state.turn_open = false;
    out.event(
        None,
        EventBody::TurnEnd(TurnEnd {
            outcome,
            structured: (!structured.is_null()).then_some(structured),
            error,
            resets_at,
        }),
    );
}

fn result_error(message: &Value) -> String {
    let errors: Vec<&str> = child(message, "errors")
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !errors.is_empty() {
        return errors.join("; ");
    }
    match text(message, "result") {
        Some(result) if !result.is_empty() => result.to_string(),
        _ => text(message, "subtype").unwrap_or("the turn failed").to_string(),
    }
}

fn control_request(
    message: &Value,
    state: &mut State,
    policy: &Policy,
    project: &ProjectRoot,
    out: &mut Translation,
) {
    let id = text(message, "request_id").unwrap_or_default();
    let request = child(message, "request");
    match text(request, "subtype") {
        Some("can_use_tool") => can_use_tool(id, request, state, policy, project, out),
        other => {
            let subtype = other.unwrap_or("unknown");
            out.notice(
                Level::Warning,
                format!("claude asked for `{subtype}`, which YukiOshi does not support"),
            );
            out.replies.push(control_error(id, "not supported by YukiOshi"));
        }
    }
}

/// What the turn of a result used. `model_usage_since_last_result` gives it per model, with its cost,
/// and includes subagents and turns that were cut short. Its `total_cost_usd` counts the whole
/// process, so it is not used. Versions without the per-turn list give the usage alone, no cost.
fn turn_usage(message: &Value) -> Option<Tokens> {
    if let Some(models) = child(message, "model_usage_since_last_result").as_object() {
        return Some(models.values().fold(Tokens::default(), |sum, model| {
            let cost = model.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0);
            sum + Tokens {
                input: number(model, "inputTokens"),
                output: number(model, "outputTokens"),
                cache_read: number(model, "cacheReadInputTokens"),
                cache_write: number(model, "cacheCreationInputTokens"),
                cost_usd: Some(cost),
            }
        }));
    }
    let usage = child(message, "usage");
    usage.is_object().then(|| Tokens {
        input: number(usage, "input_tokens"),
        output: number(usage, "output_tokens"),
        cache_read: number(usage, "cache_read_input_tokens"),
        cache_write: number(usage, "cache_creation_input_tokens"),
        cost_usd: None,
    })
}

fn can_use_tool(
    id: &str,
    request: &Value,
    state: &mut State,
    policy: &Policy,
    project: &ProjectRoot,
    out: &mut Translation,
) {
    let tool = text(request, "tool_name").unwrap_or("unknown");
    let input = child(request, "input").clone();
    if tool == "AskUserQuestion" {
        return ask_question(id, input, state, out);
    }
    let tool_use_id = text(request, "tool_use_id").unwrap_or_default().to_string();
    let (action, target) = classify(tool, &input);
    let detail = ["description", "decision_reason", "blocked_path"]
        .iter()
        .find_map(|key| text(request, key))
        .map(str::to_string);
    out.event(
        None,
        EventBody::Request(Request {
            id: id.to_string(),
            kind: RequestKind::Permission,
            title: title_for(action, tool),
            detail,
            action: Some(action),
            target: (!target.is_empty()).then(|| target.clone()),
            options: Vec::new(),
        }),
    );
    let named = named_targets(project, action, &target);
    match decide_permission(policy, project, action, &named) {
        Some(effect @ (Effect::Allow | Effect::Deny)) => {
            let decision = if effect == Effect::Allow { Decision::Allow } else { Decision::Deny };
            if decision == Decision::Deny {
                mark_denied(state, &tool_use_id);
            }
            out.replies.push(permission_reply(
                id,
                decision,
                &input,
                Some("Denied by the backend policy"),
            ));
            let answer = Answer { decision, scope: Scope::Once, option: None, text: None };
            out.event(None, EventBody::RequestClosed { id: id.to_string(), answer: Some(answer) });
        }
        _ => {
            state.open.insert(id.to_string(), OpenRequest::Permission { tool_use_id, input });
        }
    }
}

/// The target a request names, located in the project, or none when it names nothing.
fn named_targets(project: &ProjectRoot, action: Action, target: &str) -> Vec<NamedPath> {
    if target.is_empty() { Vec::new() } else { vec![named_target(project, action, target)] }
}

fn ask_question(id: &str, input: Value, state: &mut State, out: &mut Translation) {
    let questions = child(&input, "questions").as_array().cloned().unwrap_or_default();
    let [question] = questions.as_slice() else {
        out.notice(
            Level::Warning,
            format!(
                "claude asked {} questions at once; YukiOshi asks one at a time",
                questions.len()
            ),
        );
        let message = "YukiOshi shows one question at a time. Ask them one by one.";
        out.replies.push(permission_reply(id, Decision::Deny, &input, Some(message)));
        return;
    };
    let question_text = text(question, "question").unwrap_or_default().to_string();
    let options = child(question, "options")
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|option| text(option, "label"))
                .map(|label| RequestOption { id: label.to_string(), label: label.to_string() })
                .collect()
        })
        .unwrap_or_default();
    out.event(
        None,
        EventBody::Request(Request {
            id: id.to_string(),
            kind: RequestKind::Question,
            title: text(question, "header").unwrap_or("Question").to_string(),
            detail: Some(question_text.clone()),
            action: None,
            target: None,
            options,
        }),
    );
    state.open.insert(id.to_string(), OpenRequest::Question { question: question_text, input });
}

fn control_response(message: &Value, state: &mut State, out: &mut Translation) {
    let response = child(message, "response");
    let id = text(response, "request_id").unwrap_or_default();
    let outcome = if text(response, "subtype") == Some("error") {
        Err(text(response, "error").unwrap_or("unknown error").to_string())
    } else {
        Ok(child(response, "response").clone())
    };
    match state.waiters.remove(id) {
        // The caller may have stopped waiting after a timeout. Then nobody needs the answer.
        Some(waiter) => {
            let _ = waiter.send(outcome);
        }
        None => {
            out.notice(Level::Warning, format!("claude answered a request that is not open: {id}"))
        }
    }
}

fn cancel_request(message: &Value, state: &mut State, out: &mut Translation) {
    let id = text(message, "request_id").unwrap_or_default();
    if state.open.remove(id).is_some() {
        out.event(None, EventBody::RequestClosed { id: id.to_string(), answer: None });
    }
}

fn rate_limit(message: &Value, state: &mut State, out: &mut Translation) {
    let info = child(message, "rate_limit_info");
    let fetched = text(message, "written_at").and_then(parse_rfc3339_millis).unwrap_or(0);
    if let Some(report) = unified_usage(info, fetched) {
        out.event(None, EventBody::Usage(report));
    }
    let status = text(info, "status").unwrap_or("unknown");
    // Only a rejected plan limit has a reset time for the next failed turn to report. Any other
    // report replaces an earlier one, so that an old reset time is never reused.
    state.limit_reset = match (status, child(info, "resetsAt").as_u64()) {
        ("rejected", Some(seconds)) => Some(seconds.saturating_mul(1000)),
        _ => None,
    };
    if status == "allowed" {
        return;
    }
    let window = text(info, "rateLimitType").unwrap_or("plan");
    out.notice(Level::Warning, format!("usage limit {status} for the {window} window"));
}

/// Answers a `control_request` that Claude Code sent, with a `control_response`.
pub(crate) fn control_success(id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": id, "response": response },
    })
}

pub(crate) fn control_error(id: &str, error: &str) -> Value {
    json!({
        "type": "control_response",
        "response": { "subtype": "error", "request_id": id, "error": error },
    })
}

/// The reply to a permission request: allow with the input as it was, or deny with a message.
pub(crate) fn permission_reply(
    id: &str,
    decision: Decision,
    input: &Value,
    message: Option<&str>,
) -> Value {
    let body = match decision {
        Decision::Allow => json!({ "behavior": "allow", "updatedInput": input }),
        Decision::Deny | Decision::Reply => json!({
            "behavior": "deny",
            "message": message.unwrap_or("The user declined this request."),
        }),
    };
    control_success(id, body)
}

/// The kind of action a tool call performs, and what the policy rules are matched against.
pub(crate) fn classify(tool: &str, input: &Value) -> (Action, String) {
    let field = |key: &str| text(input, key).unwrap_or_default().to_string();
    match tool {
        "Bash" => (Action::Command, field("command")),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            (Action::Edit, path_field(input).unwrap_or_default())
        }
        "Read" | "Glob" => {
            let target = path_field(input).or_else(|| text(input, "pattern").map(str::to_string));
            (Action::Read, target.unwrap_or_default())
        }
        // The pattern of a search is a regular expression, not a place. The search is judged by
        // the folder it reads, which is the working folder when no path is given.
        "Grep" => (Action::Read, path_field(input).unwrap_or_else(|| ".".to_string())),
        "WebFetch" => (Action::Network, field("url")),
        "WebSearch" => (Action::Network, field("query")),
        other => (Action::Tool, other.to_string()),
    }
}

fn title_for(action: Action, tool: &str) -> String {
    match action {
        Action::Command => "Run a command".to_string(),
        Action::Edit => "Change a file".to_string(),
        Action::Read => "Read a file".to_string(),
        Action::Network => "Reach the network".to_string(),
        Action::Tool => format!("Use {tool}"),
    }
}

fn mark_denied(state: &mut State, tool_use_id: &str) {
    if let Some(tool) = state.tools.get_mut(tool_use_id) {
        tool.denied = true;
    }
}

fn edit_path(tool: &str, input: &Value) -> Option<PathBuf> {
    match tool {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => path_field(input).map(PathBuf::from),
        _ => None,
    }
}

fn path_field(input: &Value) -> Option<String> {
    ["file_path", "notebook_path", "path"]
        .iter()
        .find_map(|key| text(input, key))
        .map(str::to_string)
}

fn tool_output(content: &Value) -> String {
    let output = match content {
        Value::String(output) => output.clone(),
        Value::Array(blocks) => {
            blocks.iter().filter_map(|block| text(block, "text")).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    };
    truncate(output)
}

fn truncate(mut output: String) -> String {
    if output.len() <= MAX_OUTPUT {
        return output;
    }
    let mut end = MAX_OUTPUT;
    while !output.is_char_boundary(end) {
        end -= 1;
    }
    output.truncate(end);
    output.push_str("\n[output cut]");
    output
}

fn content_blocks(message: &Value) -> &[Value] {
    child(message, "content").as_array().map(Vec::as_slice).unwrap_or(&[])
}

fn parent_of(message: &Value) -> Option<String> {
    text(message, "parent_tool_use_id").map(str::to_string)
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

fn child<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&NULL)
}

fn number(value: &Value, key: &str) -> u64 {
    child(value, key).as_u64().unwrap_or(0)
}

fn preview(line: &str) -> String {
    let mut shown: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        shown.push_str("...");
    }
    shown
}

#[cfg(test)]
mod tests {
    fn project() -> ProjectRoot {
        ProjectRoot::new("/w", "/w")
    }

    use super::*;
    use yukioshi_agent_protocol::PolicyRule;

    fn feed(recorded: &str, state: &mut State, policy: &Policy) -> Vec<AdapterEvent> {
        recorded
            .lines()
            .filter_map(|line| line.strip_prefix("< "))
            .flat_map(|line| translate_line(line, state, policy, &project()).events)
            .collect()
    }

    fn outcomes(events: &[AdapterEvent]) -> Vec<Outcome> {
        events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::TurnEnd(end) => Some(end.outcome),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_steer_that_cuts_the_turn_is_interrupted_and_the_next_one_is_done() {
        // Recorded 02: `now` ends the counting turn, then the steered answer, then an interrupt.
        let recorded = include_str!("../tests/fixtures/02-steer-interrupt.jsonl");
        let events = feed(recorded, &mut State::default(), &Policy::default());
        assert_eq!(
            outcomes(&events),
            vec![Outcome::Interrupted, Outcome::Done, Outcome::Interrupted]
        );
    }

    #[test]
    fn a_turn_stopped_by_the_plan_limit_is_a_limit_with_its_reset_time() {
        let limited = [
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1798203600,"rateLimitType":"five_hour"}}"#,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"api_error_status":429,"errors":["rate limited"]}"#,
        ];
        let mut state = State::default();
        let events: Vec<AdapterEvent> = limited
            .iter()
            .flat_map(|line| {
                translate_line(line, &mut state, &Policy::default(), &project()).events
            })
            .collect();
        let end = events
            .iter()
            .find_map(|event| match &event.body {
                EventBody::TurnEnd(end) => Some(end.clone()),
                _ => None,
            })
            .expect("a turn end");
        assert_eq!(end.outcome, Outcome::Limit);
        assert_eq!(end.resets_at, Some(1_798_203_600_000));
    }

    fn turn_end_of(lines: &[&str]) -> TurnEnd {
        let mut state = State::default();
        lines
            .iter()
            .flat_map(|line| {
                translate_line(line, &mut state, &Policy::default(), &project()).events
            })
            .find_map(|event| match event.body {
                EventBody::TurnEnd(end) => Some(end),
                _ => None,
            })
            .expect("a turn end")
    }

    #[test]
    fn a_limit_that_is_no_longer_rejected_gives_no_old_reset_time() {
        let turn_end = turn_end_of(&[
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1798203600,"rateLimitType":"five_hour"}}"#,
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour"}}"#,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"api_error_status":429,"errors":["rate limited"]}"#,
        ]);
        assert_eq!(turn_end.outcome, Outcome::Limit);
        assert_eq!(turn_end.resets_at, None);
    }

    #[test]
    fn a_warning_does_not_set_the_reset_time_of_a_limit() {
        let turn_end = turn_end_of(&[
            r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","resetsAt":1798203600,"rateLimitType":"seven_day"}}"#,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"api_error_status":429,"errors":["rate limited"]}"#,
        ]);
        assert_eq!(turn_end.resets_at, None);
    }

    #[test]
    fn a_grep_without_a_path_is_not_allowed_by_its_regex_text() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        std::fs::create_dir(folder.path().join("src")).expect("a src folder");
        let root = folder.path().to_string_lossy().into_owned();
        let project = ProjectRoot::new(&root, &root);
        let policy = Policy {
            rules: vec![PolicyRule {
                action: Action::Read,
                pattern: "src/*".into(),
                effect: Effect::Allow,
            }],
            ..Policy::default()
        };
        let line = r#"{"type":"control_request","request_id":"G1","request":{"subtype":"can_use_tool","tool_name":"Grep","input":{"pattern":"src/|API_KEY"}}}"#;
        let mut state = State::default();
        let out = translate_line(line, &mut state, &policy, &project);
        assert!(out.replies.is_empty(), "the search must be left to the user");
        assert!(state.open.contains_key("G1"));
    }

    #[test]
    fn a_turn_stopped_during_a_tool_call_is_interrupted() {
        let line = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools"}"#;
        let out = translate_line(line, &mut State::default(), &Policy::default(), &project());
        assert_eq!(outcomes(&out.events), vec![Outcome::Interrupted]);
    }

    #[test]
    fn a_chained_command_under_an_allow_rule_is_a_question_to_the_user() {
        let policy = Policy {
            rules: vec![PolicyRule {
                action: Action::Command,
                pattern: "git *".into(),
                effect: Effect::Allow,
            }],
            ..Policy::default()
        };
        let chained = r#"{"type":"control_request","request_id":"R1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"git status && rm -rf x"},"tool_use_id":"t1"}}"#;
        let mut state = State::default();
        let out = translate_line(chained, &mut state, &policy, &project());
        assert!(out.events.iter().any(|event| matches!(&event.body,
            EventBody::Request(request) if request.kind == RequestKind::Permission)));
        assert!(out.replies.is_empty());
        assert!(state.open.contains_key("R1"));

        let plain = chained.replace("git status && rm -rf x", "git status");
        let out = translate_line(&plain, &mut State::default(), &policy, &project());
        assert_eq!(out.replies.len(), 1);
    }

    #[test]
    fn a_request_that_names_nothing_has_no_target_and_is_not_allowed_by_a_wildcard() {
        let policy = Policy {
            rules: vec![PolicyRule {
                action: Action::Command,
                pattern: "*".into(),
                effect: Effect::Allow,
            }],
            ..Policy::default()
        };
        let blank = r#"{"type":"control_request","request_id":"R2","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":""},"tool_use_id":"t2"}}"#;
        let out = translate_line(blank, &mut State::default(), &policy, &project());
        let request = out.events.iter().find_map(|event| match &event.body {
            EventBody::Request(request) => Some(request),
            _ => None,
        });
        assert_eq!(request.and_then(|request| request.target.clone()), None);
        assert!(out.replies.is_empty());
    }

    fn tokens_of(events: &[AdapterEvent]) -> Vec<Tokens> {
        events
            .iter()
            .filter_map(|event| match event.body {
                EventBody::Tokens(tokens) => Some(tokens),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_process_reports_the_sum_of_its_turns_and_the_cost_the_agent_reports() {
        // Three results in one process, the last one cut short with no usage of its own.
        let recorded = include_str!("../tests/fixtures/02-steer-interrupt.jsonl");
        let mut state = State::default();
        let totals = tokens_of(&feed(recorded, &mut state, &Policy::default()));
        assert_eq!(totals.len(), 3);
        let last = totals.last().copied().expect("a total");
        assert_eq!(
            (last.input, last.output, last.cache_read, last.cache_write),
            (6, 120, 66593, 4103)
        );
        let cost = last.cost_usd.expect("a cost");
        assert!((cost - 0.00154713).abs() < 1e-9, "{cost}");
    }

    #[test]
    fn a_subagent_turn_counts_its_own_output_too() {
        let recorded = include_str!("../tests/fixtures/05-subagent.jsonl");
        let totals = tokens_of(&feed(recorded, &mut State::default(), &Policy::default()));
        let last = totals.last().copied().expect("a total");
        // The top-level usage of the turn counts 294 output tokens; the models count 301 and 7.
        assert_eq!(last.output, 308);
        assert_eq!(last.input, 10);
    }

    #[test]
    fn a_resumed_process_counts_its_own_turn_not_the_history_before_it() {
        // The agent's total_cost_usd here is 0.00267, which includes the earlier process.
        let recorded = include_str!("../tests/fixtures/03-resume.jsonl");
        let totals = tokens_of(&feed(recorded, &mut State::default(), &Policy::default()));
        let last = totals.last().copied().expect("a total");
        let cost = last.cost_usd.expect("a cost");
        assert!((cost - 0.00111907).abs() < 1e-9, "{cost}");
        assert_eq!((last.input, last.output), (2, 126));
    }

    #[test]
    fn a_question_request_with_one_question_lists_its_options() {
        let line = r#"{"type":"control_request","request_id":"R9","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Pick?","header":"Pick","options":[{"label":"A","description":""},{"label":"B","description":""}],"multiSelect":false}]},"tool_use_id":"t9"}}"#;
        let mut state = State::default();
        let out = translate_line(line, &mut state, &Policy::default(), &project());
        let request = out
            .events
            .iter()
            .find_map(|event| match &event.body {
                EventBody::Request(request) => Some(request.clone()),
                _ => None,
            })
            .expect("a request");
        assert_eq!(request.kind, RequestKind::Question);
        assert_eq!(request.detail.as_deref(), Some("Pick?"));
        assert_eq!(request.options.len(), 2);
        assert!(out.replies.is_empty());
        assert!(state.open.contains_key("R9"));
    }

    #[test]
    fn a_rate_limit_report_is_a_usage_event() {
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.27,"resetsAt":1798203600}}},"written_at":"2026-12-25T10:16:18.220Z"}"#;
        let out = translate_line(line, &mut State::default(), &Policy::default(), &project());
        let usage = out
            .events
            .iter()
            .find_map(|event| match &event.body {
                EventBody::Usage(report) => Some(report.clone()),
                _ => None,
            })
            .expect("a usage event");
        // 2026-12-25T10:16:18.220Z, which is 9822 seconds before the reset at 13:00 UTC.
        assert_eq!(usage.fetched, 1_798_193_778_220);
        assert_eq!(usage.windows[0].percent_left, 73.0);
        let notices = out
            .events
            .iter()
            .filter(|event| matches!(event.body, EventBody::Notice { .. }))
            .count();
        assert_eq!(notices, 0, "an allowed status is not a notice");
    }

    #[test]
    fn an_unknown_content_block_is_a_notice() {
        let line =
            r#"{"type":"assistant","message":{"content":[{"type":"server_tool_use","id":"s1"}]}}"#;
        let out = translate_line(line, &mut State::default(), &Policy::default(), &project());
        assert!(out.events.iter().any(|event| matches!(&event.body, EventBody::Notice { text, .. } if text.contains("server_tool_use") || text.contains("unknown"))));
    }
}
