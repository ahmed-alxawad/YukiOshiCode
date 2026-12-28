//! Maps one `session/update` of ACP to the events of the contract. Updates the contract has no
//! event for become notices, so nothing the agent sends is lost silently.

use std::{collections::HashMap, path::PathBuf};

use serde_json::Value;
use yukioshi_agent_protocol::{
    AdapterEvent, ChangeKind, EventBody, FileChange, Level, Tokens, ToolCall, ToolStatus,
};

use crate::wire::clip;

const EDIT_LIMIT: usize = 256;
const OUTPUT_LIMIT: usize = 8 * 1024;
const NAME_LIMIT: usize = 80;

/// Edits seen as tool calls that have not finished yet, by tool call id, and the latest turn
/// usage reported via `usage_update`.
#[derive(Default)]
pub(crate) struct Tools {
    edits: HashMap<String, Edit>,
    /// The kind each tool call was announced with. A later update may leave it out, and the
    /// permission check still needs it.
    kinds: HashMap<String, String>,
    last_usage: Option<Tokens>,
}

impl Tools {
    /// Returns and clears the latest turn usage seen in `usage_update`.
    pub(crate) fn take_usage(&mut self) -> Option<Tokens> {
        self.last_usage.take()
    }

    /// The kind the agent gave the tool call, when it gave one.
    pub(crate) fn kind_of(&self, id: &str) -> Option<&str> {
        self.kinds.get(id).map(String::as_str)
    }

    fn remember_kind(&mut self, id: &str, kind: &str) {
        if self.kinds.len() >= EDIT_LIMIT {
            self.kinds.clear();
        }
        self.kinds.insert(id.to_string(), kind.to_string());
    }
}

/// Parses ACP token counts from a `usage` or `turnUsage` object. ACP gives no cost.
pub(crate) fn tokens_from_usage(usage: &Value) -> Option<Tokens> {
    Some(Tokens {
        input: usage.get("inputTokens")?.as_u64()?,
        output: usage.get("outputTokens")?.as_u64()?,
        cache_read: usage.get("cachedReadTokens").and_then(Value::as_u64).unwrap_or(0),
        cache_write: usage.get("cachedWriteTokens").and_then(Value::as_u64).unwrap_or(0),
        cost_usd: None,
    })
}

struct Edit {
    change: ChangeKind,
    paths: Vec<PathBuf>,
}

/// The most text one turn keeps for its complete message. Longer replies are cut.
const REPLY_LIMIT: usize = 1024 * 1024;

/// The agent's text of the running turn. It is sent as a complete message before each tool call or
/// file change that follows it, and the rest at the end of the turn.
#[derive(Default)]
pub(crate) struct Reply {
    text: String,
    cut: bool,
}

impl Reply {
    /// Keeps the text of the events and returns the events to send, with a message before each
    /// tool call or file change that comes after text.
    pub(crate) fn split(&mut self, events: Vec<AdapterEvent>) -> Vec<AdapterEvent> {
        let mut out = Vec::with_capacity(events.len());
        for event in events {
            match &event.body {
                EventBody::Text { delta } => self.push(delta),
                EventBody::Tool(_) | EventBody::FileChange(_) => {
                    out.extend(self.message());
                }
                _ => {}
            }
            out.push(event);
        }
        out
    }

    fn message(&mut self) -> Option<AdapterEvent> {
        (!self.text.is_empty()).then(|| {
            AdapterEvent::from(EventBody::Message { text: std::mem::take(&mut self.text) })
        })
    }

    fn push(&mut self, delta: &str) {
        let room = REPLY_LIMIT - self.text.len();
        if delta.len() <= room {
            self.text.push_str(delta);
            return;
        }
        let mut end = room;
        while !delta.is_char_boundary(end) {
            end -= 1;
        }
        self.text.push_str(&delta[..end]);
        self.cut = true;
    }

    /// The text not sent yet and whether the reply was cut. The reply starts again empty.
    pub(crate) fn finish(&mut self) -> (String, bool) {
        (std::mem::take(&mut self.text), std::mem::take(&mut self.cut))
    }
}

