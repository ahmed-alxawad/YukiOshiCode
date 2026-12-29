//! Decodes a V2 theme document: checks every field and drops keys the schema does not know, as the TypeScript decoder
//! does. The result is the pruned document that the resolver reads.

use serde_json::Value;

use super::Object;

/// Why a value did not decode. `got` is the value as the TypeScript error text shows it, when it has one.
#[derive(Debug)]
pub(crate) struct Fail {
    got: Option<String>,
}

impl Fail {
    fn at(value: &Value) -> Self {
        let got = match value {
            Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null => {
                Some(value.to_string())
            }
            _ => None,
        };
        Self { got }
    }

    fn missing() -> Self {
        Self { got: None }
    }

    /// The text the TypeScript decoder would produce, which the caller reduces to the value shown in the error.
    pub(crate) fn message(&self) -> String {
        match &self.got {
            Some(got) => format!("Expected a valid value, got {got}"),
            None => "Expected a valid value".to_owned(),
        }
    }
}

type Decoder = fn(&Value) -> Result<Value, Fail>;

struct Field {
    key: &'static str,
    required: bool,
    decode: Decoder,
}

const fn req(key: &'static str, decode: Decoder) -> Field {
    Field { key, required: true, decode }
}

const fn opt(key: &'static str, decode: Decoder) -> Field {
    Field { key, required: false, decode }
}

/// Decodes an object with the given fields; unknown keys are left out of the result.
fn object(input: &Value, fields: &[Field]) -> Result<Object, Fail> {
    let map = input.as_object().ok_or_else(|| Fail::at(input))?;
    let mut out = Object::new();
    for field in fields {
        match map.get(field.key) {
            Some(value) => {
                out.insert(field.key.to_owned(), (field.decode)(value)?);
            }
            None if field.required => return Err(Fail::missing()),
            None => {}
        }
    }
    Ok(out)
}

/// Decodes a record whose keys come from a fixed list. Every listed key is required when `all` is set.
fn record(input: &Value, keys: &[&str], all: bool, decode: Decoder) -> Result<Object, Fail> {
    let map = input.as_object().ok_or_else(|| Fail::at(input))?;
    let mut out = Object::new();
    for key in keys {
        match map.get(*key) {
            Some(value) => {
                out.insert((*key).to_owned(), decode(value)?);
            }
            None if all => return Err(Fail::missing()),
            None => {}
        }
    }
    Ok(out)
}

fn is_hex(text: &str) -> bool {
    let Some(digits) = text.strip_prefix('#') else {
        return false;
    };
    matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A hue step as a key of a token record: `$hue.<name>.<step>`.
fn is_hue_reference(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("$hue.") else {
        return false;
    };
    match rest.rsplit_once('.') {
        Some((name, step)) => !name.is_empty() && STEP_KEYS.contains(&step),
        None => false,
    }
}

fn color(input: &Value) -> Result<Value, Fail> {
    match input.as_str() {
        Some(text) if is_hex(text) || text == "transparent" => Ok(input.clone()),
        Some(text) if text.strip_prefix('$').is_some_and(|name| !name.is_empty()) => {
            Ok(input.clone())
        }
        _ => Err(Fail::at(input)),
    }
}

fn hue_color(input: &Value) -> Result<Value, Fail> {
    match input.as_str() {
        Some(text) if is_hex(text) || is_hue_reference(text) => Ok(input.clone()),
        _ => Err(Fail::at(input)),
    }
}

fn hex_color(input: &Value) -> Result<Value, Fail> {
    match input.as_str() {
        Some(text) if is_hex(text) => Ok(input.clone()),
        _ => Err(Fail::at(input)),
    }
}

fn non_empty_string(input: &Value) -> Result<Value, Fail> {
    match input.as_str() {
        Some(text) if !text.is_empty() => Ok(input.clone()),
        _ => Err(Fail::at(input)),
    }
}

fn categorical(input: &Value) -> Result<Value, Fail> {
    let items = input.as_array().ok_or_else(|| Fail::at(input))?;
    if items.is_empty() {
        return Err(Fail::at(input));
    }
    items.iter().try_for_each(|item| non_empty_string(item).map(|_| ()))?;
    Ok(input.clone())
}

/// A hue value: an alias `$hue.<name>` or a full scale of hex colours.
fn hue_value(input: &Value) -> Result<Value, Fail> {
    if let Some(text) = input.as_str() {
        let alias = text.strip_prefix("$hue.").is_some_and(|name| !name.is_empty());
        return if alias { Ok(input.clone()) } else { Err(Fail::at(input)) };
    }
    Ok(Value::Object(record(input, &STEP_KEYS, true, hex_color)?))
}

fn hue_definition(input: &Value) -> Result<Value, Fail> {
    let map = input.as_object().ok_or_else(|| Fail::at(input))?;
    let mut out = Object::new();
    for (name, value) in map {
        if name.is_empty() {
            return Err(Fail::missing());
        }
        out.insert(name.clone(), hue_value(value)?);
    }
    let semantic_missing =
        ["accent", "interactive", "neutral"].iter().any(|name| !out.contains_key(*name));
    if semantic_missing {
        return Err(Fail::missing());
    }
    Ok(Value::Object(out))
}

fn stateful_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, STATEFUL_FIELDS)?))
}

