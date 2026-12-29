//! The settings shapes of the first config version (V1): `agent`, `mode`, `command`, `provider`, `plugin`,
//! `small_model` and `attachment`, plus the `integration.use` policy prefixes. Each conversion follows
//! `packages/core/src/config/normalize.ts` and `packages/core/src/v1/config/*.ts`.
//!
//! Every converted value is then checked against the settings schema like a native value, so one the schema refuses
//! is skipped with a diagnostic and the rest of the file still loads.

use serde_json::{Map, Value, json};

use crate::agent_tools;
use crate::normalize::{Builder, Kind, parse_short_model, provider_id};
use crate::schema::{self, Schema};

const COMPATIBLE_PACKAGE: &str = "@ai-sdk/openai-compatible";
const AZURE_LEGACY_ID: &str = "azure-cognitive-services";
const VERTEX_LEGACY_ID: &str = "google-vertex-anthropic";
const AZURE_RESOURCE_ENV: &str = "AZURE_COGNITIVE_SERVICES_RESOURCE_NAME";
const VERTEX_DEFAULT_PACKAGE: &str = "@ai-sdk/google-vertex/anthropic";
const AISDK_PREFIX: &str = "aisdk:";
const YUKIOSHI_NATIVE_PREFIX: &str = "@yukioshi/ai/";

/// The agent keys the V1 schema reads. Any other key of an agent is kept in its options.
const AGENT_KEYS: &[&str] = &[
    "model",
    "variant",
    "temperature",
    "top_p",
    "prompt",
    "tools",
    "disable",
    "description",
    "mode",
    "hidden",
    "options",
    "color",
    "steps",
    "maxSteps",
    "permission",
    "skills",
    "memory",
    "hooks",
];

/// Claude-style agent keys with no equivalent. They are left out and reported.
const CLAUDE_ONLY_KEYS: &[&str] =
    &["initialPrompt", "background", "fork", "isolation", "mcpServers"];

/// Model options the compatible provider package reads before the request is built.
const COMPATIBLE_SETTINGS: &[&str] = &[
    "apiKey",
    "baseURL",
    "headers",
    "body",
    "extraBody",
    "timeout",
    "chunkTimeout",
    "headerTimeout",
    "disabled",
    "reasoningEffort",
    "textVerbosity",
    "user",
    "strictJsonSchema",
];

/// Permission keys that accept only a plain action, never a per-resource record.
const ACTION_ONLY: &[&str] = &["question", "websearch", "doom_loop"];

const POSITIVE_SAFE_LIMIT: f64 = 9_007_199_254_740_991.0;

/// One permission entry of a V1 agent: a single action for every resource, or per-resource effects.
#[derive(Clone, Debug, PartialEq)]
enum Rule {
    Effect(String),
    Pairs(Vec<(String, String)>),
}

/// A V1 agent after its schema checks. Known fields keep their values, everything else is in `options`.
struct AgentV1 {
    fields: Map<String, Value>,
    options: Map<String, Value>,
    permission: Vec<(String, Rule)>,
}

/// Converts the `agent`, `mode` and `small_model` settings and merges them with the native `agents` map.
pub(crate) fn agents(object: &Map<String, Value>, builder: &mut Builder) {
    let mut legacy = legacy_agents(object.get("agent"), "agent", false, builder);
    let small_model = small_model(object, builder);
    if let Some(selection) = &small_model {
        let mut title = Map::new();
        title.insert("model".into(), Value::Object(selection.clone()));
        if let Some(Value::Object(existing)) = legacy.get("title") {
            title.extend(existing.iter().map(|(key, value)| (key.clone(), value.clone())));
        }
        legacy.insert("title".into(), Value::Object(title));
    }
    let mode = legacy_agents(object.get("mode"), "mode", true, builder);
    let merged = merge_maps(legacy, mode, "agents", builder);
    let native = native_entries("agents", object.get("agents"), builder, rename_native_agent);
    diagnose_agents(object.get("agent"), "agent", builder);
    diagnose_agents(object.get("mode"), "mode", builder);
    let present = small_model.is_some()
        || object.get("agent").is_some_and(Value::is_object)
        || object.get("mode").is_some_and(Value::is_object)
        || object.get("agents").is_some_and(Value::is_object);
    if present {
        let merged = merge_maps(merged, native, "agents", builder);
        builder.out.insert("agents".into(), Value::Object(merged));
    }
}

/// The native agent entries with their `permissions` actions renamed, as the TypeScript loader does.
fn rename_native_agent(agent: &Value) -> Value {
    let mut agent = agent.clone();
    native_model_text(&mut agent);
    if let Some(rules) = agent.get_mut("permissions").and_then(Value::as_array_mut) {
        for rule in rules.iter_mut() {
            if let Some(action) = rule.get("action").and_then(Value::as_str).map(renamed_tool) {
                rule["action"] = Value::String(action);
            }
        }
    }
    agent
}

/// A native `model` given as text becomes the explicit selection, as the schema reads it. The provider name is not
/// renamed here: only the legacy names are.
fn native_model_text(entry: &mut Value) {
    let Some(text) = entry.get("model").and_then(Value::as_str) else { return };
    if let Some(selection) = parse_short_model(text) {
        entry["model"] = Value::Object(selection);
    }
}

/// Native entries of a map setting, each checked on its own before the legacy entries are merged with them.
fn native_entries(
    key: &str,
    value: Option<&Value>,
    builder: &mut Builder,
    prepare: fn(&Value) -> Value,
) -> Map<String, Value> {
    match value {
        None => Map::new(),
        Some(Value::Object(entries)) => {
            let prepared: Map<String, Value> =
                entries.iter().map(|(name, entry)| (name.clone(), prepare(entry))).collect();
            checked_map(key, prepared, builder)
        }
        Some(_) => {
            builder.invalid(&[key]);
            Map::new()
        }
    }
}

/// The agents of one legacy map (`agent` or `mode`). A mode entry is always a primary agent.
fn legacy_agents(
    value: Option<&Value>,
    key: &str,
    as_mode: bool,
    builder: &mut Builder,
) -> Map<String, Value> {
    let Some(value) = value else { return Map::new() };
    let Some(entries) = value.as_object() else {
        builder.invalid(&[key]);
        return Map::new();
    };
    let mut converted = Map::new();
    for (name, agent) in entries {
        match convert_agent(agent, as_mode, &[key, name], builder) {
            Some(migrated) => {
                converted.insert(name.clone(), Value::Object(migrated));
            }
            None => builder.invalid(&[key, name]),
        }
    }
    checked_map("agents", converted, builder)
}

