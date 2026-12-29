//! Merging a base theme with a mode, filling in the default colours of every token group, and building the dialog and
//! footer overrides. Works on the JSON form of a document, as the TypeScript code does on its objects.

use serde_json::Value;

use super::Object;

const ACTION_VARIANTS: [&str; 3] = ["primary", "secondary", "destructive"];
const ACTION_STATES: [&str; 5] = ["disabled", "pressed", "focused", "selected", "hovered"];

/// JavaScript truthiness of an optional JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `value ?? fallback`: an absent or null value takes the fallback.
fn nullish(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null))
}

fn reference(text: &str) -> Value {
    Value::String(text.to_owned())
}

/// Sets `key` to the fallback when the value is absent, or removes the key when there is no fallback.
fn default_key(object: &mut Object, key: &str, fallback: Option<String>) {
    if let Some(text) = fallback {
        object.insert(key.to_owned(), Value::String(text));
    } else {
        object.remove(key);
    }
}

/// Deep merge in order: later values win; objects merge into each other and everything else is replaced. Values that
/// are not objects are skipped, as are absent keys.
pub(crate) fn merge_theme(values: &[&Value]) -> Object {
    let mut result = Object::new();
    for value in values {
        if let Some(entries) = value.as_object() {
            merge_entries(&mut result, entries);
        }
    }
    result
}

fn merge_entries(result: &mut Object, entries: &Object) {
    for (key, item) in entries {
        let merged = if item.is_object() {
            let existing = result.get(key).unwrap_or(&Value::Null);
            Value::Object(merge_theme(&[existing, item]))
        } else {
            item.clone()
        };
        result.insert(key.clone(), merged);
    }
}

/// Fills in the defaults of every token group and of the dialog and footer overrides.
pub(crate) fn expand_theme(definition: &Object) -> Object {
    let mut result = expand_tokens(definition);
    if let Some(dialog) = definition.get("@dialog").and_then(Value::as_object) {
        result.insert("@dialog".to_owned(), Value::Object(expand_dialog(dialog)));
    }
    result
}

fn expand_dialog(definition: &Object) -> Object {
    let mut result = expand_tokens(definition);
    if let Some(footer) = definition.get("@footer").and_then(Value::as_object) {
        result.insert("@footer".to_owned(), Value::Object(expand_tokens(footer)));
    }
    result
}

pub(crate) fn expand_tokens(definition: &Object) -> Object {
    let mut result = definition.clone();
    let text = definition.get("text").and_then(Value::as_object).map(expand_text);
    set_optional(&mut result, "text", text);
    let background = definition.get("background").and_then(Value::as_object).map(expand_background);
    set_optional(&mut result, "background", background);
    result
}

fn set_optional(object: &mut Object, key: &str, value: Option<Object>) {
    match value {
        Some(value) => object.insert(key.to_owned(), Value::Object(value)),
        None => object.remove(key),
    };
}

fn expand_text(definition: &Object) -> Object {
    let mut result = definition.clone();
    if nullish(definition.get("muted")) {
        let fallback = truthy(definition.get("base")).then(|| "$text.base".to_owned());
        default_key(&mut result, "muted", fallback);
    }
    if nullish(definition.get("faint")) {
        let has_muted_or_base = truthy(definition.get("muted")) || truthy(definition.get("base"));
        default_key(&mut result, "faint", has_muted_or_base.then(|| "$text.muted".to_owned()));
    }
    // Selected text reads like the focused row of a list unless the theme picks its own colours.
    if nullish(definition.get("selection")) {
        let fallback =
            truthy(definition.get("base")).then(|| "$text.action.primary.$focused".to_owned());
        default_key(&mut result, "selection", fallback);
    }
    let action = definition
        .get("action")
        .and_then(Value::as_object)
        .map(|actions| expand_actions(actions, "text.action"));
    set_optional(&mut result, "action", action);
    expand_formfield_in_place(&mut result, definition, "text.formfield");
    if let Some(feedback) = definition.get("feedback").and_then(Value::as_object) {
        let expanded = feedback
            .iter()
            .map(|(kind, value)| (kind.clone(), expand_feedback(kind, value)))
            .collect();
        result.insert("feedback".to_owned(), Value::Object(expanded));
    }
    result
}

fn expand_feedback(kind: &str, value: &Value) -> Value {
    let Some(feedback) = value.as_object() else {
        return value.clone();
    };
    let mut result = feedback.clone();
    if nullish(feedback.get("muted")) {
        let fallback = truthy(feedback.get("base")).then(|| format!("$text.feedback.{kind}.base"));
        default_key(&mut result, "muted", fallback);
    }
    Value::Object(result)
}

fn expand_background(definition: &Object) -> Object {
    let mut result = definition.clone();
    if nullish(definition.get("selection")) {
        let fallback = truthy(definition.get("base"))
            .then(|| "$background.action.primary.$focused".to_owned());
        default_key(&mut result, "selection", fallback);
    }
    let action = definition
        .get("action")
        .and_then(Value::as_object)
        .map(|actions| expand_actions(actions, "background.action"));
    set_optional(&mut result, "action", action);
    expand_formfield_in_place(&mut result, definition, "background.formfield");
    result
}

