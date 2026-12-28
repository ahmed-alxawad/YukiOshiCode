//! Maps the notifications and items of `codex app-server` to the events of the contract.
//! Pure functions: the hub decides which session gets them and keeps the turn state.

use serde_json::Value;
use yukioshi_agent_protocol::{
    Billing, ChangeKind, EventBody, FileChange, Level, Outcome, Tokens, ToolCall, ToolStatus,
    TurnEnd,
};

use crate::{usage, wire::preview};

/// Notifications that carry nothing the contract needs.
const IGNORED: &[&str] = &[
    "thread/status/changed",
    "thread/name/updated",
    "thread/closed",
    "thread/archived",
    "thread/unarchived",
    "thread/deleted",
    "thread/compacted",
    "thread/goal/updated",
    "thread/goal/cleared",
    "thread/section/changed",
    "thread/environment/connected",
    "thread/environment/disconnected",
    "thread/project/updated",
    "thread/attachment/updated",
    "thread/prediction/updated",
    "thread/sample/textDelta",
    "thread/search/partial",
    "project/changed",
    "fs/changed",
    "fuzzyFileSearch/sessionUpdated",
    "fuzzyFileSearch/sessionCompleted",
    "command/exec/outputDelta",
    "item/autoApprovalReview/started",
    "item/autoApprovalReview/completed",
    "thread/queue/changed",
    "thread/readState/changed",
    "thread/settings/updated",
    "turn/diff/updated",
    "turn/plan/updated",
    "item/plan/delta",
    "item/commandExecution/outputDelta",
    "item/commandExecution/terminalInteraction",
    "item/fileChange/outputDelta",
    "item/fileChange/patchUpdated",
    "item/reasoning/summaryPartAdded",
    "item/mcpToolCall/progress",
    "mcpServer/startupStatus/updated",
    "hook/started",
    "hook/completed",
    "skills/changed",
    "app/list/updated",
    "account/updated",
    "account/login/completed",
    "remoteControl/status/changed",
    "process/exited",
    "process/outputDelta",
    "model/verification",
    "turn/moderationMetadata",
];

/// Item kinds that are either shown elsewhere or carry no information for the user.
const SILENT_ITEMS: &[&str] =
    &["userMessage", "agentMessage", "reasoning", "plan", "contextCompaction"];

/// Maps one notification to the events it produces. `now` is the time of arrival in milliseconds.
pub fn notification(method: &str, params: &Value, now: u64) -> Vec<EventBody> {
    match method {
        "item/agentMessage/delta" => text_delta(params, |delta| EventBody::Text { delta }),
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            text_delta(params, |delta| EventBody::Thinking { delta })
        }
        "item/started" => params.get("item").map(item_started).unwrap_or_default(),
        "item/completed" => params.get("item").map(item_completed).unwrap_or_default(),
        "account/rateLimits/updated" => {
            usage::report_from_rate_limits(params.get("rateLimits"), now)
                .map(EventBody::Usage)
                .into_iter()
                .collect()
        }
        "account/updated" => account_billing(params).into_iter().collect(),
        "error" => error_notice(params),
        "warning" | "configWarning" | "deprecationNotice" => notice(Level::Warning, params),
        "model/rerouted" => notice(Level::Info, params),
        _ if IGNORED.contains(&method) => Vec::new(),
        _ => vec![unknown(method, params)],
    }
}

/// How Codex pays, from the `authMode` of `account/updated`: an OpenAI API key, or ChatGPT OAuth
/// managed by Codex (a ChatGPT plan, so a subscription). `chatgptAuthTokens` is not mapped: the
/// host app supplies those tokens and the vendor marks the mode internal, so its billing is not
/// clear. A missing or other mode gives no answer.
// Source: https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/app-server-protocol/src/protocol/common.rs
// (`AuthMode`: ApiKey = "apikey", Chatgpt = "chatgpt", ChatgptAuthTokens = "chatgptAuthTokens").
fn account_billing(params: &Value) -> Option<EventBody> {
    let billing = match params.get("authMode").and_then(Value::as_str)? {
        // "OpenAI API key provided by the caller and stored by Codex."
        "apikey" => Billing::Api,
        // "ChatGPT OAuth managed by Codex (tokens persisted and refreshed by Codex)."
        "chatgpt" => Billing::Subscription,
        // "[UNSTABLE] FOR OPENAI INTERNAL USE ONLY - DO NOT USE." tokens come from a host app.
        _ => return None,
    };
    Some(EventBody::Billing { billing })
}