fn convert_agent(
    value: &Value,
    as_mode: bool,
    path: &[&str],
    builder: &mut Builder,
) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    let cleaned = claude_style(object, path, builder);
    let info = decode_agent(&cleaned)?;
    Some(migrate_agent(&info, as_mode))
}

/// Maps the Claude-style agent fields (tool lists, permission modes, turn limits, effort) onto the V1 fields, and
/// leaves out the rest. A malformed hook list is dropped alone, so the agent keeps its other rules.
fn claude_style(
    object: &Map<String, Value>,
    path: &[&str],
    builder: &mut Builder,
) -> Map<String, Value> {
    let mut next = object.clone();
    if let Some(permission) = agent_tools::permission_from_frontmatter(object) {
        next.insert("permission".into(), Value::Object(permission));
        if object.get("tools").is_some_and(|tools| tools.is_string() || tools.is_array()) {
            next.remove("tools");
        }
        next.remove("disallowedTools");
    }
    next.remove("permissionMode");
    if let Some(mode) = object.get("permissionMode").and_then(Value::as_str) {
        let mode = mode.trim().to_lowercase();
        if !matches!(mode.as_str(), "acceptedits" | "plan" | "default") {
            push_path(
                builder,
                Kind::Unsupported,
                path,
                "permissionMode",
                "omitted unsupported legacy agent setting",
            );
        }
    }
    if let Some(turns) = object.get("maxTurns") {
        if !next.contains_key("steps") {
            next.insert("steps".into(), turns.clone());
        }
        next.remove("maxTurns");
    }
    if let Some(effort) = object.get("effort") {
        if !next.contains_key("variant") {
            next.insert("variant".into(), effort.clone());
        }
        next.remove("effort");
    }
    if object.get("hooks").is_some_and(|hooks| !hooks_accepted(hooks)) {
        next.remove("hooks");
        push_path(builder, Kind::Invalid, path, "hooks", "skipped malformed recognized value");
    }
    for key in CLAUDE_ONLY_KEYS {
        if object.contains_key(*key) {
            next.remove(*key);
            push_path(
                builder,
                Kind::Unsupported,
                path,
                key,
                "omitted unsupported legacy agent setting",
            );
        }
    }
    next
}

/// Whether a hook list is accepted by the agent schema. A schema that cannot be read accepts nothing.
fn hooks_accepted(hooks: &Value) -> bool {
    let Some(schema) = Schema::agent() else { return false };
    schema.agent_property("hooks").is_some_and(|node| schema.accepts(node, hooks))
}

fn push_path(builder: &mut Builder, kind: Kind, path: &[&str], key: &str, message: &str) {
    let mut full: Vec<&str> = path.to_vec();
    full.push(key);
    builder.push(kind, &full, message);
}

/// The V1 agent schema: known fields with their types, a permission record, and the rest as options. `None` when the
/// agent does not decode, so the whole agent is skipped.
fn decode_agent(object: &Map<String, Value>) -> Option<AgentV1> {
    let mut fields = Map::new();
    for key in ["model", "variant", "prompt", "description"] {
        if let Some(value) = object.get(key) {
            value.as_str()?;
            fields.insert(key.into(), value.clone());
        }
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = object.get(key) {
            value.as_f64()?;
            fields.insert(key.into(), value.clone());
        }
    }
    for key in ["disable", "hidden"] {
        if let Some(value) = object.get(key) {
            value.as_bool()?;
            fields.insert(key.into(), value.clone());
        }
    }
    if let Some(value) = object.get("mode") {
        let mode = value.as_str()?;
        if !matches!(mode, "subagent" | "primary" | "all") {
            return None;
        }
        fields.insert("mode".into(), value.clone());
    }
    if let Some(value) = object.get("memory") {
        let memory = value.as_str()?;
        if !matches!(memory, "user" | "project") {
            return None;
        }
        fields.insert("memory".into(), value.clone());
    }
    if let Some(value) = object.get("color") {
        if !is_color(value) {
            return None;
        }
        fields.insert("color".into(), value.clone());
    }
    for key in ["steps", "maxSteps"] {
        if let Some(value) = object.get(key) {
            if !is_positive_int(value) {
                return None;
            }
            fields.insert(key.into(), value.clone());
        }
    }
    if let Some(value) = object.get("skills") {
        let items = value.as_array()?;
        if !items.iter().all(Value::is_string) {
            return None;
        }
        fields.insert("skills".into(), value.clone());
    }
    if let Some(value) = object.get("hooks") {
        fields.insert("hooks".into(), value.clone());
    }
    let tools = match object.get("tools") {
        None => None,
        Some(value) => Some(boolean_entries(value)?),
    };
    let permission = match object.get("permission") {
        None => None,
        Some(value) => Some(decode_permission(value)?),
    };
    let options = match object.get("options") {
        None => Map::new(),
        Some(value) => value.as_object()?.clone(),
    };
    let mut options = options;
    for (key, value) in object {
        if !AGENT_KEYS.contains(&key.as_str()) && key != "name" {
            options.insert(key.clone(), value.clone());
        }
    }
    Some(AgentV1 { fields, options, permission: merge_permission(tools, permission) })
}

/// The V1 normalisation of an agent: the `tools` booleans come first, then `permission` overrides them by key.
fn merge_permission(
    tools: Option<Vec<(String, bool)>>,
    permission: Option<Vec<(String, Rule)>>,
) -> Vec<(String, Rule)> {
    let mut merged: Vec<(String, Rule)> = Vec::new();
    for (tool, enabled) in tools.unwrap_or_default() {
        let key = if tool == "write" || tool == "patch" { "edit".to_string() } else { tool };
        let effect = if enabled { "allow" } else { "deny" };
        set_entry(&mut merged, key, Rule::Effect(effect.into()));
    }
    for (key, rule) in permission.unwrap_or_default() {
        set_entry(&mut merged, key, rule);
    }
    merged
}

fn set_entry(entries: &mut Vec<(String, Rule)>, key: String, rule: Rule) {
    match entries.iter_mut().find(|(name, _)| *name == key) {
        Some(entry) => entry.1 = rule,
        None => entries.push((key, rule)),
    }
}

fn boolean_entries(value: &Value) -> Option<Vec<(String, bool)>> {
    value
        .as_object()?
        .iter()
        .map(|(key, item)| item.as_bool().map(|flag| (key.clone(), flag)))
        .collect()
}

