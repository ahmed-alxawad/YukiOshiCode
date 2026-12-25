//! Reads the parts of the ACP messages that the backend uses. Everything else is ignored, and
//! a missing or odd field never makes the reader fail.

use serde_json::Value;
use yukioshi_agent_protocol::{ModelInfo, ModelSize};

pub const PROTOCOL_VERSION: u64 = 1;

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
    })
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
/// The ids of the modes that a session answer offers.
pub fn offered_modes(result: &Value) -> Vec<String> {
    result
        .pointer("/modes/availableModes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|mode| mode.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// Whether an answer names the mode as the current one.
pub fn names_current_mode(result: &Value, mode: &str) -> bool {
    result.get("currentModeId").and_then(Value::as_str) == Some(mode)
}

pub fn current_model(config_options: &Value) -> Option<String> {
    config_options
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some("model"))?
        .get("currentValue")?
        .as_str()
        .map(str::to_string)
}