/// A stateful colour with a base gets every state, each defaulting to the base.
fn expand_formfield_in_place(result: &mut Object, definition: &Object, path: &str) {
    let Some(formfield) = definition.get("formfield").and_then(Value::as_object) else {
        return;
    };
    if !truthy(formfield.get("base")) {
        return;
    }
    let mut expanded = formfield.clone();
    for state in ACTION_STATES {
        let key = format!("${state}");
        if nullish(formfield.get(&key)) {
            expanded.insert(key, reference(&format!("${path}.base")));
        }
    }
    result.insert("formfield".to_owned(), Value::Object(expanded));
}

fn expand_actions(definition: &Object, path: &str) -> Object {
    let mut result = Object::new();
    for (variant, value) in definition {
        let Some(stateful) = value.as_object().filter(|object| truthy(object.get("base"))) else {
            result.insert(variant.clone(), value.clone());
            continue;
        };
        let mut expanded = stateful.clone();
        for state in ACTION_STATES {
            let key = format!("${state}");
            if nullish(stateful.get(&key)) {
                expanded.insert(key, reference(&format!("${path}.{variant}.base")));
            }
        }
        result.insert(variant.clone(), Value::Object(expanded));
    }
    result
}

/// Builds a dialog's tokens: the base tokens with the dialog's overrides on top. Actions are chosen per state, so a
/// dialog override of one state does not change the others.
pub(crate) fn contextualize(base: &Object, override_tokens: &Object) -> Object {
    let mut result =
        merge_theme(&[&Value::Object(base.clone()), &Value::Object(override_tokens.clone())]);
    let base_text = base.get("text").and_then(Value::as_object);
    let surface_text = override_tokens.get("text").and_then(Value::as_object);
    let text_actions = contextual_actions(
        base_text.and_then(|text| text.get("action")),
        surface_text.and_then(|text| text.get("action")),
    );
    let base_background = base.get("background").and_then(Value::as_object);
    let surface_background = override_tokens.get("background").and_then(Value::as_object);
    let background_actions = contextual_actions(
        base_background.and_then(|background| background.get("action")),
        surface_background.and_then(|background| background.get("action")),
    );
    let mut text = result.get("text").and_then(Value::as_object).cloned().unwrap_or_default();
    text.insert("action".to_owned(), Value::Object(text_actions));
    result.insert("text".to_owned(), Value::Object(text));
    let mut background =
        result.get("background").and_then(Value::as_object).cloned().unwrap_or_default();
    background.insert("action".to_owned(), Value::Object(background_actions));
    result.insert("background".to_owned(), Value::Object(background));
    result
}

fn contextual_actions(base: Option<&Value>, surface: Option<&Value>) -> Object {
    let mut result = Object::new();
    for variant in ACTION_VARIANTS {
        let base_variant = base.and_then(|actions| actions.get(variant)).and_then(Value::as_object);
        let surface_variant =
            surface.and_then(|actions| actions.get(variant)).and_then(Value::as_object);
        let mut states = Object::new();
        let keys = std::iter::once("base").chain(ACTION_STATES.iter().copied());
        for state in keys {
            let key = if state == "base" { "base".to_owned() } else { format!("${state}") };
            let lookup = |object: Option<&Object>, name: &str| {
                object.and_then(|entries| entries.get(name)).cloned()
            };
            let resolved = if state == "base" {
                lookup(surface_variant, "base").or_else(|| lookup(base_variant, "base"))
            } else {
                lookup(surface_variant, &key)
                    .or_else(|| lookup(surface_variant, "base"))
                    .or_else(|| lookup(base_variant, &key))
                    .or_else(|| lookup(base_variant, "base"))
            };
            if let Some(value) = resolved {
                states.insert(key, value);
            }
        }
        result.insert(variant.to_owned(), Value::Object(states));
    }
    result
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn merge_replaces_leaves_and_merges_objects() {
        let base = json!({"text": {"base": "#111111", "muted": "#222222"}, "list": [1]});
        let mode = json!({"text": {"muted": "#333333"}, "list": [2]});
        let merged = merge_theme(&[&base, &mode]);
        assert_eq!(merged["text"], json!({"base": "#111111", "muted": "#333333"}));
        assert_eq!(merged["list"], json!([2]));
    }

    #[test]
    fn text_defaults_follow_the_base_colour() {
        let text = json!({"base": "#ffffff"});
        let expanded = expand_text(text.as_object().expect("object"));
        assert_eq!(expanded["muted"], "$text.base");
        assert_eq!(expanded["faint"], "$text.muted");
        assert_eq!(expanded["selection"], "$text.action.primary.$focused");
    }

    #[test]
    fn stateful_colours_fill_every_state_from_the_base() {
        let formfield = json!({"base": "#ffffff", "$hovered": "#000000"});
        let mut result = Object::new();
        let definition = json!({"formfield": formfield});
        expand_formfield_in_place(
            &mut result,
            definition.as_object().expect("object"),
            "text.formfield",
        );
        let expanded = result["formfield"].as_object().expect("object");
        assert_eq!(expanded["$hovered"], "#000000");
        assert_eq!(expanded["$focused"], "$text.formfield.base");
    }
}
