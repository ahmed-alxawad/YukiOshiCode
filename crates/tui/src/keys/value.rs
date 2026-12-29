//! Decodes the JSON value of one keybind override into binding items. The shapes
//! follow the TypeScript schema: `false` or `"none"` disables, a key string, a key
//! stroke object, a binding object `{ key, event, ... }`, or an array of those.

use serde_json::{Map, Value};

use super::error::KeyError;
use super::stroke::Event;

/// The key of one binding item before parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyInput {
    /// A key string that may hold commas, aliases, and the `<leader>` token.
    Text(String),
    /// A key stroke object; its name is not parsed again.
    Stroke { name: String, mods: crate::keys::stroke::Mods },
}

/// One binding item of an override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingSpec {
    pub key: KeyInput,
    pub event: Event,
}

/// The decoded value of one command: disabled, or a list of items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingValue {
    Disabled,
    Items(Vec<BindingSpec>),
}

/// Decodes the value of `name`. Unknown names are the caller's concern.
pub fn decode(name: &str, value: &Value) -> Result<BindingValue, KeyError> {
    let invalid = || KeyError::InvalidValue { name: name.to_owned() };
    match value {
        Value::Bool(false) => Ok(BindingValue::Disabled),
        Value::String(text) if text == "none" => Ok(BindingValue::Disabled),
        Value::String(_) | Value::Object(_) => {
            Ok(BindingValue::Items(vec![item(value).ok_or_else(invalid)?]))
        }
        Value::Array(list) => {
            let mut items = Vec::with_capacity(list.len());
            for entry in list {
                // "none" inside an array disables that entry only.
                if entry.as_str() == Some("none") {
                    continue;
                }
                items.push(item(entry).ok_or_else(invalid)?);
            }
            Ok(BindingValue::Items(items))
        }
        _ => Err(invalid()),
    }
}

fn item(value: &Value) -> Option<BindingSpec> {
    match value {
        Value::String(text) => {
            Some(BindingSpec { key: KeyInput::Text(text.clone()), event: Event::Press })
        }
        Value::Object(map) if map.contains_key("key") => binding_object(map),
        Value::Object(map) => Some(BindingSpec { key: stroke_input(map)?, event: Event::Press }),
        _ => None,
    }
}

/// `{ key, event?, preventDefault?, fallthrough? }`; other fields are ignored as in the schema.
fn binding_object(map: &Map<String, Value>) -> Option<BindingSpec> {
    let key = match map.get("key")? {
        Value::String(text) => KeyInput::Text(text.clone()),
        Value::Object(stroke) => stroke_input(stroke)?,
        _ => return None,
    };
    let event = match map.get("event") {
        None => Event::Press,
        Some(Value::String(text)) if text == "press" => Event::Press,
        Some(Value::String(text)) if text == "release" => Event::Release,
        Some(_) => return None,
    };
    for flag in ["preventDefault", "fallthrough"] {
        match map.get(flag) {
            None | Some(Value::Bool(_)) => {}
            Some(_) => return None,
        }
    }
    Some(BindingSpec { key, event })
}

/// `{ name, ctrl?, shift?, meta?, super?, hyper? }`.
fn stroke_input(map: &Map<String, Value>) -> Option<KeyInput> {
    let Value::String(name) = map.get("name")? else { return None };
    let flag = |field: &str| match map.get(field) {
        None => Some(false),
        Some(Value::Bool(on)) => Some(*on),
        Some(_) => None,
    };
    let mods = crate::keys::stroke::Mods {
        ctrl: flag("ctrl")?,
        shift: flag("shift")?,
        meta: flag("meta")?,
        super_key: flag("super")?,
        hyper: flag("hyper")?,
    };
    Some(KeyInput::Stroke { name: name.clone(), mods })
}
