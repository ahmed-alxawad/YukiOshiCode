//! Small wire blocks shared by the message and tool lowering: cache markers, text, tool
//! definitions, tool choice and call IDs.

use serde_json::{Value, json};

use crate::types::{CacheHint, JsonObject, ToolChoice, ToolDefinition};

/// Builds a JSON object from named fields.
pub fn obj<const N: usize>(fields: [(&str, Value); N]) -> JsonObject {
    fields.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}

/// The `cache_control` marker of a hint, when the hint asks for one.
pub fn cache_control(hint: Option<&CacheHint>) -> Option<Value> {
    let hint = hint?;
    if hint.kind != "ephemeral" && hint.kind != "persistent" {
        return None;
    }
    let mut marker = obj([("type", json!("ephemeral"))]);
    if let Some(ttl) = &hint.ttl {
        marker.insert("ttl".to_owned(), json!(ttl));
    }
    Some(Value::Object(marker))
}

/// Adds the cache marker of a hint to a block, when there is one.
pub fn put_cache(block: &mut JsonObject, hint: Option<&CacheHint>) {
    if let Some(marker) = cache_control(hint) {
        block.insert("cache_control".to_owned(), marker);
    }
}

pub fn text_block(text: &str, hint: Option<&CacheHint>) -> Value {
    let mut block = obj([("type", json!("text")), ("text", json!(text))]);
    put_cache(&mut block, hint);
    Value::Object(block)
}

/// Tool call IDs travel with characters Anthropic accepts. Each other UTF-16 unit becomes
/// one `_`, as the TypeScript code counts them.
pub fn scrub_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            for _ in 0..ch.len_utf16() {
                out.push('_');
            }
        }
    }
    out
}

/// A tool as the body declares it.
pub fn tool(definition: &ToolDefinition) -> Value {
    let mut block = obj([
        ("name", json!(definition.name)),
        ("description", json!(definition.description)),
        ("input_schema", Value::Object(definition.input_schema.clone())),
    ]);
    put_cache(&mut block, definition.cache.as_ref());
    Value::Object(block)
}

/// The tool choice in wire shape. `none` takes no parallel-use flag.
pub fn tool_choice(choice: &ToolChoice) -> Value {
    let mut block = match choice {
        ToolChoice::Auto { .. } => obj([("type", json!("auto"))]),
        ToolChoice::None { .. } => return json!({ "type": "none" }),
        ToolChoice::Required { .. } => obj([("type", json!("any"))]),
        ToolChoice::Tool { name, .. } => obj([("type", json!("tool")), ("name", json!(name))]),
    };
    if let Some(parallel) = choice.disable_parallel_tool_use() {
        block.insert("disable_parallel_tool_use".to_owned(), json!(parallel));
    }
    Value::Object(block)
}