/// A V1 permission field: one action, or a record of actions and per-resource records. Plain-action keys refuse
/// a record.
fn decode_permission(value: &Value) -> Option<Vec<(String, Rule)>> {
    if let Some(text) = value.as_str() {
        return is_action(text).then(|| vec![("*".to_string(), Rule::Effect(text.to_string()))]);
    }
    let entries = value.as_object()?;
    let mut rules = Vec::new();
    for (key, rule) in entries {
        let decoded = match rule {
            Value::String(text) if is_action(text) => Rule::Effect(text.clone()),
            Value::Object(resources) => Rule::Pairs(resource_pairs(resources)?),
            _ => return None,
        };
        if ACTION_ONLY.contains(&key.as_str()) && !matches!(decoded, Rule::Effect(_)) {
            return None;
        }
        rules.push((key.clone(), decoded));
    }
    Some(rules)
}

fn resource_pairs(resources: &Map<String, Value>) -> Option<Vec<(String, String)>> {
    resources
        .iter()
        .map(|(resource, effect)| {
            let text = effect.as_str().filter(|text| is_action(text))?;
            Some((resource.clone(), text.to_string()))
        })
        .collect()
}

fn is_action(text: &str) -> bool {
    matches!(text, "ask" | "allow" | "deny")
}

/// A hex colour with six digits, or one of the theme colour names.
fn is_color(value: &Value) -> bool {
    let Some(text) = value.as_str() else { return false };
    let hex = text
        .strip_prefix('#')
        .is_some_and(|digits| digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()));
    hex || matches!(
        text,
        "primary" | "secondary" | "accent" | "success" | "warning" | "error" | "info"
    )
}

fn is_positive_int(value: &Value) -> bool {
    value.as_f64().is_some_and(|number| number.fract() == 0.0 && number > 0.0)
}

/// `migrateAgent` of the TypeScript loader: the V1 fields become the current agent shape.
fn migrate_agent(info: &AgentV1, as_mode: bool) -> Map<String, Value> {
    let fields = &info.fields;
    let mut body = info.options.clone();
    for key in ["temperature", "top_p"] {
        if let Some(value) = fields.get(key) {
            body.insert(key.into(), value.clone());
        }
    }
    let mut out = Map::new();
    if let Some(model) = model_selection(
        fields.get("model").and_then(Value::as_str),
        fields.get("variant").and_then(Value::as_str),
    ) {
        out.insert("model".into(), Value::Object(model));
    }
    if !body.is_empty() {
        out.insert("request".into(), json!({ "body": body }));
    }
    insert_field(&mut out, "system", fields.get("prompt"));
    insert_field(&mut out, "description", fields.get("description"));
    if as_mode {
        out.insert("mode".into(), Value::String("primary".into()));
    } else {
        insert_field(&mut out, "mode", fields.get("mode"));
    }
    insert_field(&mut out, "hidden", fields.get("hidden"));
    if let Some(color) = fields.get("color").and_then(Value::as_str) {
        let color = if color.starts_with('#') { color } else { "#aaaaaa" };
        out.insert("color".into(), Value::String(color.into()));
    }
    let steps = fields.get("steps").or_else(|| fields.get("maxSteps"));
    insert_field(&mut out, "steps", steps);
    insert_field(&mut out, "disabled", fields.get("disable"));
    insert_field(&mut out, "memory", fields.get("memory"));
    insert_field(&mut out, "skills", fields.get("skills"));
    insert_field(&mut out, "hooks", fields.get("hooks"));
    if let Some(rules) = permission_rules(&info.permission) {
        out.insert("permissions".into(), Value::Array(rules));
    }
    out
}

fn insert_field(out: &mut Map<String, Value>, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        out.insert(key.into(), value.clone());
    }
}

/// The permission rules of a V1 agent, in order, with each action in the current names. `None` when there are none.
fn permission_rules(permission: &[(String, Rule)]) -> Option<Vec<Value>> {
    let mut rules = Vec::new();
    for (key, rule) in permission {
        let action = normalize_action(key);
        match rule {
            Rule::Effect(effect) => {
                rules.push(json!({ "action": action, "resource": "*", "effect": effect }))
            }
            Rule::Pairs(pairs) => {
                for (resource, effect) in pairs {
                    rules.push(json!({ "action": action, "resource": resource, "effect": effect }));
                }
            }
        }
    }
    (!rules.is_empty()).then_some(rules)
}

/// A definition read as a V1 agent (the legacy shape of a markdown or Claude file), in the current shape. The body is
/// the prompt. `None` when the definition does not decode or the result fails the agent schema.
pub(crate) fn migrated_definition(
    name: &str,
    data: &Map<String, Value>,
    body: &str,
) -> Option<Map<String, Value>> {
    let mut object = data.clone();
    object.insert("name".into(), Value::String(name.into()));
    object.insert("prompt".into(), Value::String(body.into()));
    let info = decode_agent(&object)?;
    let migrated = migrate_agent(&info, false);
    Schema::agent()?.accepts_root(&Value::Object(migrated.clone())).then_some(migrated)
}

/// `ConfigMigrateV1.normalizeAction`: the action names of the V1 tools in the current names.
fn normalize_action(action: &str) -> String {
    match action {
        "write" | "patch" | "apply_patch" => "edit".into(),
        "task" => "subagent".into(),
        "bash" => "shell".into(),
        other => renamed_tool(other),
    }
}

pub(crate) fn renamed_tool(action: &str) -> String {
    match action {
        "experimental_image_generate" => "generate_image".into(),
        "experimental_video_generate" => "generate_video".into(),
        other => other.into(),
    }
}

/// `ConfigMigrateV1.modelSelection`: a `provider/model` reference with an optional variant, in the current
/// provider names. A variant with a `#` or an empty one is left out.
fn model_selection(input: Option<&str>, variant: Option<&str>) -> Option<Map<String, Value>> {
    let mut selection = parse_short_model(input?)?;
    let selected = selection
        .get("variant")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| variant.map(str::to_string));
    if let Some(id) = selection.get("providerID").and_then(Value::as_str).map(provider_id) {
        selection.insert("providerID".into(), Value::String(id.into()));
    }
    selection.remove("variant");
    if let Some(name) = selected.filter(|name| !name.is_empty() && !name.contains('#')) {
        selection.insert("variant".into(), Value::String(name));
    }
    Some(selection)
}

const UNSUPPORTED_PROVIDER: &[&str] = &["id", "whitelist", "blacklist"];
const UNSUPPORTED_MODEL: &[&str] = &[
    "release_date",
    "attachment",
    "reasoning",
    "reasoning_options",
    "temperature",
    "experimental",
];