pub(crate) fn session_update(update: &Value, tools: &mut Tools) -> Vec<AdapterEvent> {
    let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
        return vec![notice(Level::Warning, "an update without a type was ignored")];
    };
    match kind {
        "agent_message_chunk" => text_chunk(update, |delta| EventBody::Text { delta }),
        "agent_thought_chunk" => text_chunk(update, |delta| EventBody::Thinking { delta }),
        "tool_call" => tool_event(update, tools, false),
        "tool_call_update" => tool_event(update, tools, true),
        "usage_update" => {
            if let Some(tokens) =
                update.pointer("/_meta/antigravity/turnUsage").and_then(tokens_from_usage)
            {
                tools.last_usage = Some(tokens);
            }
            vec![notice(Level::Info, &context_text(update))]
        }
        "notice" => vec![notice(level_of(update), &notice_text(update))],
        // The user's own message comes back when a session is loaded, and config and command
        // lists are not shown: config changes are read by the caller, command lists are noise.
        "user_message_chunk" | "config_option_update" | "available_commands_update" => Vec::new(),
        "plan"
        | "plan_update"
        | "current_mode_update"
        | "session_info_update"
        | "compaction_update"
        | "subagent_update" => {
            vec![notice(Level::Info, &format!("the agent sent {kind}, which is not shown"))]
        }
        other => vec![notice(
            Level::Warning,
            &format!(
                "the agent sent an update the backend does not know: {}",
                clip(other, NAME_LIMIT)
            ),
        )],
    }
}

fn text_chunk(update: &Value, make: impl FnOnce(String) -> EventBody) -> Vec<AdapterEvent> {
    let content = update.get("content");
    match content.and_then(|c| c.get("type")).and_then(Value::as_str) {
        Some("text") => {
            let text =
                content.and_then(|c| c.get("text")).and_then(Value::as_str).unwrap_or_default();
            vec![AdapterEvent::from(make(text.to_string()))]
        }
        _ => vec![notice(Level::Info, "a part of the agent's reply that is not text is not shown")],
    }
}

fn tool_event(update: &Value, tools: &mut Tools, is_update: bool) -> Vec<AdapterEvent> {
    let Some(id) = update.get("toolCallId").and_then(Value::as_str) else {
        return vec![notice(Level::Warning, "a tool update without an id was ignored")];
    };
    let status = status_of(update.get("status").and_then(Value::as_str));
    let kind = update.get("kind").and_then(Value::as_str);
    if let Some(kind) = kind {
        tools.remember_kind(id, kind);
    }
    let call = ToolCall {
        id: id.to_string(),
        name: kind.unwrap_or("other").to_string(),
        title: update.get("title").and_then(Value::as_str).map(str::to_string),
        status,
        input: update.get("rawInput").filter(|input| !input.is_null()).cloned(),
        output: output_text(update.get("content")),
    };
    let mut events = vec![AdapterEvent::from(EventBody::Tool(call))];
    if !is_update {
        if let Some(change) = change_of(kind) {
            remember_edit(tools, id, change, update);
        }
        return events;
    }
    if let Some(edit) = tools.edits.get_mut(id)
        && edit.paths.is_empty()
    {
        edit.paths = paths_of(update);
    }
    if status == ToolStatus::Running {
        return events;
    }
    let edit = tools.edits.remove(id);
    if status != ToolStatus::Done {
        return events;
    }
    let (change, paths) = match edit {
        Some(edit) => (edit.change, edit.paths),
        None => match change_of(kind) {
            Some(change) => (change, paths_of(update)),
            None => return events,
        },
    };
    let change = if added_by_diff(update.get("content")) { ChangeKind::Added } else { change };
    events.extend(paths.into_iter().map(|path| file_change(path, change)));
    events
}

fn remember_edit(tools: &mut Tools, id: &str, change: ChangeKind, update: &Value) {
    if tools.edits.len() >= EDIT_LIMIT {
        tools.edits.clear();
    }
    tools.edits.insert(id.to_string(), Edit { change, paths: paths_of(update) });
}

fn change_of(kind: Option<&str>) -> Option<ChangeKind> {
    match kind? {
        "edit" | "move" => Some(ChangeKind::Changed),
        "delete" => Some(ChangeKind::Deleted),
        _ => None,
    }
}

fn file_change(path: PathBuf, kind: ChangeKind) -> AdapterEvent {
    AdapterEvent::from(EventBody::FileChange(FileChange { path, kind }))
}

