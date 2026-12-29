//! Claude-style agent front matter (tools, disallowedTools, permissionMode, maxTurns) turned into the permission record
//! the agent schema reads. Rules are last-match-wins, so the order below is the policy: the allow-list, then the
//! permission mode, then the disallowed tools.

use serde_json::{Map, Value};

/// Claude and Qwen tool names mapped to YukiOshi permission keys. Lookup is case-insensitive.
const TOOL_PERMISSION: &[(&str, &str)] = &[
    ("read", "read"),
    ("edit", "edit"),
    ("write", "edit"),
    ("multiedit", "edit"),
    ("patch", "edit"),
    ("bash", "bash"),
    ("grep", "grep"),
    ("glob", "glob"),
    ("webfetch", "webfetch"),
    ("websearch", "websearch"),
    ("task", "task"),
    ("todowrite", "todowrite"),
    ("read_file", "read"),
    ("read_many_files", "read"),
    ("write_file", "edit"),
    ("run_shell_command", "bash"),
    ("grep_search", "grep"),
    ("web_fetch", "webfetch"),
    ("web_search", "websearch"),
    ("todo_write", "todowrite"),
];

/// Plan mode keeps reading usable and denies what changes files, runs commands or leaves the project.
const PLAN_DENY: &[&str] = &[
    "edit",
    "bash",
    "webfetch",
    "task",
    "delegate",
    "external_directory",
    "todowrite",
    "memory_save",
    "skill_save",
    "lsp",
    "skill",
];

/// Model values that mean "no own model": the agent inherits the parent model.
pub const INHERIT_MODELS: &[&str] = &["inherit", "sonnet", "opus", "haiku"];

/// The permission key of a tool name. An MCP tool name becomes its permission id; an unknown name passes through.
pub fn tool_permission(name: &str) -> String {
    let lowered = name.trim().to_lowercase();
    if let Some((_, known)) = TOOL_PERMISSION.iter().find(|(tool, _)| *tool == lowered) {
        return (*known).to_string();
    }
    if let Some(rest) = lowered.strip_prefix("mcp__") {
        let joined = rest.split("__").filter(|part| !part.is_empty()).collect::<Vec<_>>().join("_");
        return joined.chars().flat_map(replace_disallowed).collect();
    }
    lowered
}

/// Keeps letters, digits, `_`, `*` and `-`. Every other character becomes `_`, once per UTF-16 unit as in JavaScript.
fn replace_disallowed(c: char) -> Vec<char> {
    if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '*' | '-') {
        vec![c]
    } else {
        vec!['_'; c.len_utf16()]
    }
}

/// A comma-separated string or a list, with blank and non-string items removed.
fn tool_list(value: &Value) -> Vec<String> {
    let items: Vec<String> = match value {
        Value::String(text) => text.split(',').map(str::to_string).collect(),
        Value::Array(items) => {
            items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()
        }
        _ => Vec::new(),
    };
    items.iter().map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect()
}

/// The permission record for the Claude-style fields, or None when the front matter uses none of them.
pub fn permission_from_frontmatter(data: &Map<String, Value>) -> Option<Map<String, Value>> {
    let tools = data.get("tools");
    let allowlist = tools.is_some_and(|value| value.is_string() || value.is_array());
    let mode =
        data.get("permissionMode").and_then(Value::as_str).map(|mode| mode.trim().to_lowercase());
    let disallowed = data.get("disallowedTools");
    let mode_str = mode.as_deref();
    if !allowlist
        && disallowed.is_none()
        && mode_str != Some("acceptedits")
        && mode_str != Some("plan")
    {
        return None;
    }
    let mut permission = match data.get("permission") {
        Some(Value::Object(object)) => object.clone(),
        _ => Map::new(),
    };
    if let (true, Some(tools)) = (allowlist, tools) {
        permission.insert("*".into(), Value::String("deny".into()));
        for name in tool_list(tools) {
            permission.insert(tool_permission(&name), Value::String("allow".into()));
        }
    }
    if mode_str == Some("acceptedits") {
        permission.insert("edit".into(), Value::String("allow".into()));
    }
    if mode_str == Some("plan") {
        for key in PLAN_DENY {
            permission.insert((*key).into(), Value::String("deny".into()));
        }
    }
    if let Some(disallowed) = disallowed {
        for name in tool_list(disallowed) {
            permission.insert(tool_permission(&name), Value::String("deny".into()));
        }
    }
    Some(permission)
}
