//! The `native` options this protocol reads. Each is checked and written in the wire shape.

use serde_json::{Value, json};

use crate::error::AiError;
use crate::types::JsonObject;

use super::errors::invalid_option;

const CONTEXT_EDIT: &str = "compact_20260112";
const MIN_COMPACTION_TRIGGER: i64 = 50_000;

/// What the caller set in `native`, checked. Pass-through fields go to the top level as written.
#[derive(Debug, Default)]
pub struct Options {
    /// Wire-shape thinking, `None` when unset.
    pub thinking: Option<Value>,
    /// `effort`, else `output_config.effort`.
    pub effort: Option<String>,
    /// `output_config.format`, the JSON output schema.
    pub output_format: Option<Value>,
    /// The `context_management` body, when the caller asked for compaction.
    pub context_management: Option<Value>,
    /// Top-level fields the body takes unchanged.
    pub passthrough: JsonObject,
}

/// Reads and checks the protocol's options from a request's `native` map.
pub fn parse(native: Option<&JsonObject>) -> Result<Options, AiError> {
    let empty = JsonObject::new();
    let native = native.unwrap_or(&empty);
    let get = |key: &str| native.get(key).filter(|value| !value.is_null());
    let mut options = Options {
        thinking: get("thinking").map(parse_thinking).transpose()?,
        context_management: get("contextManagement").map(context_management).transpose()?,
        ..Options::default()
    };
    let output_config = first(get("output_config"), get("outputConfig"))
        .map(output_config)
        .transpose()?
        .unwrap_or_default();
    let effort = get("effort").map(|value| text(value, "effort")).transpose()?;
    options.effort = effort.or(output_config.effort);
    options.output_format = output_config.format;
    pass_through(&mut options.passthrough, &get)?;
    Ok(options)
}

fn first<'a>(primary: Option<&'a Value>, fallback: Option<&'a Value>) -> Option<&'a Value> {
    primary.or(fallback)
}

fn text(value: &Value, path: &str) -> Result<String, AiError> {
    value.as_str().map(str::to_owned).ok_or_else(|| invalid_option(path, "must be a string"))
}

fn object<'a>(value: &'a Value, path: &str) -> Result<&'a JsonObject, AiError> {
    value.as_object().ok_or_else(|| invalid_option(path, "must be an object"))
}

/// Copies the top-level fields the body takes unchanged, checking the ones with a known shape.
fn pass_through<'a>(
    out: &mut JsonObject,
    get: &impl Fn(&str) -> Option<&'a Value>,
) -> Result<(), AiError> {
    let service_tier = first(get("service_tier"), get("serviceTier"));
    if let Some(value) = service_tier {
        out.insert("service_tier".to_owned(), Value::String(text(value, "service_tier")?));
    }
    if let Some(value) = get("speed") {
        out.insert("speed".to_owned(), Value::String(text(value, "speed")?));
    }
    if let Some(value) = get("metadata") {
        metadata(value)?;
        out.insert("metadata".to_owned(), value.clone());
    }
    if let Some(value) = get("container") {
        container(value)?;
        out.insert("container".to_owned(), value.clone());
    }
    if let Some(value) = first(get("inference_geo"), get("inferenceGeo")) {
        out.insert("inference_geo".to_owned(), Value::String(text(value, "inference_geo")?));
    }
    if let Some(value) = first(get("cache_control"), get("cacheControl")) {
        out.insert("cache_control".to_owned(), cache_control(value)?);
    }
    Ok(())
}

fn metadata(value: &Value) -> Result<(), AiError> {
    let fields = object(value, "metadata")?;
    match fields.get("user_id") {
        None | Some(Value::Null) => Ok(()),
        Some(user) => text(user, "metadata.user_id").map(|_| ()),
    }
}

fn container(value: &Value) -> Result<(), AiError> {
    if value.is_string() {
        return Ok(());
    }
    let fields = object(value, "container")?;
    if let Some(id) = fields.get("id").filter(|id| !id.is_null()) {
        text(id, "container.id")?;
    }
    match fields.get("skills") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Array(_)) => Ok(()),
        Some(_) => Err(invalid_option("container.skills", "must be an array")),
    }
}

/// `cache_control` as the body takes it: an `ephemeral` marker with an optional `ttl`.
fn cache_control(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "cache_control")?;
    if fields.get("type").and_then(Value::as_str) != Some("ephemeral") {
        return Err(invalid_option("cache_control.type", "must be \"ephemeral\""));
    }
    if let Some(ttl) = fields.get("ttl") {
        text(ttl, "cache_control.ttl")?;
    }
    Ok(value.clone())
}