fn stateful_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, STATEFUL_COMPLETE_FIELDS)?))
}

const STATEFUL_FIELDS: &[Field] = &[
    opt("base", color),
    opt("$hovered", color),
    opt("$focused", color),
    opt("$pressed", color),
    opt("$selected", color),
    opt("$disabled", color),
];

const STATEFUL_COMPLETE_FIELDS: &[Field] = &[
    req("base", color),
    opt("$hovered", color),
    opt("$focused", color),
    opt("$pressed", color),
    opt("$selected", color),
    opt("$disabled", color),
];

fn action_partial(input: &Value) -> Result<Value, Fail> {
    let fields = &[
        opt("primary", stateful_partial),
        opt("secondary", stateful_partial),
        opt("destructive", stateful_partial),
    ];
    Ok(Value::Object(object(input, fields)?))
}

fn action_complete(input: &Value) -> Result<Value, Fail> {
    let fields = &[
        req("primary", stateful_complete),
        req("secondary", stateful_complete),
        req("destructive", stateful_complete),
    ];
    Ok(Value::Object(object(input, fields)?))
}

fn text_feedback_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("base", color), opt("muted", color)])?))
}

fn text_feedback_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("base", color), opt("muted", color)])?))
}

fn background_feedback_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("base", color)])?))
}

fn background_feedback_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("base", color)])?))
}

fn text_feedback_fields(decode: Decoder, required: bool) -> [Field; 4] {
    if required {
        [req("error", decode), req("warning", decode), req("success", decode), req("info", decode)]
    } else {
        [opt("error", decode), opt("warning", decode), opt("success", decode), opt("info", decode)]
    }
}

fn text_partial(input: &Value) -> Result<Value, Fail> {
    let fields = [
        opt("base", color),
        opt("muted", color),
        opt("faint", color),
        opt("selection", color),
        opt("action", action_partial),
        opt("formfield", stateful_partial),
        opt("feedback", feedback_partial_object),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn feedback_partial_object(input: &Value) -> Result<Value, Fail> {
    let fields = text_feedback_fields(text_feedback_partial, false);
    Ok(Value::Object(object(input, &fields)?))
}

fn text_complete(input: &Value) -> Result<Value, Fail> {
    let fields = [
        req("base", color),
        req("muted", color),
        opt("faint", color),
        opt("selection", color),
        req("action", action_complete),
        req("formfield", stateful_complete),
        req("feedback", feedback_complete_object),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn feedback_complete_object(input: &Value) -> Result<Value, Fail> {
    let fields = text_feedback_fields(text_feedback_complete, true);
    Ok(Value::Object(object(input, &fields)?))
}

fn background_raised_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("base", color), opt("high", color), opt("max", color)])?))
}

