//! Tool input schemas as each model family accepts them.

use serde_json::{Map, Value, json};

use crate::protocol::Protocol;
use crate::types::{JsonObject, Model, ToolEntry};

#[derive(Clone, Copy)]
pub(super) enum Rules {
    Gemini,
    Moonshot,
    Root,
}

impl Rules {
    /// The model's own setting wins, then the protocol's default, then the model name.
    pub(super) fn of(protocol: &dyn Protocol, model: &Model) -> Self {
        let chosen = model
            .compatibility
            .as_ref()
            .and_then(|c| c.sanitizer.as_deref())
            .or_else(|| protocol.sanitizer())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                let id = model.id.to_ascii_lowercase();
                if id.contains("gemini") {
                    "gemini".to_owned()
                } else if id.contains("kimi") {
                    "moonshot".to_owned()
                } else {
                    "none".to_owned()
                }
            });
        match chosen.as_str() {
            "gemini" => Self::Gemini,
            "moonshot" => Self::Moonshot,
            _ => Self::Root,
        }
    }

    pub(super) fn apply(self, tools: &mut [ToolEntry]) {
        for tool in tools {
            match tool {
                ToolEntry::Tool(tool) => {
                    let schema = object_root(std::mem::take(&mut tool.input_schema));
                    tool.input_schema = match self {
                        Self::Gemini => as_object(gemini(Value::Object(schema))),
                        Self::Moonshot => as_object(moonshot(&Value::Object(schema))),
                        Self::Root => schema,
                    };
                }
                ToolEntry::Namespace { tools, .. } => self.apply(tools),
            }
        }
    }
}

fn as_object(value: Value) -> JsonObject {
    match value {
        Value::Object(object) => object,
        _ => JsonObject::new(),
    }
}

// Tool arguments are always an object, and most providers require the root to say so.
fn object_root(mut schema: JsonObject) -> JsonObject {
    let kind = schema.get("type");
    let not_null = schema.get("not") == Some(&json!({ "type": "null" }));
    let drop_key = if (kind.is_none() || kind == Some(&json!("object"))) && not_null {
        Some("not")
    } else if kind.is_some() {
        return schema;
    } else if schema
        .get("anyOf")
        .and_then(Value::as_array)
        .is_some_and(|branches| branches.iter().any(|b| *b == json!({ "type": "object" })))
    {
        Some("anyOf")
    } else {
        None
    };
    if let Some(key) = drop_key {
        schema.shift_remove(key);
    }
    let mut root = Map::new();
    root.insert("type".to_owned(), json!("object"));
    root.extend(schema);
    root
}

const SCHEMA_MAPS: [&str; 6] =
    ["properties", "patternProperties", "$defs", "definitions", "dependentSchemas", "dependencies"];
const VALUES: [&str; 5] = ["const", "default", "enum", "examples", "dependentRequired"];

fn map_values(map: Map<String, Value>, mut f: impl FnMut(&str, Value) -> Value) -> Value {
    Value::Object(
        map.into_iter()
            .map(|(key, value)| {
                let value = f(&key, value);
                (key, value)
            })
            .collect(),
    )
}

// Gemini takes standard JSON Schema but rejects a few shapes published tool schemas contain.
fn gemini_node(schema: Value) -> Value {
    let object = match schema {
        Value::Array(items) => return Value::Array(items.into_iter().map(gemini_node).collect()),
        Value::Object(object) => object,
        other => return other,
    };
    let properties = object.get("properties").and_then(Value::as_object).cloned();
    let minimum = object.get("minimum").filter(|v| v.is_number()).cloned();
    let maximum = object.get("maximum").filter(|v| v.is_number()).cloned();
    let above = object.get("exclusiveMinimum") == Some(&Value::Bool(true));
    let below = object.get("exclusiveMaximum") == Some(&Value::Bool(true));
    let tuple = object.get("items").is_some_and(Value::is_array);
    let mut out = Map::new();
    for (key, value) in object {
        let k = key.as_str();
        if VALUES.contains(&k) {
            out.insert(key, value);
            continue;
        }
        match (k, value) {
            (_, Value::Object(map)) if SCHEMA_MAPS.contains(&k) => {
                out.insert(key, map_values(map, |_, v| gemini_node(v)));
            }
            // `required` may only name declared properties.
            ("required", Value::Array(names)) if properties.is_some() => {
                let names = names
                    .into_iter()
                    .filter(|n| {
                        n.as_str()
                            .is_some_and(|n| properties.as_ref().is_some_and(|p| p.contains_key(n)))
                    })
                    .collect();
                out.insert(key, Value::Array(names));
            }
            // Draft-04 boolean exclusive bounds become the numeric form.
            ("exclusiveMinimum", Value::Bool(on)) => {
                if let (true, Some(bound)) = (on, &minimum) {
                    out.insert(key, bound.clone());
                }
            }
            ("exclusiveMaximum", Value::Bool(on)) => {
                if let (true, Some(bound)) = (on, &maximum) {
                    out.insert(key, bound.clone());
                }
            }
            ("minimum", _) if above => {}
            ("maximum", _) if below => {}
            // Draft-07 tuples become `prefixItems` plus `items`.
            ("items", Value::Array(items)) => {
                out.insert(
                    "prefixItems".to_owned(),
                    Value::Array(items.into_iter().map(gemini_node).collect()),
                );
            }
            ("additionalItems", value) if tuple => {
                out.insert("items".to_owned(), gemini_node(value));
            }
            (_, value) => {
                out.insert(key, gemini_node(value));
            }
        }
    }
    Value::Object(out)
}