/// The path with one more part at its end.
fn extend_path<'a>(path: &[&'a str], part: &'a str) -> Vec<&'a str> {
    let mut extended = path.to_vec();
    extended.push(part);
    extended
}

/// Reports a setting that the current schema does not read, when the object has it.
fn unsupported_if_present(
    object: &Map<String, Value>,
    key: &str,
    path: &[&str],
    builder: &mut Builder,
) {
    if object.contains_key(key) {
        builder.push(Kind::Unsupported, path, "omitted unsupported legacy setting");
    }
}

/// Reports the agent `name` and the model and variant of every agent or mode entry.
fn diagnose_agents(value: Option<&Value>, key: &str, builder: &mut Builder) {
    let Some(Value::Object(entries)) = value else { return };
    for (name, agent) in entries {
        let Some(agent) = agent.as_object() else { continue };
        unsupported_if_present(agent, "name", &[key, name, "name"], builder);
        diagnose_selection(agent, &[key, name], builder);
    }
}

/// A model that the reader cannot use is reported, and so is a variant that goes with a model that is unusable,
/// is empty or holds a `#`.
fn diagnose_selection(entry: &Map<String, Value>, path: &[&str], builder: &mut Builder) {
    let model = entry.get("model").and_then(Value::as_str);
    let model_valid = model.is_some_and(|text| model_selection(Some(text), None).is_some());
    if model.is_some() && !model_valid {
        builder.push(
            Kind::Unsupported,
            &extend_path(path, "model"),
            "omitted unsupported legacy model reference",
        );
    }
    let variant = entry.get("variant").and_then(Value::as_str);
    if variant.is_some_and(|variant| !model_valid || variant.is_empty() || variant.contains('#')) {
        builder.push(
            Kind::Unsupported,
            &extend_path(path, "variant"),
            "omitted unsupported legacy model variant",
        );
    }
}

/// The settings a provider and its models may hold that the current schema does not read.
fn diagnose_provider_unsupported(value: &Value, path: &[&str], builder: &mut Builder) {
    let Some(provider) = value.as_object() else { return };
    for key in UNSUPPORTED_PROVIDER {
        unsupported_if_present(provider, key, &extend_path(path, key), builder);
    }
    let Some(Value::Object(models)) = provider.get("models") else { return };
    for (name, model) in models {
        let Some(model) = model.as_object() else { continue };
        let model_path = [path, &["models", name]].concat();
        for key in UNSUPPORTED_MODEL {
            unsupported_if_present(model, key, &extend_path(&model_path, key), builder);
        }
        if model.get("status").is_some_and(|status| status != "deprecated") {
            unsupported_if_present(model, "status", &extend_path(&model_path, "status"), builder);
        }
        if model.get("interleaved").is_some_and(Value::is_boolean) {
            unsupported_if_present(
                model,
                "interleaved",
                &extend_path(&model_path, "interleaved"),
                builder,
            );
        }
        let Some(Value::Object(variants)) = model.get("variants") else { continue };
        for (variant, options) in variants {
            let Some(options) = options.as_object() else { continue };
            let variant_path = [model_path.as_slice(), &["variants", variant]].concat();
            unsupported_if_present(
                options,
                "disabled",
                &extend_path(&variant_path, "disabled"),
                builder,
            );
        }
    }
}

/// The `small_model` setting: a model reference, which becomes the model of the `title` agent.
fn small_model(object: &Map<String, Value>, builder: &mut Builder) -> Option<Map<String, Value>> {
    let value = object.get("small_model")?;
    let Some(text) = value.as_str() else {
        builder.invalid(&["small_model"]);
        return None;
    };
    let selection = model_selection(Some(text), None);
    if selection.is_none() && !text.is_empty() {
        builder.push(
            Kind::Unsupported,
            &["small_model"],
            "omitted unsupported legacy model reference",
        );
    }
    selection
}

/// The `command` setting: its entries become commands, merged with the native `commands` map.
pub(crate) fn commands(object: &Map<String, Value>, builder: &mut Builder) {
    let legacy = legacy_commands(object.get("command"), builder);
    if let Some(Value::Object(entries)) = object.get("command") {
        for (name, entry) in entries {
            if let Some(entry) = entry.as_object() {
                diagnose_selection(entry, &["command", name], builder);
            }
        }
    }
    let native = native_entries("commands", object.get("commands"), builder, native_command);
    let present = object.get("command").is_some_and(Value::is_object)
        || object.get("commands").is_some_and(Value::is_object);
    if present {
        let merged = merge_maps(legacy, native, "commands", builder);
        builder.out.insert("commands".into(), Value::Object(merged));
    }
}

fn identity(value: &Value) -> Value {
    value.clone()
}

fn native_command(command: &Value) -> Value {
    let mut command = command.clone();
    native_model_text(&mut command);
    command
}

fn legacy_commands(value: Option<&Value>, builder: &mut Builder) -> Map<String, Value> {
    let Some(value) = value else { return Map::new() };
    let Some(entries) = value.as_object() else {
        builder.invalid(&["command"]);
        return Map::new();
    };
    let mut converted = Map::new();
    for (name, command) in entries {
        match migrate_command(command) {
            Some(migrated) => {
                converted.insert(name.clone(), Value::Object(migrated));
            }
            None => builder.invalid(&["command", name]),
        }
    }
    checked_map("commands", converted, builder)
}

/// A V1 command: the template is required, the other fields are optional and typed.
fn migrate_command(value: &Value) -> Option<Map<String, Value>> {
    let object = value.as_object()?;
    let template = object.get("template")?.as_str()?;
    let description = optional(object, "description", Value::as_str)?;
    let agent = optional(object, "agent", Value::as_str)?;
    let model = optional(object, "model", Value::as_str)?;
    let variant = optional(object, "variant", Value::as_str)?;
    let subtask = optional(object, "subtask", Value::as_bool)?;
    let mut out = Map::new();
    out.insert("template".into(), Value::String(template.into()));
    if let Some(text) = description {
        out.insert("description".into(), Value::String(text.into()));
    }
    if let Some(text) = agent {
        out.insert("agent".into(), Value::String(text.into()));
    }
    if let Some(selection) = model_selection(model, variant) {
        out.insert("model".into(), Value::Object(selection));
    }
    if let Some(flag) = subtask {
        out.insert("subagent".into(), Value::Bool(flag));
    }
    Some(out)
}