fn background_raised_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("base", color), req("high", color), req("max", color)])?))
}

fn background_feedback_object_partial(input: &Value) -> Result<Value, Fail> {
    let fields = text_feedback_fields(background_feedback_partial, false);
    Ok(Value::Object(object(input, &fields)?))
}

fn background_feedback_object_complete(input: &Value) -> Result<Value, Fail> {
    let fields = text_feedback_fields(background_feedback_complete, true);
    Ok(Value::Object(object(input, &fields)?))
}

fn background_partial(input: &Value) -> Result<Value, Fail> {
    let fields = [
        opt("base", color),
        opt("selection", color),
        opt("raised", background_raised_partial),
        opt("action", action_partial),
        opt("formfield", stateful_partial),
        opt("feedback", background_feedback_object_partial),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn background_complete(input: &Value) -> Result<Value, Fail> {
    let fields = [
        req("base", color),
        opt("selection", color),
        req("raised", background_raised_complete),
        req("action", action_complete),
        req("formfield", stateful_complete),
        req("feedback", background_feedback_object_complete),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn single_base_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("base", color)])?))
}

fn single_base_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("base", color)])?))
}

fn diff_text_partial(input: &Value) -> Result<Value, Fail> {
    let fields = [
        opt("added", color),
        opt("removed", color),
        opt("context", color),
        opt("hunkHeader", color),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn diff_background_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(
        input,
        &[opt("added", color), opt("removed", color), opt("context", color)],
    )?))
}

fn diff_highlight_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("added", color), opt("removed", color)])?))
}

fn line_background_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("added", color), opt("removed", color)])?))
}

fn line_number_partial(input: &Value) -> Result<Value, Fail> {
    let fields = [opt("text", color), opt("background", line_background_partial)];
    Ok(Value::Object(object(input, &fields)?))
}

fn diff_partial(input: &Value) -> Result<Value, Fail> {
    let fields = [
        opt("text", diff_text_partial),
        opt("background", diff_background_partial),
        opt("highlight", diff_highlight_partial),
        opt("lineNumber", line_number_partial),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn diff_text_complete(input: &Value) -> Result<Value, Fail> {
    let fields = [
        req("added", color),
        req("removed", color),
        req("context", color),
        req("hunkHeader", color),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn diff_background_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(
        input,
        &[req("added", color), req("removed", color), req("context", color)],
    )?))
}

fn diff_highlight_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("added", color), req("removed", color)])?))
}

fn line_background_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[req("added", color), req("removed", color)])?))
}

fn line_number_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(
        input,
        &[req("text", color), req("background", line_background_complete)],
    )?))
}

fn diff_complete(input: &Value) -> Result<Value, Fail> {
    let fields = [
        req("text", diff_text_complete),
        req("background", diff_background_complete),
        req("highlight", diff_highlight_complete),
        req("lineNumber", line_number_complete),
    ];
    Ok(Value::Object(object(input, &fields)?))
}

fn find_text(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("current", color)])?))
}

fn find_background(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("match", color), opt("current", color)])?))
}

fn find(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &[opt("text", find_text), opt("background", find_background)])?))
}

fn syntax_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(record(input, &SYNTAX_KEYS, false, hue_color)?))
}

fn syntax_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(record(input, &SYNTAX_KEYS, true, hue_color)?))
}

fn markdown_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(record(input, &MARKDOWN_KEYS, false, hue_color)?))
}

fn markdown_complete(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(record(input, &MARKDOWN_KEYS, true, hue_color)?))
}

/// Hue steps as the keys of a hue scale.
pub(super) const STEP_KEYS: [&str; 9] =
    ["100", "200", "300", "400", "500", "600", "700", "800", "900"];