// Gemini accepts a recursive `$ref` only through an optional property or a possibly empty array.
fn cut_loops(schema: Value, target: &str, safe: bool) -> Value {
    let object = match schema {
        Value::Array(items) => {
            return Value::Array(
                items.into_iter().map(|item| cut_loops(item, target, safe)).collect(),
            );
        }
        Value::Object(object) => object,
        other => return other,
    };
    if !safe && object.get("$ref").and_then(Value::as_str) == Some(target) {
        return Value::Object(Map::new());
    }
    let required: Vec<Value> =
        object.get("required").and_then(Value::as_array).cloned().unwrap_or_default();
    let empty_allowed = object.get("minItems").and_then(Value::as_f64).unwrap_or(0.0) <= 0.0;
    map_values(object, |key, value| {
        if VALUES.contains(&key) {
            return value;
        }
        match value {
            value if key == "items" => cut_loops(value, target, safe || empty_allowed),
            Value::Object(map) if key == "properties" => map_values(map, |name, child| {
                let optional = !required.iter().any(|r| r == name);
                cut_loops(child, target, safe || optional)
            }),
            Value::Object(map) if SCHEMA_MAPS.contains(&key) => {
                map_values(map, |_, child| cut_loops(child, target, safe))
            }
            value => cut_loops(value, target, safe),
        }
    })
}

fn gemini(schema: Value) -> Value {
    let normalized = match gemini_node(schema) {
        Value::Object(object) => object,
        _ => return Value::Object(Map::new()),
    };
    let with_defs = map_values(normalized, |key, value| match value {
        Value::Object(defs) if key == "$defs" || key == "definitions" => {
            map_values(defs, |name, def| cut_loops(def, &format!("#/{key}/{name}"), false))
        }
        value => value,
    });
    cut_loops(with_defs, "#", false)
}

fn js_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Array(_) => "array",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Object(_) => "object",
    }
}

// Moonshot rejects an `enum` without a sibling `type`.
fn enum_type(values: &[Value]) -> Option<Value> {
    let mut types: Vec<&str> = Vec::new();
    for value in values {
        if !types.contains(&js_type(value)) {
            types.push(js_type(value));
        }
    }
    match types.as_slice() {
        [one] => Some(json!(one)),
        [a, b] if *a == "null" => Some(json!([b, "null"])),
        [a, b] if *b == "null" => Some(json!([a, "null"])),
        _ => None,
    }
}

fn tuple_items(items: Vec<&Value>) -> Value {
    let mut projected: Vec<Value> = items.into_iter().map(moonshot).collect();
    match projected.len() {
        0 => json!({}),
        1 => projected.remove(0),
        _ => json!({ "anyOf": projected }),
    }
}

fn moonshot(schema: &Value) -> Value {
    let object = match schema {
        Value::Array(items) => return Value::Array(items.iter().map(moonshot).collect()),
        Value::Object(object) => object,
        other => return other.clone(),
    };
    if let Some(Value::String(reference)) = object.get("$ref") {
        return json!({ "$ref": reference });
    }
    let mut out = Map::new();
    if !object.contains_key("type")
        && let Some(kind) =
            object.get("enum").and_then(Value::as_array).and_then(|values| enum_type(values))
    {
        out.insert("type".to_owned(), kind);
    }
    for (key, value) in object {
        let k = key.as_str();
        match value {
            value if VALUES.contains(&k) => {
                out.insert(key.clone(), value.clone());
            }
            Value::Object(map) if SCHEMA_MAPS.contains(&k) => {
                out.insert(key.clone(), map_values(map.clone(), |_, v| moonshot(&v)));
            }
            _ if k == "items" && object.get("prefixItems").is_some_and(Value::is_array) => {}
            Value::Array(items) if k == "items" => {
                out.insert(key.clone(), tuple_items(items.iter().collect()));
            }
            Value::Array(prefix) if k == "prefixItems" => {
                let rest: Vec<&Value> = match object.get("items") {
                    Some(item @ Value::Object(_)) => vec![item],
                    Some(Value::Array(items)) => items.iter().collect(),
                    _ => Vec::new(),
                };
                let all = prefix.iter().chain(rest).collect();
                out.insert("items".to_owned(), tuple_items(all));
            }
            _ if k == "prefixItems" => {
                if !object.contains_key("items") {
                    out.insert("items".to_owned(), json!({}));
                }
            }
            _ if k == "unevaluatedItems" => {}
            value => {
                out.insert(key.clone(), moonshot(value));
            }
        }
    }
    Value::Object(out)
}