/// An optional field of a fixed type: `Some(None)` when absent, `None` when present with another type.
fn optional<'a, T>(
    object: &'a Map<String, Value>,
    key: &str,
    read: fn(&'a Value) -> Option<T>,
) -> Option<Option<T>> {
    match object.get(key) {
        None => Some(None),
        Some(value) => read(value).map(Some),
    }
}

/// The `provider` setting: legacy provider entries, merged with the native `providers` map.
pub(crate) fn providers(object: &Map<String, Value>, builder: &mut Builder) {
    let legacy = legacy_providers(object.get("provider"), builder);
    let native = native_entries("providers", object.get("providers"), builder, identity);
    let present = object.get("provider").is_some_and(Value::is_object)
        || object.get("providers").is_some_and(Value::is_object);
    if present {
        let merged = merge_maps(legacy, native, "providers", builder);
        builder.out.insert("providers".into(), Value::Object(merged));
    }
}

fn legacy_providers(value: Option<&Value>, builder: &mut Builder) -> Map<String, Value> {
    let Some(value) = value else { return Map::new() };
    let Some(entries) = value.as_object() else {
        builder.invalid(&["provider"]);
        return Map::new();
    };
    let mut candidates: Vec<(String, String, Map<String, Value>)> = Vec::new();
    for (name, raw) in entries {
        diagnose_provider_unsupported(raw, &["provider", name], builder);
        if overlay_invalid(raw, name, builder) {
            continue;
        }
        let Some(migrated) = migrate_provider(name, raw) else {
            builder.invalid(&["provider", name]);
            continue;
        };
        candidates.push((name.clone(), provider_id(name).to_string(), migrated));
    }
    let current: Vec<String> = candidates
        .iter()
        .filter(|(name, destination, _)| name == destination)
        .map(|(_, destination, _)| destination.clone())
        .collect();
    let mut converted = Map::new();
    for (name, destination, migrated) in candidates {
        if name != destination && current.contains(&destination) {
            continue;
        }
        converted.insert(destination, Value::Object(migrated));
    }
    checked_map("providers", converted, builder)
}

/// Headers must be a record of strings and the body a record, or the provider is skipped.
fn overlay_invalid(raw: &Value, name: &str, builder: &mut Builder) -> bool {
    let Some(options) = raw.get("options").and_then(Value::as_object) else { return false };
    let headers_invalid = options.get("headers").is_some_and(|headers| match headers.as_object() {
        Some(map) => !map.values().all(Value::is_string),
        None => true,
    });
    let body_invalid = options.get("body").is_some_and(|body| !body.is_object());
    if headers_invalid {
        builder.invalid(&["provider", name, "options", "headers"]);
    }
    if body_invalid {
        builder.invalid(&["provider", name, "options", "body"]);
    }
    headers_invalid || body_invalid
}

/// `migrateProvider`: the standard shape, with the Azure and Vertex special cases.
fn migrate_provider(source: &str, raw: &Value) -> Option<Map<String, Value>> {
    if !provider_v1_accepted(raw) {
        return None;
    }
    let object = raw.as_object()?;
    match source {
        AZURE_LEGACY_ID => Some(migrate_azure(object)),
        VERTEX_LEGACY_ID => Some(migrate_vertex(object)),
        _ => Some(migrate_standard(object)),
    }
}

/// Whether a V1 provider decodes: the typed fields, the options and every model.
fn provider_v1_accepted(raw: &Value) -> bool {
    let Some(object) = raw.as_object() else { return false };
    let strings_ok = ["api", "name", "id", "npm"].iter().all(|key| is_string_field(object, key));
    let arrays_ok = ["env", "whitelist", "blacklist"].iter().all(|key| {
        object.get(*key).is_none_or(|value| {
            value.as_array().is_some_and(|items| items.iter().all(Value::is_string))
        })
    });
    let options_ok = object.get("options").is_none_or(provider_options_accepted);
    let models_ok = object.get("models").is_none_or(|models| {
        models.as_object().is_some_and(|map| map.values().all(model_v1_accepted))
    });
    strings_ok && arrays_ok && options_ok && models_ok
}

fn is_string_field(object: &Map<String, Value>, key: &str) -> bool {
    object.get(key).is_none_or(Value::is_string)
}

fn provider_options_accepted(value: &Value) -> bool {
    let Some(options) = value.as_object() else { return false };
    let strings =
        ["apiKey", "baseURL", "enterpriseUrl"].iter().all(|key| is_string_field(options, key));
    let flag = options.get("setCacheKey").is_none_or(Value::is_boolean);
    let timeouts = ["timeout", "headerTimeout"].iter().all(|key| {
        options.get(*key).is_none_or(|value| is_positive_int(value) || value == &Value::Bool(false))
    });
    let chunk = options.get("chunkTimeout").is_none_or(is_positive_int);
    strings && flag && timeouts && chunk
}

/// The V1 model schema. Fields this loader does not read are checked for nothing, as the V1 schema drops them.
fn model_v1_accepted(value: &Value) -> bool {
    let Some(model) = value.as_object() else { return false };
    let strings =
        ["id", "name", "family", "release_date"].iter().all(|key| is_string_field(model, key));
    let flags = ["attachment", "reasoning", "temperature", "tool_call", "experimental"]
        .iter()
        .all(|key| model.get(*key).is_none_or(Value::is_boolean));
    let interleaved = model.get("interleaved").is_none_or(|value| {
        value.is_boolean()
            || value.is_string()
            || value
                .as_object()
                .is_some_and(|object| object.get("field").is_some_and(Value::is_string))
    });
    let status = model.get("status").is_none_or(|value| {
        matches!(value.as_str(), Some("alpha" | "beta" | "deprecated" | "active"))
    });
    let cost = model.get("cost").is_none_or(cost_accepted);
    let limit = model.get("limit").is_none_or(|value| {
        value.as_object().is_some_and(|object| {
            ["context", "input", "output"].iter().all(|key| is_number_field(object, key))
        })
    });
    let modalities = model.get("modalities").is_none_or(modalities_accepted);
    let provider = model.get("provider").is_none_or(|value| {
        value
            .as_object()
            .is_some_and(|object| is_string_field(object, "npm") && is_string_field(object, "api"))
    });
    let options = model.get("options").is_none_or(Value::is_object);
    let headers = model.get("headers").is_none_or(|value| {
        value.as_object().is_some_and(|map| map.values().all(Value::is_string))
    });
    let variants = model.get("variants").is_none_or(|value| {
        value.as_object().is_some_and(|map| {
            map.values().all(|variant| {
                variant
                    .as_object()
                    .is_some_and(|object| object.get("disabled").is_none_or(Value::is_boolean))
            })
        })
    });
    strings
        && flags
        && interleaved
        && status
        && cost
        && limit
        && modalities
        && provider
        && options
        && headers
        && variants
}

