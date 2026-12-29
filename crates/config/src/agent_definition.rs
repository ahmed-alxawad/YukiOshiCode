//! One agent definition, whatever its source (a markdown file, a Claude agent file or a `--agents` value), turned into
//! the agent schema. Port of `packages/core/src/config/agent-definition.ts` (`fromFields`) for the parts the trust
//! fingerprint and the loader use. Notes for warnings are not produced here.

use serde_json::{Map, Value};

use crate::agent_tools;
use crate::legacy;
use crate::markdown;
use crate::normalize::parse_short_model;
use crate::schema::{self, Schema};

/// Agent names that inherit the parent model, so the definition keeps no model of its own.
const INHERIT_MODELS: &[&str] = &["inherit", "sonnet", "opus", "haiku"];

/// Fields only the current schema understands. A definition that uses any of them is read as current, whatever else
/// it contains.
const NATIVE_KEYS: &[&str] = &["permissions", "request", "system", "disabled"];

/// The outcome of one definition: an agent in the current shape, or a definition that is refused.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Agent(Map<String, Value>),
    Rejected,
}

fn is_inherit(model: &str) -> bool {
    INHERIT_MODELS.contains(&model.trim().to_lowercase().as_str())
}

/// Reads one definition. `claude` marks a file from a `.claude` folder, whose hooks do not apply here.
pub fn from_fields(name: &str, data: &Map<String, Value>, body: &str, claude: bool) -> Outcome {
    let mut data = claude_style(data);
    if data.get("model").and_then(Value::as_str).is_some_and(is_inherit) {
        data.remove("model");
    }
    if claude {
        data.remove("hooks");
    }
    let known = known_agent_keys();
    let unsupported = data.keys().any(|key| !known.iter().any(|name| name == key));
    let native = NATIVE_KEYS.iter().any(|key| data.contains_key(*key));
    let agent = if unsupported && !native {
        legacy::migrated_definition(name, &data, body)
    } else {
        native_definition(data, body)
    };
    match agent {
        Some(mut agent) => {
            rename_permissions(&mut agent);
            Outcome::Agent(agent)
        }
        None => Outcome::Rejected,
    }
}

/// Maps the Claude-style fields onto the permission record and the turn limit. The allow-list, `disallowedTools` and
/// `permissionMode` become one ordered permission record, and `maxTurns` becomes `steps` unless `steps` is given.
fn claude_style(data: &Map<String, Value>) -> Map<String, Value> {
    let mut next = data.clone();
    if let Some(permission) = agent_tools::permission_from_frontmatter(data) {
        next.insert("permission".into(), Value::Object(permission));
        if data.get("tools").is_some_and(|tools| tools.is_string() || tools.is_array()) {
            next.remove("tools");
        }
        next.remove("disallowedTools");
        next.remove("permissionMode");
    }
    if let Some(turns) = data.get("maxTurns") {
        if !next.contains_key("steps") {
            next.insert("steps".into(), turns.clone());
        }
        next.remove("maxTurns");
    }
    next
}

/// The names of the current agent schema, plus `name` and `variant`, which the definition may carry as well.
fn known_agent_keys() -> Vec<String> {
    let mut names = vec!["name".to_string(), "variant".to_string()];
    if let Some(schema) = Schema::agent() {
        names.extend(schema.property_names());
    }
    names
}

/// A current-shape definition: the legacy variant is joined to the model, the body becomes the system prompt, and
/// the result must pass the agent schema. The model text is read as the schema reads it.
fn native_definition(mut data: Map<String, Value>, body: &str) -> Option<Map<String, Value>> {
    markdown::join_legacy_variant(&mut data);
    data.insert("system".into(), Value::String(body.into()));
    let schema = Schema::agent()?;
    let mut agent: Map<String, Value> = data;
    if let Some(text) = agent.get("model").and_then(Value::as_str) {
        let selection = parse_short_model(text)?;
        agent.insert("model".into(), Value::Object(selection));
    }
    let root = schema.setting_root()?;
    let Value::Object(mut stripped) = schema.strip_to(root, &Value::Object(agent)) else {
        return None;
    };
    schema::drop_caught_color(schema, &mut stripped);
    schema.accepts_root(&Value::Object(stripped.clone())).then_some(stripped)
}

/// Native rules may still name the media tools by their old experimental names.
fn rename_permissions(agent: &mut Map<String, Value>) {
    let Some(rules) = agent.get_mut("permissions").and_then(Value::as_array_mut) else {
        return;
    };
    for rule in rules.iter_mut() {
        if let Some(action) = rule.get("action").and_then(Value::as_str).map(legacy::renamed_tool) {
            rule["action"] = Value::String(action);
        }
    }
}