/// The turn outcome, from the `turn` of a `turn/completed` notification.
pub fn turn_end(turn: &Value) -> EventBody {
    let error = turn.pointer("/error/message").and_then(Value::as_str).map(str::to_string);
    let outcome = match turn.get("status").and_then(Value::as_str) {
        Some("completed") => Outcome::Done,
        Some("interrupted") => Outcome::Interrupted,
        Some("failed") if is_usage_limit(turn) => Outcome::Limit,
        _ => Outcome::Failed,
    };
    EventBody::TurnEnd(TurnEnd { outcome, structured: None, error, resets_at: None })
}

/// Gives a finished turn that asked for structured output the JSON of its last agent message, which
/// is the answer. A turn whose answer is not JSON fails, so that the job does not pass text on as
/// the structured result.
pub fn with_structured(body: EventBody, turn: &Value) -> EventBody {
    let EventBody::TurnEnd(end) = body else {
        return body;
    };
    if end.outcome != Outcome::Done {
        return EventBody::TurnEnd(end);
    }
    let answer = turn
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().rev().find(|item| item_type(item) == Some("agentMessage")))
        .and_then(|item| item.get("text").and_then(Value::as_str));
    match answer.map(serde_json::from_str::<Value>) {
        Some(Ok(structured)) => EventBody::TurnEnd(TurnEnd { structured: Some(structured), ..end }),
        Some(Err(error)) => EventBody::TurnEnd(TurnEnd {
            outcome: Outcome::Failed,
            error: Some(format!("the answer is not the structured output: {error}")),
            ..end
        }),
        None => EventBody::TurnEnd(TurnEnd {
            outcome: Outcome::Failed,
            error: Some("the turn has no answer for the structured output".into()),
            ..end
        }),
    }
}

fn is_usage_limit(turn: &Value) -> bool {
    turn.pointer("/error/codexErrorInfo").and_then(Value::as_str) == Some("usageLimitExceeded")
}

pub fn item_started(item: &Value) -> Vec<EventBody> {
    match item_type(item) {
        Some("commandExecution") => vec![EventBody::Tool(command_tool(item, ToolStatus::Running))],
        Some("mcpToolCall") => vec![EventBody::Tool(mcp_tool(item, ToolStatus::Running))],
        Some("dynamicToolCall") => vec![EventBody::Tool(dynamic_tool(item, ToolStatus::Running))],
        Some("collabAgentToolCall") => {
            vec![EventBody::Tool(collab_tool(item, ToolStatus::Running))]
        }
        Some("webSearch") => vec![EventBody::Tool(web_search(item, ToolStatus::Running))],
        Some("fileChange") => Vec::new(),
        other => unknown_item(other),
    }
}

pub fn item_completed(item: &Value) -> Vec<EventBody> {
    match item_type(item) {
        Some("agentMessage") => item
            .get("text")
            .and_then(Value::as_str)
            .map_or_else(Vec::new, |text| vec![EventBody::Message { text: text.to_string() }]),
        Some("commandExecution") => {
            vec![EventBody::Tool(command_tool(item, finished_status(item)))]
        }
        Some("mcpToolCall") => vec![EventBody::Tool(mcp_tool(item, finished_status(item)))],
        Some("dynamicToolCall") => vec![EventBody::Tool(dynamic_tool(item, finished_status(item)))],
        Some("collabAgentToolCall") => {
            vec![EventBody::Tool(collab_tool(item, finished_status(item)))]
        }
        Some("webSearch") => vec![EventBody::Tool(web_search(item, ToolStatus::Done))],
        Some("fileChange") => file_changes(item),
        other if SILENT_ITEMS.contains(&other.unwrap_or_default()) => Vec::new(),
        other => unknown_item(other),
    }
}