/// Keys of the `syntax` and `markdown` records, as the schema lists them.
const SYNTAX_KEYS: [&str; 9] = [
    "comment",
    "keyword",
    "function",
    "variable",
    "string",
    "number",
    "type",
    "operator",
    "punctuation",
];

const MARKDOWN_KEYS: [&str; 14] = [
    "text",
    "heading",
    "link",
    "linkText",
    "code",
    "blockQuote",
    "emphasis",
    "strong",
    "horizontalRule",
    "listItem",
    "listEnumeration",
    "image",
    "imageText",
    "codeBlock",
];

/// Token groups shared by a theme and by its dialog overrides. Each group is optional in an override.
fn tokens_partial_fields() -> [Field; 8] {
    [
        opt("text", text_partial),
        opt("background", background_partial),
        opt("border", single_base_partial),
        opt("scrollbar", single_base_partial),
        opt("diff", diff_partial),
        opt("find", find),
        opt("syntax", syntax_partial),
        opt("markdown", markdown_partial),
    ]
}

fn tokens_partial(input: &Value) -> Result<Value, Fail> {
    Ok(Value::Object(object(input, &tokens_partial_fields())?))
}

fn dialog(input: &Value) -> Result<Value, Fail> {
    let mut fields = tokens_partial_fields().into_iter().collect::<Vec<_>>();
    fields.push(opt("@footer", tokens_partial));
    Ok(Value::Object(object(input, &fields)?))
}

/// Tokens of a base theme: every group is required and the base must give each colour.
fn complete_tokens_fields() -> [Field; 8] {
    [
        req("text", text_complete),
        req("background", background_complete),
        req("border", single_base_complete),
        req("scrollbar", single_base_complete),
        req("diff", diff_complete),
        opt("find", find),
        req("syntax", syntax_complete),
        req("markdown", markdown_complete),
    ]
}

fn base(input: &Value) -> Result<Value, Fail> {
    let mut fields = vec![req("categorical", categorical)];
    fields.extend(complete_tokens_fields());
    fields.push(opt("@dialog", dialog));
    Ok(Value::Object(object(input, &fields)?))
}

fn mode(input: &Value) -> Result<Value, Fail> {
    let mut fields = vec![req("hue", hue_definition), opt("categorical", categorical)];
    fields.extend(tokens_partial_fields());
    fields.push(opt("@dialog", dialog));
    Ok(Value::Object(object(input, &fields)?))
}

/// Decodes a V2 document: a `base` plus at least one of `light` and `dark`.
pub(crate) fn decode_document(input: &Value) -> Result<Object, Fail> {
    let fields =
        [opt("$schema", any_string), req("base", base), opt("light", mode), opt("dark", mode)];
    let out = object(input, &fields)?;
    if !out.contains_key("light") && !out.contains_key("dark") {
        return Err(Fail::missing());
    }
    Ok(out)
}

fn any_string(input: &Value) -> Result<Value, Fail> {
    input.as_str().map(|_| input.clone()).ok_or_else(|| Fail::at(input))
}

/// The value the TypeScript error text shows: the first `got` in the message, quoted when it is a string.
pub(crate) fn offending_value(message: &str) -> String {
    let Some(start) = message.find("got ") else {
        return "value".to_owned();
    };
    let rest = &message[start + 4..];
    if let Some(stripped) = rest.strip_prefix('"')
        && let Some(end) = stripped.find('"')
    {
        return format!("\"{}\"", &stripped[..end]);
    }
    let token: String = rest.chars().take_while(|character| !character.is_whitespace()).collect();
    if token.is_empty() { "value".to_owned() } else { token }
}

#[cfg(test)]
mod tests {
    use super::offending_value;

    #[test]
    fn picks_the_first_quoted_or_bare_value() {
        assert_eq!(offending_value("Expected a valid value, got \"#12345\""), "\"#12345\"");
        assert_eq!(offending_value("got 7 and more"), "7");
        assert_eq!(offending_value("Circular theme reference: a -> b"), "value");
        assert_eq!(offending_value("got "), "value");
    }
}
