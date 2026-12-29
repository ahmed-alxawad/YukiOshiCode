//! Freeform tools as OpenAI custom tools, shared by Responses and Chat Completions.
//!
//! A freeform tool has one required string parameter that travels as raw text. Its other
//! parameters go on a first line as a JSON object, so the model's call keeps the ordinary
//! `{ field: raw }` input everywhere else; only the wire carries raw text.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::event::Event;
use crate::stream::ToolStream;
use crate::types::{JsonObject, Native, Request, ToolDefinition, ToolEntry};

/// The first line of a raw call that holds its other parameters, as a JavaScript comment.
pub const PREFIX: &str = "// @options:";

/// The text form of a freeform tool: plain text, a Lark grammar or a regular expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Format {
    Text,
    Lark(String),
    Regex(String),
}

impl Format {
    /// The name the model's `tools.freeform` list uses for this format.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Lark(_) => "lark",
            Self::Regex(_) => "regex",
        }
    }

    fn from_value(value: &Value) -> Option<Self> {
        match value.get("type")?.as_str()? {
            "text" => Some(Self::Text),
            "lark" => Some(Self::Lark(value.get("grammar")?.as_str()?.to_owned())),
            "regex" => Some(Self::Regex(value.get("pattern")?.as_str()?.to_owned())),
            _ => None,
        }
    }
}

/// A parameter besides the raw one: its name, its schema and whether it is required.
#[derive(Debug, Clone)]
struct OptionField {
    name: String,
    schema: JsonObject,
    required: bool,
}

/// The parameters on the first line, with how to write them and, for Lark, their grammar.
#[derive(Debug, Clone)]
struct Options {
    fields: Vec<OptionField>,
    description: String,
    grammar: Option<String>,
}

/// A tool that goes out as a custom tool.
#[derive(Debug, Clone)]
pub struct Custom {
    /// The tool's required string parameter, which the raw text fills.
    pub field: String,
    format: Format,
    options: Option<Options>,
}

/// The raw call text split into its parsed JSON input and the line the model wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Parsed {
    pub input: String,
    pub header: Option<String>,
}

/// Custom tools in this request, including ones added mid-conversation, keyed by flattened name.
pub fn from_request(request: &Request) -> HashMap<String, Custom> {
    let formats: Vec<String> = request
        .model
        .capabilities
        .as_ref()
        .and_then(|c| c.tools.as_ref())
        .and_then(|t| t.freeform.clone())
        .unwrap_or_default();
    let added = request.messages.iter().filter_map(|m| m.tools.as_ref()).flat_map(|c| c.add.iter());
    let entries: Vec<ToolEntry> = crate::prepare::flatten_tools(
        &request.tools.iter().cloned().chain(added.cloned()).collect::<Vec<_>>(),
    );
    entries
        .iter()
        .filter_map(ToolEntry::definition)
        .filter_map(|tool| resolve(tool, &formats).map(|custom| (tool.name.clone(), custom)))
        .collect()
}

/// How a tool goes out: a custom tool when it declares a freeform format the model accepts,
/// with its one required string parameter. Other parameters need a Lark grammar for their
/// values; without one the tool stays a JSON tool.
pub fn resolve(tool: &ToolDefinition, formats: &[String]) -> Option<Custom> {
    let declared = tool.freeform.as_ref()?;
    if tool.native.is_some() {
        return None;
    }
    let format = Format::from_value(declared)?;
    let field = freeform_field(&tool.input_schema, declared.get("field").and_then(Value::as_str))?;
    if !formats.iter().any(|f| f == format.kind()) {
        return None;
    }
    let lark = formats.iter().any(|f| f == "lark");
    let required = required_names(&tool.input_schema);
    let fields: Vec<OptionField> = tool
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(name, _)| **name != field)
        .map(|(name, schema)| OptionField {
            name: name.clone(),
            schema: schema.as_object().cloned().unwrap_or_default(),
            required: required.contains(&name.as_str()),
        })
        .collect();
    if fields.is_empty() {
        return Some(Custom { field, format, options: None });
    }
    let rules: Vec<String> = fields.iter().filter_map(|item| value_rule(&item.schema)).collect();
    if rules.len() != fields.len() || (!lark && format != Format::Text) {
        return None;
    }
    let grammar = lark.then(|| line_grammar(&fields, &rules, &format));
    let description = describe(&field, &fields);
    Some(Custom { field, format, options: Some(Options { fields, description, grammar }) })
}