fn is_number_field(object: &Map<String, Value>, key: &str) -> bool {
    object.get(key).is_none_or(Value::is_number)
}

fn cost_accepted(value: &Value) -> bool {
    let Some(cost) = value.as_object() else { return false };
    let base = is_number_field(cost, "cache_read") && is_number_field(cost, "cache_write");
    let rates = cost.get("input").is_some_and(Value::is_number)
        && cost.get("output").is_some_and(Value::is_number);
    let tier = cost.get("context_over_200k").is_none_or(|value| {
        value.as_object().is_some_and(|object| {
            object.get("input").is_some_and(Value::is_number)
                && object.get("output").is_some_and(Value::is_number)
                && is_number_field(object, "cache_read")
                && is_number_field(object, "cache_write")
        })
    });
    base && rates && tier
}

fn modalities_accepted(value: &Value) -> bool {
    let Some(object) = value.as_object() else { return false };
    ["input", "output"].iter().all(|key| {
        object.get(*key).is_none_or(|items| {
            items.as_array().is_some_and(|list| {
                list.iter().all(|item| {
                    matches!(item.as_str(), Some("text" | "audio" | "image" | "video" | "pdf"))
                })
            })
        })
    })
}

/// `migrateStandardProvider`.
fn migrate_standard(object: &Map<String, Value>) -> Map<String, Value> {
    let mut rest = object.get("options").and_then(Value::as_object).cloned().unwrap_or_default();
    let set_cache_key = rest.remove("setCacheKey");
    rest.remove("enterpriseUrl");
    let headers = rest.remove("headers");
    let body = rest.remove("body");
    let header_overlay: Option<Map<String, Value>> =
        headers.as_ref().and_then(Value::as_object).map(|map| {
            map.iter()
                .filter(|(_, value)| value.is_string())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        });
    let body_overlay: Option<Map<String, Value>> =
        body.as_ref().and_then(Value::as_object).cloned();
    let mut out = Map::new();
    insert_field(&mut out, "name", object.get("name"));
    insert_field(&mut out, "env", object.get("env"));
    if let Some(npm) = object.get("npm").and_then(Value::as_str).filter(|npm| !npm.is_empty()) {
        out.insert("package".into(), Value::String(package_specifier(npm)));
    }
    if let Some(flag) = set_cache_key {
        out.insert("compatibility".into(), json!({ "supportsPromptCacheKey": flag }));
    }
    let api = object.get("api").and_then(Value::as_str).filter(|api| !api.is_empty());
    let options_given = object.get("options").is_some_and(Value::is_object);
    if let Some(api) = api {
        let mut settings = rest.clone();
        let base = settings
            .get("baseURL")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .unwrap_or(api);
        settings.insert("baseURL".into(), Value::String(base.into()));
        out.insert("settings".into(), Value::Object(settings));
    } else if options_given {
        out.insert("settings".into(), Value::Object(rest.clone()));
    }
    if options_given {
        if let Some(headers) = header_overlay {
            out.insert("headers".into(), Value::Object(headers));
        }
        if let Some(body) = body_overlay {
            out.insert("body".into(), Value::Object(body));
        }
    }
    if let Some(models) = object.get("models").and_then(Value::as_object) {
        let npm = object.get("npm").and_then(Value::as_str);
        let converted: Map<String, Value> = models
            .iter()
            .filter_map(|(name, model)| {
                model
                    .as_object()
                    .map(|model| (name.clone(), Value::Object(migrate_model(model, npm))))
            })
            .collect();
        out.insert("models".into(), Value::Object(converted));
    }
    out
}

/// The Azure provider of the legacy name: the resource variable leaves the env list, and the compatible package gets
/// its endpoint when no API URL was given.
fn migrate_azure(object: &Map<String, Value>) -> Map<String, Value> {
    let mut migrated = migrate_standard(object);
    if let Some(Value::Array(names)) = migrated.get_mut("env") {
        names.retain(|name| name.as_str() != Some(AZURE_RESOURCE_ENV));
    }
    let api = object.get("api").and_then(Value::as_str).filter(|api| !api.is_empty());
    let compatible = object.get("npm").and_then(Value::as_str) == Some(COMPATIBLE_PACKAGE);
    if api.is_some() || !compatible {
        return migrated;
    }
    let mut settings =
        migrated.get("settings").and_then(Value::as_object).cloned().unwrap_or_default();
    settings.insert(
        "baseURL".into(),
        Value::String(
            "https://${AZURE_COGNITIVE_SERVICES_RESOURCE_NAME}.cognitiveservices.azure.com/openai"
                .into(),
        ),
    );
    migrated.insert("settings".into(), Value::Object(settings));
    migrated
}

/// The Vertex provider of the legacy name: its package moves to every model that has none, so Claude models keep
/// the Anthropic SDK.
fn migrate_vertex(object: &Map<String, Value>) -> Map<String, Value> {
    let mut migrated = migrate_standard(object);
    let package = migrated
        .remove("package")
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| aisdk(VERTEX_DEFAULT_PACKAGE));
    if let Some(Value::Object(models)) = migrated.get_mut("models") {
        for model in models.values_mut().filter_map(Value::as_object_mut) {
            if !model.get("package").and_then(Value::as_str).is_some_and(|name| !name.is_empty()) {
                model.insert("package".into(), Value::String(package.clone()));
            }
        }
    }
    migrated
}