fn paths_of(update: &Value) -> Vec<PathBuf> {
    update
        .get("locations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|location| location.get("path")?.as_str())
        .map(native_path)
        .collect()
}

/// A path as the system writes it. On Windows `/` separates too, but after a `\\?\` prefix it is
/// an ordinary character, so every `/` is written as `\` there. Windows file names cannot contain
/// `/`, so nothing else changes. Other systems keep the text as it is.
fn native_path(text: &str) -> PathBuf {
    if cfg!(windows) { PathBuf::from(text.replace('/', "\\")) } else { PathBuf::from(text) }
}

fn status_of(status: Option<&str>) -> ToolStatus {
    match status {
        Some("completed") => ToolStatus::Done,
        Some("failed") => ToolStatus::Failed,
        _ => ToolStatus::Running,
    }
}

/// A diff with no old text is a new file.
fn added_by_diff(content: Option<&Value>) -> bool {
    content.and_then(Value::as_array).into_iter().flatten().any(|item| {
        item.get("type").and_then(Value::as_str) == Some("diff")
            && item.get("oldText").is_some_and(Value::is_null)
    })
}

fn output_text(content: Option<&Value>) -> Option<String> {
    let mut text = String::new();
    for item in content.and_then(Value::as_array).into_iter().flatten() {
        match item.get("type").and_then(Value::as_str) {
            Some("content") => {
                if let Some(part) =
                    item.get("content").and_then(|c| c.get("text")).and_then(Value::as_str)
                {
                    text.push_str(part);
                    text.push('\n');
                }
            }
            Some("diff") => {
                if let Some(path) = item.get("path").and_then(Value::as_str) {
                    text.push_str(&format!("changed {path}\n"));
                }
            }
            _ => {}
        }
    }
    (!text.is_empty()).then(|| clip(text.trim_end(), OUTPUT_LIMIT))
}

fn context_text(update: &Value) -> String {
    match (update.get("used").and_then(Value::as_u64), update.get("size").and_then(Value::as_u64)) {
        (Some(used), Some(size)) => format!("context: {used} of {size} tokens in use"),
        _ => {
            match update.pointer("/_meta/antigravity/turnUsage/totalTokens").and_then(Value::as_u64)
            {
                Some(total) => format!("context: {total} tokens used in this turn"),
                None => "context use was updated".to_string(),
            }
        }
    }
}

fn level_of(update: &Value) -> Level {
    match update.get("level").and_then(Value::as_str) {
        Some("error") => Level::Error,
        Some("warning") => Level::Warning,
        _ => Level::Info,
    }
}

fn notice_text(update: &Value) -> String {
    update
        .get("text")
        .or_else(|| update.get("message"))
        .and_then(Value::as_str)
        .map_or_else(|| "the agent sent a notice".to_string(), |text| clip(text, OUTPUT_LIMIT))
}

fn notice(level: Level, text: &str) -> AdapterEvent {
    AdapterEvent::from(EventBody::Notice { level, text: text.to_string() })
}

#[cfg(test)]
mod reply_tests {
    use super::*;
    use serde_json::json;

    fn text(delta: &str) -> AdapterEvent {
        AdapterEvent::from(EventBody::Text { delta: delta.into() })
    }

    fn edit_call() -> AdapterEvent {
        let mut tools = Tools::default();
        let call = json!({ "sessionUpdate": "tool_call", "toolCallId": "c1", "title": "write",
            "kind": "edit", "status": "pending", "locations": [{ "path": "x" }] });
        session_update(&call, &mut tools).pop().expect("a tool event")
    }

    #[test]
    fn text_before_a_tool_call_is_sent_as_its_own_message() {
        let mut reply = Reply::default();
        let sent = reply.split(vec![text("one "), text("two"), edit_call(), text("three")]);
        let bodies: Vec<&EventBody> = sent.iter().map(|event| &event.body).collect();
        assert!(matches!(bodies[0], EventBody::Text { .. }));
        assert!(matches!(bodies[1], EventBody::Text { .. }));
        assert!(matches!(bodies[2], EventBody::Message { text } if text == "one two"));
        assert!(matches!(bodies[3], EventBody::Tool(_)));
        assert_eq!(reply.finish(), ("three".to_string(), false));
    }

    #[test]
    fn a_reply_longer_than_the_limit_is_cut_and_says_so() {
        let mut reply = Reply::default();
        let long = "a".repeat(REPLY_LIMIT);
        reply.split(vec![text(&long), text("more")]);
        assert_eq!(reply.finish(), (long, true));
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn bodies(events: Vec<AdapterEvent>) -> Vec<EventBody> {
        events.into_iter().map(|event| event.body).collect()
    }

    #[test]
    fn text_chunks_become_text_and_thinking() {
        let mut tools = Tools::default();
        let text = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hi" } });
        let thought = json!({ "sessionUpdate": "agent_thought_chunk", "content": { "type": "text", "text": "hm" } });
        assert!(
            matches!(bodies(session_update(&text, &mut tools))[0], EventBody::Text { ref delta } if delta == "hi")
        );
        assert!(
            matches!(bodies(session_update(&thought, &mut tools))[0], EventBody::Thinking { ref delta } if delta == "hm")
        );
    }

    #[test]
    fn a_finished_edit_becomes_a_file_change_once() {
        let mut tools = Tools::default();
        let call = json!({ "sessionUpdate": "tool_call", "toolCallId": "c1", "title": "write", "kind": "edit",
            "status": "pending", "locations": [{ "path": "/work/hello.txt" }], "rawInput": {} });
        let done = json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
            "content": [{ "type": "content", "content": { "type": "text", "text": "ok" } }] });
        assert_eq!(session_update(&call, &mut tools).len(), 1);
        let events = bodies(session_update(&done, &mut tools));
        assert!(matches!(events[0], EventBody::Tool(ref t) if t.status == ToolStatus::Done));
        assert!(matches!(events[1], EventBody::FileChange(ref f) if f.kind == ChangeKind::Changed));
        let again = bodies(session_update(&done, &mut tools));
        assert_eq!(again.len(), 1, "the edit is reported once");
    }

    #[test]
    fn a_failed_tool_is_reported_without_a_file_change() {
        let mut tools = Tools::default();
        let call = json!({ "sessionUpdate": "tool_call", "toolCallId": "c2", "kind": "delete", "status": "pending", "locations": [{ "path": "x" }] });
        let failed =
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c2", "status": "failed" });
        session_update(&call, &mut tools);
        let events = bodies(session_update(&failed, &mut tools));
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], EventBody::Tool(ref t) if t.status == ToolStatus::Failed));
    }

    #[test]
    fn unknown_updates_become_warnings_and_known_extras_become_notes() {
        let mut tools = Tools::default();
        let unknown = json!({ "sessionUpdate": "something_new" });
        let plan = json!({ "sessionUpdate": "plan", "entries": [] });
        assert!(matches!(
            bodies(session_update(&unknown, &mut tools))[0],
            EventBody::Notice { level: Level::Warning, .. }
        ));
        assert!(matches!(
            bodies(session_update(&plan, &mut tools))[0],
            EventBody::Notice { level: Level::Info, .. }
        ));
        assert!(session_update(&json!({ "not": "an update" }), &mut tools).len() == 1);
    }

    #[test]
    fn replayed_user_messages_and_command_lists_are_silent() {
        let mut tools = Tools::default();
        let replay = json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": "x" } });
        let commands =
            json!({ "sessionUpdate": "available_commands_update", "availableCommands": [] });
        assert!(session_update(&replay, &mut tools).is_empty());
        assert!(session_update(&commands, &mut tools).is_empty());
    }

    #[test]
    fn usage_update_with_antigravity_turn_usage_reports_total_in_notice() {
        let mut tools = Tools::default();
        let update = json!({
            "sessionUpdate": "usage_update",
            "_meta": {
                "antigravity": {
                    "turnUsage": {
                        "cachedReadTokens": 101002,
                        "cachedWriteTokens": 0,
                        "inputTokens": 36300,
                        "outputTokens": 445,
                        "thoughtTokens": 240,
                        "totalTokens": 137747
                    }
                }
            }
        });
        let events = bodies(session_update(&update, &mut tools));
        assert_eq!(events.len(), 1);
        assert!(
            matches!(
                &events[0],
                EventBody::Notice { level: Level::Info, text }
                    if text == "context: 137747 tokens used in this turn"
            ),
            "{events:?}"
        );
    }
}