fn item_type(item: &Value) -> Option<&str> {
    item.get("type").and_then(Value::as_str)
}

fn unknown_item(kind: Option<&str>) -> Vec<EventBody> {
    let text = format!("codex item type {} is not shown", kind.unwrap_or("(none)"));
    vec![EventBody::Notice { level: Level::Info, text }]
}

fn text_delta(params: &Value, make: impl Fn(String) -> EventBody) -> Vec<EventBody> {
    match params.get("delta").and_then(Value::as_str) {
        Some(delta) => vec![make(delta.to_string())],
        None => Vec::new(),
    }
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn id_of(item: &Value) -> String {
    str_field(item, "id").unwrap_or_default()
}

/// Maps the `status` of a finished item. Any state that is not final is reported as running.
fn finished_status(item: &Value) -> ToolStatus {
    match item.get("status").and_then(Value::as_str) {
        Some("completed") => ToolStatus::Done,
        Some("failed") | Some("interrupted") => ToolStatus::Failed,
        Some("declined") => ToolStatus::Denied,
        Some("inProgress") | None => ToolStatus::Running,
        Some(_) => ToolStatus::Done,
    }
}

fn command_tool(item: &Value, status: ToolStatus) -> ToolCall {
    let command = str_field(item, "command");
    ToolCall {
        id: id_of(item),
        name: "command".into(),
        title: command.clone(),
        status,
        input: Some(serde_json::json!({"command": command, "cwd": item.get("cwd")})),
        output: command_output(item),
    }
}

/// Most bytes of a command's output that are passed on. Longer output is cut, and the cut is said,
/// so that one command cannot fill the memory of the session and the events kept for it.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

fn command_output(item: &Value) -> Option<String> {
    let mut text = str_field(item, "aggregatedOutput")?;
    if text.len() > MAX_OUTPUT_BYTES {
        let mut end = MAX_OUTPUT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[cut: the output was longer than the limit]");
    }
    Some(text)
}

fn mcp_tool(item: &Value, status: ToolStatus) -> ToolCall {
    let server = str_field(item, "server").unwrap_or_default();
    let tool = str_field(item, "tool").unwrap_or_default();
    ToolCall {
        id: id_of(item),
        name: format!("{server}.{tool}"),
        title: None,
        status,
        input: item.get("arguments").cloned(),
        output: None,
    }
}

fn dynamic_tool(item: &Value, status: ToolStatus) -> ToolCall {
    ToolCall {
        id: id_of(item),
        name: str_field(item, "tool").unwrap_or_default(),
        title: None,
        status,
        input: item.get("arguments").cloned(),
        output: None,
    }
}

fn collab_tool(item: &Value, status: ToolStatus) -> ToolCall {
    ToolCall {
        id: id_of(item),
        name: format!("agent.{}", str_field(item, "tool").unwrap_or_default()),
        title: str_field(item, "prompt"),
        status,
        input: None,
        output: None,
    }
}

fn web_search(item: &Value, status: ToolStatus) -> ToolCall {
    ToolCall {
        id: id_of(item),
        name: "web_search".into(),
        title: str_field(item, "query"),
        status,
        input: None,
        output: None,
    }
}

fn file_changes(item: &Value) -> Vec<EventBody> {
    match item.get("status").and_then(Value::as_str) {
        Some("completed") => item
            .get("changes")
            .and_then(Value::as_array)
            .map(|changes| {
                changes.iter().filter_map(file_change).map(EventBody::FileChange).collect()
            })
            .unwrap_or_default(),
        Some("declined") => notice_text(Level::Info, "a file change was declined"),
        Some("failed") => notice_text(Level::Warning, "a file change failed"),
        _ => Vec::new(),
    }
}

fn file_change(change: &Value) -> Option<FileChange> {
    let path = change.get("path").and_then(Value::as_str)?;
    let kind = match change.pointer("/kind/type").and_then(Value::as_str)? {
        "add" => ChangeKind::Added,
        "delete" => ChangeKind::Deleted,
        "update" => ChangeKind::Changed,
        _ => return None,
    };
    Some(FileChange { path: path.into(), kind })
}

/// The usage of one model call, from `thread/tokenUsage/updated`. Its `last` figures are that call
/// alone. Its `total` figures count the whole thread, including what a resumed session did before,
/// so they are not used. Codex counts cached tokens inside its input, and reports no cache writes.
pub fn call_usage(params: &Value) -> Option<Tokens> {
    let last = params.pointer("/tokenUsage/last")?;
    let count = |key: &str| last.get(key).and_then(Value::as_u64).unwrap_or(0);
    let cached = count("cachedInputTokens");
    Some(Tokens {
        input: count("inputTokens").saturating_sub(cached),
        output: count("outputTokens"),
        cache_read: cached,
        cache_write: 0,
        cost_usd: None,
    })
}

fn error_notice(params: &Value) -> Vec<EventBody> {
    let message = params
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("codex reported an error");
    let level = if params.get("willRetry").and_then(Value::as_bool).unwrap_or(false) {
        Level::Warning
    } else {
        Level::Error
    };
    notice_text(level, message)
}

fn notice(level: Level, params: &Value) -> Vec<EventBody> {
    let text = ["message", "summary", "text"]
        .iter()
        .find_map(|key| params.get(*key).and_then(Value::as_str))
        .map_or_else(|| params.to_string(), str::to_string);
    notice_text(level, &text)
}

fn notice_text(level: Level, text: &str) -> Vec<EventBody> {
    vec![EventBody::Notice { level, text: preview(text, NOTICE_CHARS) }]
}

fn unknown(method: &str, params: &Value) -> EventBody {
    let detail = preview(&params.to_string(), NOTICE_CHARS);
    EventBody::Notice { level: Level::Info, text: format!("codex sent {method} ({detail})") }
}

/// Long enough to show what happened, short enough that a notice cannot fill the log.
const NOTICE_CHARS: usize = 300;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_auth_mode_says_how_codex_is_paid() {
        let billing =
            |mode: Value| match notification("account/updated", &json!({"authMode": mode}), 0)
                .as_slice()
            {
                [EventBody::Billing { billing }] => Some(*billing),
                [] => None,
                other => panic!("{other:?}"),
            };
        assert_eq!(billing(json!("apikey")), Some(Billing::Api));
        assert_eq!(billing(json!("chatgpt")), Some(Billing::Subscription));
        // Host-supplied ChatGPT tokens (internal) and the other modes have no clear billing.
        assert_eq!(billing(json!("chatgptAuthTokens")), None);
        assert_eq!(billing(json!("headers")), None);
        assert_eq!(billing(json!("agentIdentity")), None);
        assert_eq!(billing(json!("personalAccessToken")), None);
        assert_eq!(billing(json!("bedrockApiKey")), None);
        assert_eq!(billing(json!("bedrockAccessKeys")), None);
        // No mode, or a mode this code does not know, gives no answer: the job stays as it was.
        assert_eq!(billing(Value::Null), None);
        assert_eq!(billing(json!("something-new")), None);
    }

    fn one(events: Vec<EventBody>) -> EventBody {
        assert_eq!(events.len(), 1, "{events:?}");
        events
            .into_iter()
            .next()
            .unwrap_or(EventBody::Notice { level: Level::Error, text: "none".into() })
    }

    #[test]
    fn text_deltas_become_text_and_thinking() {
        let text = notification("item/agentMessage/delta", &json!({"delta": "hi"}), 0);
        assert!(matches!(one(text), EventBody::Text { delta } if delta == "hi"));
        let thought = notification("item/reasoning/summaryTextDelta", &json!({"delta": "ok"}), 0);
        assert!(matches!(one(thought), EventBody::Thinking { delta } if delta == "ok"));
    }

    #[test]
    fn command_items_start_running_and_finish_with_their_status() {
        let item = json!({"type": "commandExecution", "id": "c1", "command": "ls", "cwd": "/w",
                          "status": "inProgress", "aggregatedOutput": null});
        assert!(
            matches!(one(item_started(&item)), EventBody::Tool(t) if t.status == ToolStatus::Running)
        );
        let done = json!({"type": "commandExecution", "id": "c1", "command": "ls", "cwd": "/w",
                          "status": "declined", "aggregatedOutput": "out"});
        assert!(
            matches!(one(item_completed(&done)), EventBody::Tool(t) if t.status == ToolStatus::Denied && t.output.as_deref() == Some("out"))
        );
    }

    #[test]
    fn completed_file_changes_map_each_path() {
        let item = json!({"type": "fileChange", "id": "f1", "status": "completed", "changes": [
            {"path": "/w/a", "kind": {"type": "add"}, "diff": ""},
            {"path": "/w/b", "kind": {"type": "delete"}, "diff": ""},
            {"path": "/w/c", "kind": {"type": "update"}, "diff": ""}]});
        let kinds: Vec<ChangeKind> = item_completed(&item)
            .into_iter()
            .filter_map(|e| match e {
                EventBody::FileChange(c) => Some(c.kind),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, [ChangeKind::Added, ChangeKind::Deleted, ChangeKind::Changed]);
    }

    #[test]
    fn usage_limit_turns_become_limit_outcomes() {
        let turn = json!({"status": "failed", "error": {"message": "limit", "codexErrorInfo": "usageLimitExceeded"}});
        assert!(matches!(turn_end(&turn), EventBody::TurnEnd(t) if t.outcome == Outcome::Limit));
        let other = json!({"status": "failed", "error": {"message": "bad"}});
        assert!(
            matches!(turn_end(&other), EventBody::TurnEnd(t) if t.outcome == Outcome::Failed && t.error.as_deref() == Some("bad"))
        );
        assert!(
            matches!(turn_end(&json!({"status": "interrupted"})), EventBody::TurnEnd(t) if t.outcome == Outcome::Interrupted)
        );
    }

    #[test]
    fn retried_errors_are_warnings_and_final_ones_are_errors() {
        let retry =
            notification("error", &json!({"error": {"message": "slow"}, "willRetry": true}), 0);
        assert!(matches!(one(retry), EventBody::Notice { level: Level::Warning, .. }));
        let final_error =
            notification("error", &json!({"error": {"message": "stop"}, "willRetry": false}), 0);
        assert!(matches!(one(final_error), EventBody::Notice { level: Level::Error, .. }));
    }

    #[test]
    fn known_quiet_and_unknown_notifications_are_told_apart() {
        assert!(notification("turn/diff/updated", &json!({}), 0).is_empty());
        let unknown_event = notification("some/new/thing", &json!({"x": 1}), 0);
        assert!(matches!(one(unknown_event), EventBody::Notice { level: Level::Info, .. }));
    }

    #[test]
    fn a_call_counts_its_own_input_without_the_cached_part() {
        let params = json!({"tokenUsage": {"total": {"inputTokens": 900, "outputTokens": 9,
            "cachedInputTokens": 700}, "last": {"inputTokens": 35, "outputTokens": 2,
            "cachedInputTokens": 22, "reasoningOutputTokens": 0, "totalTokens": 37}}});
        let call = call_usage(&params).expect("a call");
        assert_eq!((call.input, call.output, call.cache_read, call.cache_write), (13, 2, 22, 0));
        assert!(call_usage(&json!({"tokenUsage": {"total": {}}})).is_none());
    }

    #[test]
    fn a_command_output_longer_than_the_limit_is_cut_and_says_so() {
        let long = "é".repeat(MAX_OUTPUT_BYTES);
        let item = json!({"id": "c1", "type": "commandExecution", "command": "cat big", "aggregatedOutput": long});
        let output = command_tool(&item, ToolStatus::Done).output.expect("an output");
        assert!(output.len() <= MAX_OUTPUT_BYTES + 64, "{}", output.len());
        assert!(output.ends_with("[cut: the output was longer than the limit]"));
        let short = json!({"id": "c2", "type": "commandExecution", "command": "ls", "aggregatedOutput": "a\n"});
        assert_eq!(command_tool(&short, ToolStatus::Done).output.as_deref(), Some("a\n"));
    }

    #[test]
    fn a_cached_count_above_the_input_does_not_go_below_zero() {
        let params = json!({"tokenUsage": {"last": {"inputTokens": 3, "cachedInputTokens": 5}}});
        assert_eq!(call_usage(&params).map(|call| call.input), Some(0));
    }
}
