//! Agents for one run, given with `--agents` as inline JSON or as a file path. Each entry needs a non-empty `prompt`;
//! the rest is the same field set as a markdown agent. The checked JSON is what the run's own server receives.
//!
//! Each agent is checked against the agent schema, after the Claude-style fields are mapped. A legacy-shaped agent is
//! refused, since its translation is not ported.

use std::path::Path;

use serde_json::{Map, Value};

use crate::agent_tools::{INHERIT_MODELS, permission_from_frontmatter};
use crate::error::ConfigError;
use crate::markdown::join_legacy_variant;
use crate::paths;
use crate::schema::{Schema, drop_caught_color};

/// The largest accepted `--agents` value, in bytes.
pub const MAX_BYTES: usize = 64 * 1024;

/// Reads `--agents` (inline JSON or a file path), checks it, and returns the JSON text to pass on.
pub fn parse_session_agents(value: &str, cwd: &Path) -> Result<String, ConfigError> {
    let text = if value.trim_start_matches(|c: char| c.is_whitespace()).starts_with('{') {
        value.trim().to_string()
    } else {
        read_agents_file(value, cwd)?
    };
    if text.len() > MAX_BYTES {
        return Err(refused("JSON is larger than 64 KB"));
    }
    let parsed: Value =
        serde_json::from_str(&text).map_err(|error| refused(&format!("invalid JSON ({error})")))?;
    let Value::Object(entries) = parsed else {
        return Err(refused("expected a JSON object mapping agent names to definitions"));
    };
    for (name, outcome) in outcomes(&entries) {
        if let Outcome::Rejected(reason) = outcome {
            return Err(refused(&format!("agent \"{name}\" is not valid: {reason}")));
        }
    }
    serde_json::to_string(&Value::Object(entries)).map_err(|error| refused(&error.to_string()))
}

fn read_agents_file(value: &str, cwd: &Path) -> Result<String, ConfigError> {
    let file = paths::lexical_resolve(cwd, value);
    let metadata = match std::fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => {
            return Err(refused(&format!(
                "\"{value}\" is neither a JSON object nor a readable file"
            )));
        }
    };
    if metadata.len() > MAX_BYTES as u64 {
        return Err(refused(&format!("{} is larger than 64 KB", file.display())));
    }
    std::fs::read_to_string(&file).map_err(|source| ConfigError::io(&file, source))
}

/// What the loader makes of one session agent.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The agent, as the same field set the markdown loader reads it.
    Agent(Value),
    /// Refused, with the reason shown to the user.
    Rejected(String),
}

/// Every entry of the `--agents` object with its outcome, in the order the entries were written.
pub fn outcomes(entries: &Map<String, Value>) -> Vec<(String, Outcome)> {
    entries.iter().map(|(name, value)| (name.clone(), agent_outcome(value))).collect()
}

/// Turns one session agent into an agent definition, the same way the TypeScript loader does: the Claude-style
/// fields are mapped first, then the agent schema decides. A legacy-shaped agent is refused, because its translation
/// is not ported.
pub fn agent_outcome(value: &Value) -> Outcome {
    let Some(entry) = value.as_object() else {
        return Outcome::Rejected("must be an object".to_string());
    };
    let prompt = entry.get("prompt").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if prompt.is_empty() {
        return Outcome::Rejected("needs a non-empty \"prompt\" (the system prompt)".to_string());
    }
    let mut data = entry.clone();
    data.remove("prompt");
    map_claude_fields(&mut data);
    let Some(schema) = Schema::agent() else {
        return Outcome::Rejected("the agent schema could not be read".to_string());
    };
    drop_caught_color(schema, &mut data);
    if is_legacy_shape(&data, schema) {
        return Outcome::Rejected(
            "uses the legacy agent shape, which this loader does not read".to_string(),
        );
    }
    join_legacy_variant(&mut data);
    data.insert("system".to_string(), Value::String(prompt.to_string()));
    let agent = Value::Object(data);
    if schema.accepts_root(&agent) {
        Outcome::Agent(agent)
    } else {
        Outcome::Rejected("does not match the agent schema".to_string())
    }
}

/// Claude-style frontmatter: an allow-list becomes an ordered permission record, and maxTurns becomes steps. A model
/// alias of Claude means "inherit the parent model", so the field is dropped.
fn map_claude_fields(data: &mut Map<String, Value>) {
    if let Some(permission) = permission_from_frontmatter(data) {
        data.insert("permission".to_string(), Value::Object(permission));
        if data.get("tools").is_some_and(|tools| tools.is_string() || tools.is_array()) {
            data.remove("tools");
        }
        data.remove("disallowedTools");
        data.remove("permissionMode");
    }
    if let Some(turns) = data.remove("maxTurns") {
        data.entry("steps".to_string()).or_insert(turns);
    }
    let inherits = data
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|model| INHERIT_MODELS.contains(&model.trim().to_lowercase().as_str()));
    if inherits {
        data.remove("model");
    }
}

/// A definition is legacy when it has a key the agent schema does not know, and no key that only the native shape has.
fn is_legacy_shape(data: &Map<String, Value>, schema: &Schema) -> bool {
    let known = schema.property_names();
    let unsupported =
        data.keys().any(|key| key != "name" && key != "variant" && !known.contains(key));
    let native = NATIVE_ONLY.iter().any(|key| data.contains_key(*key));
    unsupported && !native
}

/// Keys only the native agent shape has. A definition that uses one of them is never read as legacy.
const NATIVE_ONLY: &[&str] = &["permissions", "request", "system", "disabled"];

fn refused(reason: &str) -> ConfigError {
    ConfigError::Session(format!("--agents: {reason}"))
}