/// `migrateModel`: the model's options split between settings and body, and its costs, limits and capabilities.
fn migrate_model(model: &Map<String, Value>, npm: Option<&str>) -> Map<String, Value> {
    let options_source = model.get("options").and_then(Value::as_object);
    let disable_binding = binding_disabled(options_source, "thinking")
        || binding_disabled(options_source, "reasoningConfig");
    let mut options = options_source.cloned();
    if let (Some(options), true) = (options.as_mut(), disable_binding) {
        clear_binding_flags(options);
    }
    let provider = model.get("provider").and_then(Value::as_object);
    let provider_npm = provider.and_then(|object| object.get("npm")).and_then(Value::as_str);
    let compatible = provider_npm.or(npm) == Some(COMPATIBLE_PACKAGE);
    let split = options.as_ref().map(|options| split_options(options, compatible));
    let settings = split.as_ref().map(|(settings, _)| settings.clone());
    let compatibility = interleaved_compatibility(model.get("interleaved"));
    let mut out = Map::new();
    insert_field(&mut out, "modelID", model.get("id"));
    insert_field(&mut out, "family", model.get("family"));
    insert_field(&mut out, "name", model.get("name"));
    if disable_binding {
        let mut flagged = compatibility.unwrap_or_default();
        flagged.insert("supportsThinkingBlockBinding".into(), Value::Bool(false));
        out.insert("compatibility".into(), Value::Object(flagged));
    } else if let Some(compatibility) = compatibility {
        out.insert("compatibility".into(), Value::Object(compatibility));
    }
    if let Some(npm) = provider_npm_of(provider).filter(|npm| !npm.is_empty()) {
        out.insert("package".into(), Value::String(package_specifier(npm)));
    }
    let api = provider
        .and_then(|object| object.get("api"))
        .and_then(Value::as_str)
        .filter(|api| !api.is_empty());
    match (api, settings) {
        (Some(api), settings) => {
            let mut settings = settings.unwrap_or_default();
            settings.insert("baseURL".into(), Value::String(api.into()));
            out.insert("settings".into(), Value::Object(settings));
        }
        (None, Some(settings)) => {
            out.insert("settings".into(), Value::Object(settings));
        }
        (None, None) => {}
    }
    if let Some(capabilities) = capabilities(model) {
        out.insert("capabilities".into(), capabilities);
    }
    insert_field(&mut out, "headers", model.get("headers"));
    if let Some((_, Some(body))) = &split {
        out.insert("body".into(), Value::Object(body.clone()));
    }
    if let Some(variants) = model.get("variants").and_then(Value::as_object) {
        let list: Vec<Value> = variants
            .iter()
            .map(|(id, variant)| {
                let mut options = variant.as_object().cloned().unwrap_or_default();
                options.remove("disabled");
                let (settings, body) = split_options(&options, compatible);
                let mut entry = Map::new();
                entry.insert("id".into(), Value::String(id.clone()));
                entry.insert("settings".into(), Value::Object(settings));
                if let Some(body) = body {
                    entry.insert("body".into(), Value::Object(body));
                }
                Value::Object(entry)
            })
            .collect();
        out.insert("variants".into(), Value::Array(list));
    }
    if let Some(cost) = model.get("cost").and_then(Value::as_object) {
        out.insert("cost".into(), Value::Array(costs(cost)));
    }
    if model.get("status").and_then(Value::as_str) == Some("deprecated") {
        out.insert("disabled".into(), Value::Bool(true));
    }
    if let Some(limit) = model.get("limit").and_then(Value::as_object) {
        out.insert("limit".into(), limit_value(limit));
    }
    out
}

fn provider_npm_of(provider: Option<&Map<String, Value>>) -> Option<&str> {
    provider.and_then(|object| object.get("npm")).and_then(Value::as_str)
}

/// Whether a model option turns the thinking block binding off: `thinking` or `reasoningConfig` says `false`.
fn binding_disabled(options: Option<&Map<String, Value>>, key: &str) -> bool {
    options
        .and_then(|options| options.get(key))
        .and_then(Value::as_object)
        .and_then(|inner| inner.get("blockBinding"))
        == Some(&Value::Bool(false))
}

/// Moves the legacy `blockBinding` opt-out out of the options: the rest of each block stays, an empty block goes.
fn clear_binding_flags(options: &mut Map<String, Value>) {
    for key in ["thinking", "reasoningConfig"] {
        let Some(inner) = options.get(key).and_then(Value::as_object) else { continue };
        if inner.get("blockBinding") != Some(&Value::Bool(false)) {
            continue;
        }
        let mut rest = inner.clone();
        rest.remove("blockBinding");
        if rest.is_empty() {
            options.remove(key);
        } else {
            options.insert(key.into(), Value::Object(rest));
        }
    }
}

