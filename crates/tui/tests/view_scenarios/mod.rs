//! The scenarios of `golden/view/scenarios.json` as the view's model, shared by
//! the text and the colour tests.

use serde_json::Value;
use yukioshi_tui::theme::{Mode, ThemeRegistry};
use yukioshi_tui::view::ViewStyle;
use yukioshi_tui::view::model::{Assistant, Footer, Message, Part, Status, Tool, ToolKind};

const SCENARIOS: &str = include_str!("../golden/view/scenarios.json");

/// The yukioshi theme in dark mode, the theme the golden frames use.
pub fn style() -> ViewStyle {
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    let selection = registry.load("yukioshi", Mode::Dark, false).expect("yukioshi loads");
    ViewStyle::from_theme(&selection.theme)
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn number_of(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

fn string_of(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

/// Turns one tool of a scenario into the model. Inputs and metadata are read the way
/// the TypeScript session reads them.
fn tool_of(part: &Value) -> Tool {
    let input = part.get("input").cloned().unwrap_or(Value::Null);
    let metadata = part.get("metadata").cloned().unwrap_or(Value::Null);
    let status = match part.get("status").and_then(Value::as_str) {
        Some("error") => Status::Failed(text_of(&part["error"])),
        _ => Status::Completed,
    };
    let kind = match part["tool"].as_str().unwrap_or_default() {
        "shell" => ToolKind::Shell {
            command: text_of(&input["command"]),
            workdir: string_of(input.get("workdir")),
            output: text_of(&part["output"]),
        },
        "read" => ToolKind::Read {
            path: text_of(&input["path"]),
            offset: number_of(input.get("offset")),
            limit: number_of(input.get("limit")),
            loaded: metadata["loaded"]
                .as_array()
                .map(|items| items.iter().map(text_of).collect())
                .unwrap_or_default(),
        },
        "grep" => ToolKind::Grep {
            pattern: text_of(&input["pattern"]),
            path: string_of(input.get("path")),
            matches: number_of(metadata.get("matches")),
        },
        "glob" => ToolKind::Glob {
            pattern: text_of(&input["pattern"]),
            path: string_of(input.get("path")),
            count: number_of(metadata.get("count")),
        },
        "edit" => ToolKind::Edit {
            path: text_of(&input["path"]),
            patch: metadata["files"][0].get("patch").and_then(Value::as_str).map(str::to_owned),
        },
        name => ToolKind::Generic {
            name: name.to_owned(),
            input: input
                .as_object()
                .map(|map| map.iter().map(|(key, value)| (key.clone(), primitive(value))).collect())
                .unwrap_or_default(),
        },
    };
    Tool { status, kind }
}

fn primitive(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn message_of(entry: &Value) -> Message {
    if let Some(text) = entry.get("user") {
        return Message::User { text: text_of(text) };
    }
    let assistant = &entry["assistant"];
    let parts = assistant["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .map(|part| match part.get("text") {
                    Some(text) => Part::Text(text_of(text)),
                    None => Part::Tool(tool_of(part)),
                })
                .collect()
        })
        .unwrap_or_default();
    Message::Assistant(Assistant {
        agent: text_of(&assistant["agent"]),
        agent_slot: 0,
        model: text_of(&assistant["model"]),
        parts,
        footer: Footer {
            duration_ms: number_of(assistant.get("duration_ms")),
            error: None,
            interrupted: false,
        },
    })
}

/// The messages of one scenario, as the view draws them.
pub fn scenario_messages(name: &str) -> Vec<Message> {
    let scenarios: Value = serde_json::from_str(SCENARIOS).expect("scenarios parse");
    let scenario = scenarios
        .as_array()
        .and_then(|list| list.iter().find(|item| item["name"] == name))
        .expect("scenario exists");
    if scenario.get("generated").is_some() {
        return long_messages();
    }
    scenario["messages"]
        .as_array()
        .map(|entries| entries.iter().map(message_of).collect())
        .unwrap_or_default()
}

/// The generated conversation of the `long` scenario: 24 question and answer pairs.
fn long_messages() -> Vec<Message> {
    let mut messages = Vec::new();
    for i in 1..=24 {
        messages.push(Message::User {
            text: format!("Question {i}: what does step {i} of the plan change?"),
        });
        messages.push(Message::Assistant(Assistant {
            agent: "build".to_owned(),
            agent_slot: 0,
            model: "fixture/fixture".to_owned(),
            parts: vec![Part::Text(format!(
                "Step {i} changes the parser so that it handles case {i}. It is covered by test {i}."
            ))],
            footer: Footer { duration_ms: Some(800), error: None, interrupted: false },
        }));
    }
    messages
}