/// Thinking in wire shape. A budget given as `budgetTokens` or `budget_tokens` is written as
/// `budget_tokens`; `disabled` and `between_tools` keep only their type.
fn parse_thinking(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "thinking")?;
    let kind = fields
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_option("thinking.type", "is required"))?;
    let mut out = JsonObject::new();
    out.insert("type".to_owned(), Value::String(kind.to_owned()));
    match kind {
        "enabled" => {
            let budget =
                fields.get("budgetTokens").or_else(|| fields.get("budget_tokens")).ok_or_else(
                    || invalid_option("thinking", "budgetTokens is required when type is enabled"),
                )?;
            let budget = budget
                .as_i64()
                .ok_or_else(|| invalid_option("thinking.budgetTokens", "must be an integer"))?;
            out.insert("budget_tokens".to_owned(), json!(budget));
        }
        "adaptive" => {}
        "disabled" | "between_tools" => return Ok(Value::Object(out)),
        _ => return Err(invalid_option("thinking.type", "must be enabled, adaptive or disabled")),
    }
    if let Some(display) = fields.get("display") {
        out.insert("display".to_owned(), Value::String(text(display, "thinking.display")?));
    }
    if let Some(binding) = fields.get("block_binding") {
        out.insert("block_binding".to_owned(), block_binding(binding)?);
    }
    Ok(Value::Object(out))
}

fn block_binding(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "thinking.block_binding")?;
    if let Some(mode) = fields.get("prefix_mismatch_behavior") {
        text(mode, "thinking.block_binding.prefix_mismatch_behavior")?;
    }
    Ok(value.clone())
}

/// `contextManagement`: compaction edits in wire shape.
fn context_management(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "contextManagement")?;
    let edits = fields
        .get("edits")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid_option("contextManagement.edits", "must be an array"))?;
    let edits = edits.iter().map(context_edit).collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "edits": edits }))
}

fn context_edit(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "contextManagement.edits")?;
    if fields.get("type").and_then(Value::as_str) != Some(CONTEXT_EDIT) {
        return Err(invalid_option("contextManagement.edits.type", "must be compact_20260112"));
    }
    let mut out = JsonObject::new();
    out.insert("type".to_owned(), json!(CONTEXT_EDIT));
    if let Some(trigger) = fields.get("trigger") {
        out.insert("trigger".to_owned(), compaction_trigger(trigger)?);
    }
    if let Some(pause) = fields.get("pauseAfterCompaction") {
        let flag = pause.as_bool().ok_or_else(|| {
            invalid_option("contextManagement.pauseAfterCompaction", "must be a boolean")
        })?;
        out.insert("pause_after_compaction".to_owned(), json!(flag));
    }
    if let Some(instructions) = fields.get("instructions") {
        out.insert(
            "instructions".to_owned(),
            Value::String(text(instructions, "contextManagement.instructions")?),
        );
    }
    Ok(Value::Object(out))
}

fn compaction_trigger(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "contextManagement.trigger")?;
    if fields.get("type").and_then(Value::as_str) != Some("input_tokens") {
        return Err(invalid_option("contextManagement.trigger.type", "must be input_tokens"));
    }
    let amount = fields
        .get("value")
        .and_then(Value::as_i64)
        .filter(|amount| *amount >= MIN_COMPACTION_TRIGGER)
        .ok_or_else(|| {
            invalid_option(
                "contextManagement.trigger.value",
                "must be an integer of at least 50000",
            )
        })?;
    Ok(json!({ "type": "input_tokens", "value": amount }))
}

#[derive(Default)]
struct OutputConfig {
    effort: Option<String>,
    format: Option<Value>,
}

/// `output_config`: the effort and the JSON output format.
fn output_config(value: &Value) -> Result<OutputConfig, AiError> {
    let fields = object(value, "output_config")?;
    let effort = fields
        .get("effort")
        .filter(|v| !v.is_null())
        .map(|effort| text(effort, "output_config.effort"))
        .transpose()?;
    let format = fields.get("format").filter(|v| !v.is_null()).map(json_schema).transpose()?;
    Ok(OutputConfig { effort, format })
}

fn json_schema(value: &Value) -> Result<Value, AiError> {
    let fields = object(value, "output_config.format")?;
    if fields.get("type").and_then(Value::as_str) != Some("json_schema") {
        return Err(invalid_option("output_config.format.type", "must be json_schema"));
    }
    object(
        fields
            .get("schema")
            .ok_or_else(|| invalid_option("output_config.format.schema", "is required"))?,
        "output_config.format.schema",
    )?;
    Ok(value.clone())
}