/// `split`: the compatible package reads some options itself and sends the rest as the request body.
fn split_options(
    options: &Map<String, Value>,
    compatible: bool,
) -> (Map<String, Value>, Option<Map<String, Value>>) {
    if !compatible {
        return (options.clone(), None);
    }
    let settings: Map<String, Value> = options
        .iter()
        .filter(|(key, _)| COMPATIBLE_SETTINGS.contains(&key.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let body: Map<String, Value> = options
        .iter()
        .filter(|(key, _)| !COMPATIBLE_SETTINGS.contains(&key.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    (settings, (!body.is_empty()).then_some(body))
}

/// `Model.compatibility`: an interleaved reasoning field, given as a name or as `{ field }`.
fn interleaved_compatibility(value: Option<&Value>) -> Option<Map<String, Value>> {
    let field = match value? {
        Value::String(text) => text.clone(),
        Value::Object(object) => object.get("field")?.as_str()?.to_string(),
        _ => return None,
    };
    Some(Map::from_iter([("reasoningField".to_string(), Value::String(field))]))
}

fn capabilities(model: &Map<String, Value>) -> Option<Value> {
    let modalities = model.get("modalities").and_then(Value::as_object);
    let input = modalities.and_then(|object| object.get("input"));
    let output = modalities.and_then(|object| object.get("output"));
    if model.get("tool_call").is_none() && input.is_none() && output.is_none() {
        return None;
    }
    let mut out = Map::new();
    insert_field(&mut out, "tools", model.get("tool_call"));
    insert_field(&mut out, "input", input);
    insert_field(&mut out, "output", output);
    Some(Value::Object(out))
}

/// The base cost, then the cost above 200k context as its own tier.
fn costs(cost: &Map<String, Value>) -> Vec<Value> {
    let mut list = vec![cost_entry(cost, None)];
    if let Some(over) = cost.get("context_over_200k").and_then(Value::as_object) {
        list.push(cost_entry(over, Some(json!({ "type": "context", "size": 200_000 }))));
    }
    list
}

fn cost_entry(cost: &Map<String, Value>, tier: Option<Value>) -> Value {
    let mut entry = Map::new();
    if let Some(tier) = tier {
        entry.insert("tier".into(), tier);
    }
    insert_field(&mut entry, "input", cost.get("input"));
    insert_field(&mut entry, "output", cost.get("output"));
    let mut cache = Map::new();
    insert_field(&mut cache, "read", cost.get("cache_read"));
    insert_field(&mut cache, "write", cost.get("cache_write"));
    entry.insert("cache".into(), Value::Object(cache));
    Value::Object(entry)
}

/// The token limits, truncated and kept within the safe integer range.
fn limit_value(limit: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for key in ["context", "input", "output"] {
        if let Some(number) = limit.get(key).and_then(Value::as_f64) {
            out.insert(key.into(), json!(truncate_safe(number)));
        }
    }
    Value::Object(out)
}

fn truncate_safe(number: f64) -> i64 {
    let clamped = number.trunc().clamp(-POSITIVE_SAFE_LIMIT, POSITIVE_SAFE_LIMIT);
    // The clamp keeps the value inside the safe integer range, so the conversion is exact.
    clamped as i64
}

/// The `package` of a provider or model: a native `@yukioshi/ai/` entry point is kept, anything else is an AI SDK
/// package.
fn package_specifier(npm: &str) -> String {
    let name = package_name(npm);
    if name.starts_with(YUKIOSHI_NATIVE_PREFIX) { name.to_string() } else { aisdk(npm) }
}

fn package_name(value: &str) -> &str {
    if value.starts_with(YUKIOSHI_NATIVE_PREFIX) {
        return value;
    }
    value.strip_prefix(AISDK_PREFIX).unwrap_or(value)
}

fn aisdk(value: &str) -> String {
    if value.starts_with(AISDK_PREFIX) {
        value.to_string()
    } else {
        format!("{AISDK_PREFIX}{value}")
    }
}

/// The `plugin` setting: string entries stay, a `[name, options]` pair becomes `{ package, options }`. Merged in
/// front of the native `plugins` list.
pub(crate) fn plugins(object: &Map<String, Value>, builder: &mut Builder) {
    let legacy = legacy_plugins(object.get("plugin"), builder);
    let native = match object.get("plugins") {
        None => Vec::new(),
        Some(Value::Array(items)) => checked_list("plugins", items.clone(), builder),
        Some(_) => {
            builder.invalid(&["plugins"]);
            Vec::new()
        }
    };
    let present = object.get("plugin").is_some_and(Value::is_array)
        || object.get("plugins").is_some_and(Value::is_array)
        || !legacy.is_empty()
        || !native.is_empty();
    if present {
        let mut all = legacy;
        all.extend(native);
        builder.out.insert("plugins".into(), Value::Array(all));
    }
}

fn legacy_plugins(value: Option<&Value>, builder: &mut Builder) -> Vec<Value> {
    let Some(value) = value else { return Vec::new() };
    let Some(items) = value.as_array() else {
        builder.invalid(&["plugin"]);
        return Vec::new();
    };
    let converted: Vec<Value> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| match plugin_spec(item) {
            Some(spec) => Some(spec),
            None => {
                let index = index.to_string();
                builder.invalid(&["plugin", index.as_str()]);
                None
            }
        })
        .collect();
    checked_list("plugins", converted, builder)
}

fn plugin_spec(item: &Value) -> Option<Value> {
    if let Some(name) = item.as_str() {
        return Some(Value::String(name.into()));
    }
    let pair = item.as_array()?;
    let [name, options] = pair.as_slice() else { return None };
    let name = name.as_str()?;
    options.is_object().then(|| json!({ "package": name, "options": options }))
}

/// The `attachment` setting is the media setting of the first version. The native `media` setting wins when both
/// give a valid value, and the legacy one stays when the native value is refused.
pub(crate) fn media(object: &Map<String, Value>, builder: &mut Builder) {
    let Some(schema) = Schema::config() else { return };
    let mut value: Option<Value> = None;
    if let Some(legacy) = object.get("attachment") {
        match checked_media(schema, legacy) {
            Some(media) => value = Some(media),
            None => builder.invalid(&["attachment"]),
        }
    }
    if let Some(native) = object.get("media") {
        match checked_media(schema, native) {
            Some(media) => {
                if value.as_ref().is_some_and(|existing| existing != &media) {
                    builder.push(
                        Kind::Conflict,
                        &["media"],
                        "retained native value over legacy value",
                    );
                }
                value = Some(media);
            }
            None => builder.invalid(&["media"]),
        }
    }
    if let Some(media) = value {
        builder.out.insert("media".into(), media);
    }
}

/// The media value as the decoder keeps it, checked against the schema.
fn checked_media(schema: &Schema, value: &Value) -> Option<Value> {
    let node = schema.setting("media")?;
    let stripped = schema.strip_to(node, value);
    schema.accepts(node, &stripped).then_some(stripped)
}

/// Checks a map setting with the schema, as the loader checks a native one, and returns the accepted entries.
fn checked_map(
    key: &str,
    entries: Map<String, Value>,
    builder: &mut Builder,
) -> Map<String, Value> {
    let Some(schema) = Schema::config() else { return Map::new() };
    let mut holder = Map::new();
    holder.insert(key.into(), Value::Object(entries));
    schema::enforce_setting(schema, key, &mut holder, &mut builder.diagnostics);
    match holder.remove(key) {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// Checks a list setting with the schema and returns the accepted items.
fn checked_list(key: &str, items: Vec<Value>, builder: &mut Builder) -> Vec<Value> {
    let Some(schema) = Schema::config() else { return Vec::new() };
    let mut holder = Map::new();
    holder.insert(key.into(), Value::Array(items));
    schema::enforce_setting(schema, key, &mut holder, &mut builder.diagnostics);
    match holder.remove(key) {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    }
}

/// Merges two maps by name. The second one wins, and a value that differs from the first is reported.
fn merge_maps(
    legacy: Map<String, Value>,
    native: Map<String, Value>,
    path: &str,
    builder: &mut Builder,
) -> Map<String, Value> {
    let mut result = legacy;
    for (name, value) in native {
        if result.get(&name).is_some_and(|existing| existing != &value) {
            builder.push(Kind::Conflict, &[path, &name], "retained native value over legacy value");
        }
        result.insert(name, value);
    }
    result
}

/// The policy statements that name a retired action as a prefix of the resource. `integration.use` with a `mcp:`,
/// `skill:` or `plugin:` resource becomes the action of that name, with the prefix removed.
pub(crate) fn policy_action(action: &str, resource: &str) -> (String, String) {
    if action != "integration.use" {
        return (action.into(), resource.into());
    }
    let Some((prefix, rest)) = resource.split_once(':') else {
        return (action.into(), resource.into());
    };
    let renamed = match prefix {
        "mcp" => "mcp.use",
        "skill" => "skill.use",
        "plugin" => "plugin.use",
        _ => return (action.into(), resource.into()),
    };
    (renamed.into(), rest.into())
}