/// The name of the required string parameter a freeform tool fills, if the schema has one.
fn freeform_field(schema: &JsonObject, named: Option<&str>) -> Option<String> {
    let empty = Map::new();
    let properties = schema.get("properties").and_then(Value::as_object).unwrap_or(&empty);
    if named.is_none() && properties.len() != 1 {
        return None;
    }
    let (name, property) =
        properties.iter().find(|(name, _)| named.is_none_or(|wanted| wanted == name.as_str()))?;
    let is_string = property.get("type").and_then(Value::as_str) == Some("string");
    if !is_string {
        return None;
    }
    required_names(schema).contains(&name.as_str()).then(|| name.clone())
}

fn required_names(schema: &JsonObject) -> Vec<&str> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// The Lark rule for one parameter's value, or `None` when the schema has no simple form.
fn value_rule(schema: &JsonObject) -> Option<String> {
    if let Some(values) = schema.get("enum").and_then(Value::as_array) {
        if values.is_empty() {
            return None;
        }
        let items: Vec<String> = values.iter().map(|v| lark_string(&encode(v))).collect();
        return Some(format!("({})", items.join(" | ")));
    }
    match schema.get("type").and_then(Value::as_str)? {
        "boolean" => Some(r#"("true" | "false")"#.to_owned()),
        "number" => Some(r"/-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?/".to_owned()),
        "string" => Some(r#"/"(?:[^"\\\x00-\x1f]|\\["\\\/bfnrt]|\\u[0-9a-fA-F]{4})*"/"#.to_owned()),
        "integer" => {
            let lowest = minimum(schema);
            Some(if lowest >= 1.0 {
                "/[1-9][0-9]*/".to_owned()
            } else if lowest >= 0.0 {
                "/0|[1-9][0-9]*/".to_owned()
            } else {
                "/-?(?:0|[1-9][0-9]*)/".to_owned()
            })
        }
        _ => None,
    }
}

/// The lowest integer a schema allows, from `minimum` or `exclusiveMinimum`.
fn minimum(schema: &JsonObject) -> f64 {
    let inclusive = schema.get("minimum").and_then(Value::as_f64).unwrap_or(f64::NEG_INFINITY);
    let exclusive = schema
        .get("exclusiveMinimum")
        .and_then(Value::as_f64)
        .map_or(f64::NEG_INFINITY, |v| v + 1.0);
    inclusive.max(exclusive)
}

/// The Lark grammar for the first line and the raw text. A tool's own grammar becomes the
/// body, its `start` rule renamed to `fb_start`.
fn line_grammar(fields: &[OptionField], rules: &[String], format: &Format) -> String {
    let body = if *format == Format::Text { "ff_body" } else { "fb_start" };
    let plain = if *format == Format::Text { "ff_plain" } else { body };
    let optional_only =
        if fields.iter().any(|item| item.required) { String::new() } else { format!(" | {plain}") };
    let pairs: Vec<String> = fields
        .iter()
        .zip(rules)
        .map(|(item, rule)| {
            format!("{} \" \"* \":\" \" \"* {rule}", lark_string(&encode(&json!(item.name))))
        })
        .collect();
    let mut lines = vec![
        format!("start: ff_line {body}{optional_only}"),
        format!(
            "ff_line: {} \" \"* \"{{\" \" \"* ff_pair (\" \"* \",\" \" \"* ff_pair)* \" \"* \"}}\" \"\\n\"",
            lark_string(PREFIX)
        ),
        format!("ff_pair: {}", pairs.join(" | ")),
    ];
    match format {
        Format::Text => {
            lines.push("ff_body: /[\\s\\S]+/".to_owned());
            lines.push(format!("ff_plain: /{}/", not_starting_with(PREFIX)));
        }
        Format::Regex(pattern) => lines.push(format!("fb_start: /{}/", escape_slashes(pattern))),
        Format::Lark(grammar) => lines.push(rename_start(grammar)),
    }
    lines.join("\n")
}

/// Every unescaped `/` becomes `\/`, so the pattern fits inside a Lark regex literal.
fn escape_slashes(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'/') => {
                out.push_str("\\/");
                chars.next();
            }
            '/' => out.push_str("\\/"),
            other => out.push(other),
        }
    }
    out
}

