//! Reads the parts of the ACP messages that the backend uses. Everything else is ignored, and
//! a missing or odd field never makes the reader fail.

use std::path::Path;

use serde_json::Value;
use yukioshi_agent_protocol::{ModelInfo, ModelSize, SessionSummary};

pub const PROTOCOL_VERSION: u64 = 1;
/// Longest title of a listed session, in characters.
const TITLE_CHARS: usize = 80;

/// Shortens text the agent sent before it is shown or put in an error. Counts characters.
pub fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// What the agent said it can do in its `initialize` answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    /// `session/load` restores a session and replays its history.
    pub load: bool,
    /// `session/resume` reopens a session without replay.
    pub resume: bool,
    /// `session/list` lists the sessions of a folder.
    pub list: bool,
}

/// Reads the `initialize` answer. Fails when the agent speaks another protocol version.
pub fn caps_from_initialize(result: &Value) -> Result<Caps, String> {
    let version = result.get("protocolVersion").and_then(Value::as_u64);
    if version != Some(PROTOCOL_VERSION) {
        return Err(format!(
            "the agent speaks ACP version {}, the backend speaks {PROTOCOL_VERSION}",
            version.map_or_else(|| "unknown".to_string(), |v| v.to_string())
        ));
    }
    let agent = result.get("agentCapabilities");
    Ok(Caps {
        load: agent
            .and_then(|caps| caps.get("loadSession"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        resume: agent
            .and_then(|caps| caps.get("sessionCapabilities"))
            .and_then(|session| session.get("resume"))
            .is_some(),
        list: agent
            .and_then(|caps| caps.get("sessionCapabilities"))
            .and_then(|session| session.get("list"))
            .is_some(),
    })
}

/// Reads a `session/list` answer: the sessions whose folder is `folder`. The time is not read,
/// because ACP does not fix its format; the order is the agent's.
pub fn sessions_from_acp_list(result: &Value, folder: &Path) -> Vec<SessionSummary> {
    let sessions = result.get("sessions").and_then(Value::as_array).map(Vec::as_slice);
    sessions
        .unwrap_or_default()
        .iter()
        .filter(|session| session.get("cwd").and_then(Value::as_str).map(Path::new) == Some(folder))
        .filter_map(|session| {
            let id = session.get("sessionId")?.as_str()?.to_string();
            let title = session
                .get("title")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(|text| clip(text, TITLE_CHARS));
            Some(SessionSummary { id, title, updated: None, possibly_in_use: false })
        })
        .collect()
}

/// The model choices of the `model` config option. Groups are read one level deep.
pub fn models_from_config(config_options: &Value) -> Vec<ModelInfo> {
    let mut models = Vec::new();
    for option in config_options.as_array().into_iter().flatten() {
        if option.get("id").and_then(Value::as_str) != Some("model") {
            continue;
        }
        collect_models(option.get("options"), &mut models);
    }
    models
}

fn collect_models(options: Option<&Value>, models: &mut Vec<ModelInfo>) {
    for entry in options.and_then(Value::as_array).into_iter().flatten() {
        if let Some(group) = entry.get("options") {
            collect_models(Some(group), models);
            continue;
        }
        let Some(id) = entry.get("value").and_then(Value::as_str) else {
            continue;
        };
        if models.iter().any(|known| known.id == id) {
            continue;
        }
        models.push(ModelInfo {
            id: id.to_string(),
            name: entry.get("name").and_then(Value::as_str).map(str::to_string),
            size: ModelSize::default(),
            efforts: Vec::new(),
        });
    }
}

/// The model the agent uses now, from the `model` config option.
pub fn current_model(config_options: &Value) -> Option<String> {
    current_value(config_options, "model")
}

/// The value that the option with this id is set to now.
pub fn current_value(config_options: &Value, id: &str) -> Option<String> {
    option_with_id(config_options, id)?.get("currentValue")?.as_str().map(str::to_string)
}

/// Whether the option with this id offers the value, in its list or in one of its groups.
pub fn offers_value(config_options: &Value, id: &str, value: &str) -> bool {
    option_with_id(config_options, id)
        .and_then(|option| option.get("options"))
        .is_some_and(|options| lists_value(options, value))
}

fn option_with_id<'a>(config_options: &'a Value, id: &str) -> Option<&'a Value> {
    config_options
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some(id))
}

fn lists_value(options: &Value, value: &str) -> bool {
    options.as_array().into_iter().flatten().any(|entry| {
        entry.get("value").and_then(Value::as_str) == Some(value)
            || entry.get("options").is_some_and(|group| lists_value(group, value))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn list_is_offered_only_when_the_agent_says_so() {
        let with = json!({"protocolVersion": 1, "agentCapabilities": {
            "sessionCapabilities": {"list": {}}}});
        let without = json!({"protocolVersion": 1, "agentCapabilities": {}});
        assert!(caps_from_initialize(&with).unwrap().list);
        assert!(!caps_from_initialize(&without).unwrap().list);
    }

    #[test]
    fn an_acp_list_keeps_only_the_sessions_of_this_folder() {
        let folder = Path::new("/work/a");
        let result = json!({"sessions": [
            {"sessionId": "s1", "cwd": "/work/a", "title": "first"},
            {"sessionId": "s2", "cwd": "/work/a"},
            {"sessionId": "s3", "cwd": "/work/b", "title": "elsewhere"},
        ]});
        let found = sessions_from_acp_list(&result, folder);
        assert_eq!(
            found,
            vec![
                SessionSummary {
                    id: "s1".into(),
                    title: Some("first".into()),
                    updated: None,
                    possibly_in_use: false
                },
                SessionSummary {
                    id: "s2".into(),
                    title: None,
                    updated: None,
                    possibly_in_use: false
                },
            ]
        );
    }
}