/// Renames the first `start:` rule of a grammar to `fb_start:`.
fn rename_start(grammar: &str) -> String {
    let mut renamed = false;
    grammar
        .split('\n')
        .map(|line| {
            if renamed {
                return line.to_owned();
            }
            let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
            let rest = &line[indent_len..];
            match rest.strip_prefix("start") {
                Some(after) if after.trim_start_matches([' ', '\t']).starts_with(':') => {
                    renamed = true;
                    format!("{}fb_start{after}", &line[..indent_len])
                }
                _ => line.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A regular expression for text that does not start with `prefix`: it differs from the
/// prefix at some character, or it is a shorter prefix of it.
fn not_starting_with(prefix: &str) -> String {
    let chars: Vec<char> = prefix.chars().collect();
    let head = |end: usize| -> String { chars[..end].iter().map(|c| escape_regex(*c)).collect() };
    let differs: Vec<String> = chars
        .iter()
        .enumerate()
        .map(|(index, c)| format!("{}[^{}]", head(index), escape_class(*c)))
        .collect();
    let shorter: Vec<String> = (1..chars.len()).map(head).collect();
    let mut alternatives = vec![format!("(?:{})[\\s\\S]*", differs.join("|"))];
    alternatives.extend(shorter);
    alternatives.join("|")
}

fn escape_regex(c: char) -> String {
    if "\\^$.*+?()[]{}|/".contains(c) { format!("\\{c}") } else { c.to_string() }
}

fn escape_class(c: char) -> String {
    if "\\]^-".contains(c) { format!("\\{c}") } else { c.to_string() }
}

/// The text the tool's description gives: how to write the first line, with an example.
fn describe(field: &str, fields: &[OptionField]) -> String {
    let required: Vec<&OptionField> = fields.iter().filter(|item| item.required).collect();
    let example: Vec<&OptionField> = if required.is_empty() {
        let boolean = fields.iter().find(|item| schema_type(&item.schema) == Some("boolean"));
        boolean.or(fields.first()).into_iter().collect()
    } else {
        required.clone()
    };
    let mut lines = vec![if required.is_empty() {
        format!(
            "To set the parameters below, start with a `{PREFIX}` line holding a JSON object of them, then write `{field}` from the next line. Leave the line out to use the defaults."
        )
    } else {
        format!(
            "Start with a `{PREFIX}` line holding a JSON object of the parameters below, then write `{field}` from the next line."
        )
    }];
    for item in fields {
        let kind = match item.schema.get("enum").and_then(Value::as_array) {
            Some(values) => {
                format!("one of {}", values.iter().map(encode).collect::<Vec<_>>().join(", "))
            }
            None => type_label(&item.schema),
        };
        let required_mark = if item.required { ", required" } else { "" };
        let description = item
            .schema
            .get("description")
            .and_then(Value::as_str)
            .map(|d| format!(": {d}"))
            .unwrap_or_default();
        lines.push(format!("- `{}` ({kind}{required_mark}){description}", item.name));
    }
    lines.push("For example:".to_owned());
    let pairs: Vec<String> = example
        .iter()
        .map(|item| format!("{}: {}", encode(&json!(item.name)), encode(&sample(&item.schema))))
        .collect();
    lines.push(format!("{PREFIX} {{{}}}", pairs.join(", ")));
    lines.push(format!("<{field}>"));
    lines.join("\n")
}

/// The schema's type as the description writes it; an array of types is joined, a missing type is `undefined`.
fn type_label(schema: &JsonObject) -> String {
    match schema.get("type") {
        Some(Value::String(kind)) => kind.clone(),
        Some(Value::Array(kinds)) => {
            kinds.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")
        }
        _ => "undefined".to_owned(),
    }
}

fn schema_type(schema: &JsonObject) -> Option<&str> {
    schema.get("type").and_then(Value::as_str)
}

/// An example value for a parameter: its first enum member, `true`, `"..."` or its lowest number.
fn sample(schema: &JsonObject) -> Value {
    if let Some(first) =
        schema.get("enum").and_then(Value::as_array).and_then(|values| values.first())
    {
        return first.clone();
    }
    match schema_type(schema) {
        Some("boolean") => Value::Bool(true),
        Some("string") => json!("..."),
        _ => js_number(minimum(schema).max(1.0)),
    }
}

/// A number the way JavaScript writes it: a whole number without a fraction.
fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9.0e15 { json!(value as i64) } else { json!(value) }
}

/// The description of the custom tool, with how to write the line when it has other parameters.
pub fn description(tool: &ToolDefinition, custom: &Custom) -> String {
    match &custom.options {
        Some(options) => format!("{}\n\n{}", tool.description, options.description),
        None => tool.description.clone(),
    }
}

/// The grammar to send as `(syntax, definition)`, or `None` for unconstrained text.
pub fn grammar(custom: &Custom) -> Option<(&'static str, &str)> {
    if let Some(options) = &custom.options {
        return options.grammar.as_deref().map(|g| ("lark", g));
    }
    match &custom.format {
        Format::Text => None,
        Format::Lark(grammar) => Some(("lark", grammar)),
        Format::Regex(pattern) => Some(("regex", pattern)),
    }
}

/// The raw text that replays a past call. The line the model wrote, saved as `header`,
/// replays as it was while it still says the same, so the prompt cache holds.
pub fn to_raw(custom: &Custom, input: &Value, header: Option<&str>) -> String {
    let value = input.as_object().and_then(|o| o.get(&custom.field)).and_then(Value::as_str);
    let (Some(value), Some(object)) = (value, input.as_object()) else {
        return encode(input);
    };
    let fields = custom.options.as_ref().map(|o| o.fields.as_slice()).unwrap_or_default();
    let options = encode_picked(fields, object);
    if options == "{}" {
        return value.to_owned();
    }
    let same =
        header.and_then(decode_line).is_some_and(|saved| encode_picked(fields, &saved) == options);
    match header {
        Some(header) if same => format!("{header}\n{value}"),
        _ => format!("{PREFIX} {options}\n{value}"),
    }
}

/// The parameters present in `input`, in the order the tool declares them, as compact JSON.
fn encode_picked(fields: &[OptionField], input: &JsonObject) -> String {
    let parts: Vec<String> = fields
        .iter()
        .filter_map(|item| {
            input.get(&item.name).map(|v| format!("{}:{}", encode(&json!(item.name)), encode(v)))
        })
        .collect();
    format!("{{{}}}", parts.join(","))
}

/// The JSON arguments for a raw call, with its first line as the header when it has one.
/// A line that is not a JSON object leaves the whole text as the input, which then fails
/// as malformed JSON.
pub fn parse(custom: Option<&Custom>, raw: &str) -> Parsed {
    let field = custom.map_or("input", |c| c.field.as_str());
    let fallback = || Parsed { input: encode(&json!({ field: raw })), header: None };
    let has_options = custom.is_some_and(|c| c.options.is_some());
    let Some(end) = raw.find('\n').filter(|_| has_options && raw.starts_with(PREFIX)) else {
        return fallback();
    };
    let header = &raw[..end];
    let Some(mut object) = decode_line(header) else {
        return Parsed { input: raw.to_owned(), header: None };
    };
    object.insert(field.to_owned(), Value::String(raw[end + 1..].to_owned()));
    Parsed { input: encode(&Value::Object(object)), header: Some(header.to_owned()) }
}

/// The JSON object on a first line, after the prefix.
fn decode_line(header: &str) -> Option<JsonObject> {
    let body = header.strip_prefix(PREFIX)?;
    serde_json::from_str::<Value>(body).ok()?.as_object().cloned()
}

/// The opening fragment of a streamed raw call, `{"field":"` plus the escaped first text.
pub fn stream_start(custom: Option<&Custom>, raw: &str) -> String {
    let field = custom.map_or("input", |c| c.field.as_str());
    format!("{{{}:\"{}", encode(&json!(field)), stream_delta(raw))
}

/// Raw text as the inside of a JSON string, so streamed fragments match a JSON tool's.
pub fn stream_delta(raw: &str) -> String {
    let quoted = encode(&json!(raw));
    quoted[1..quoted.len() - 1].to_owned()
}

/// Closes the JSON fragment of each open custom call and sets its input from the raw text.
/// A `final` raw input that the streamed fragments do not decode to replaces the streamed one.
pub fn close(
    out: &mut Vec<Event>,
    tools: &mut ToolStream,
    keys: &[String],
    custom: &HashMap<String, Custom>,
    metadata_key: &str,
    final_raw: Option<&str>,
) {
    for key in keys {
        let Some(pending) = tools.get(key) else {
            continue;
        };
        let definition = custom.get(&pending.name);
        let field = definition.map_or("input", |c| c.field.as_str());
        let streamed = serde_json::from_str::<Value>(&format!("{}\"}}", pending.input))
            .ok()
            .and_then(|v| v.get(field).and_then(Value::as_str).map(str::to_owned));
        if let Some(final_raw) = final_raw.filter(|f| streamed.as_deref() != Some(f)) {
            settle_key(tools, key, definition, metadata_key, final_raw);
            continue;
        }
        if !tools.append(out, key, "\"}") {
            continue;
        }
        if let Some(streamed) = streamed {
            settle_key(tools, key, definition, metadata_key, &streamed);
        }
    }
}

fn settle_key(
    tools: &mut ToolStream,
    key: &str,
    custom: Option<&Custom>,
    metadata_key: &str,
    raw: &str,
) {
    let Some(tool) = tools.get_mut(key) else {
        return;
    };
    let parsed = parse(custom, raw);
    tool.input = parsed.input;
    if let Some(header) = parsed.header {
        let native: &mut Native = tool.native.get_or_insert_with(Map::new);
        let mut fields =
            native.get(metadata_key).and_then(Value::as_object).cloned().unwrap_or_default();
        fields.insert("header".to_owned(), Value::String(header));
        native.insert(metadata_key.to_owned(), Value::Object(fields));
    }
}

/// Provider metadata marking a call that arrived as a custom tool call.
pub fn metadata(item_id: &str, custom: bool) -> Value {
    if custom { json!({ "itemId": item_id, "custom": true }) } else { json!({ "itemId": item_id }) }
}

/// Whether a replayed call keeps its item id: only when it goes out as the type it arrived as,
/// since OpenAI item ids name their type. The `call_id` always survives.
pub fn keeps_item_id(native: Option<&Native>, key: &str, custom: bool) -> bool {
    let arrived_custom =
        native.and_then(|n| n.get(key)).and_then(|m| m.get("custom")).and_then(Value::as_bool)
            == Some(true);
    arrived_custom == custom
}

/// Compact JSON text, as the TypeScript `encodeJson` writes it.
fn encode(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The Lark spelling of a text: its JSON string form.
fn lark_string(text: &str) -> String {
    encode(&json!(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_slashes_escapes_each_slash_once() {
        assert_eq!(escape_slashes(r"a/b\/c"), r"a\/b\/c");
    }

    #[test]
    fn rename_start_only_touches_the_first_rule() {
        let grammar = "start: a\nb: start\n";
        assert_eq!(rename_start(grammar), "fb_start: a\nb: start\n");
    }

    #[test]
    fn parse_without_options_wraps_the_raw_text() {
        let parsed = parse(None, "print(1)");
        assert_eq!(parsed, Parsed { input: r#"{"input":"print(1)"}"#.to_owned(), header: None });
    }

    #[test]
    fn stream_delta_escapes_like_json() {
        assert_eq!(stream_delta("a\"b\n"), r#"a\"b\n"#);
    }

    #[test]
    fn keeps_item_id_only_for_the_same_type() {
        let mut native = Native::new();
        native.insert("openai".to_owned(), json!({ "custom": true }));
        assert!(keeps_item_id(Some(&native), "openai", true));
        assert!(!keeps_item_id(Some(&native), "openai", false));
        assert!(keeps_item_id(None, "openai", false));
    }
}
