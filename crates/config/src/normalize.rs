//! Turns one settings document into the current shape before the untrusted rules run. Legacy names are translated,
//! and a value that is malformed is skipped with a diagnostic, so the rest of the file still loads.
//!
//! Not ported yet (listed in the crate notes): the legacy `agent`, `mode`, `command`, `provider`, `plugin` and
//! `small_model` shapes, and the schema checks of the native shapes. Those keys are dropped with a diagnostic, so a
//! repository that uses them loses them instead of gaining anything. Unknown keys are kept as written.

use serde_json::{Map, Value};

use crate::legacy;
use crate::schema::{self, Schema};

/// What was skipped, renamed or kept as written, for a warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub kind: Kind,
    pub path: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Conflict,
    Invalid,
    Removed,
    Unsupported,
}

/// The outcome of normalizing one document.
#[derive(Debug, Clone, PartialEq)]
pub enum Normalized {
    Normalized { encoded: Map<String, Value>, diagnostics: Vec<Diagnostic> },
    Rejected { diagnostics: Vec<Diagnostic> },
}

/// Keys that are translated here, so the generic copy does not repeat them.
const TRANSLATED: &[&str] = &[
    "agent",
    "mode",
    "small_model",
    "command",
    "commands",
    "provider",
    "providers",
    "plugin",
    "plugins",
    "attachment",
    "media",
    "snapshot",
    "autoupdate",
    "autoshare",
    "reference",
    "references",
    "web_search",
    "subagent_depth",
    "lsp_tool",
    "tools",
    "permission",
    "permissions",
    "enabled_providers",
    "disabled_providers",
    "shell",
    "shell_options",
    "compaction",
    "mcp",
    "skills",
    "experimental",
    "policies",
    "agents",
    "update",
    "instructions",
    "watcher",
    "model",
    "logLevel",
    "server",
    "layout",
];

/// Experimental keys that no release reads any more.
const UNSUPPORTED_EXPERIMENTAL: &[&str] = &[
    "disable_paste_summary",
    "batch_tool",
    "openTelemetry",
    "primary_tools",
    "continue_loop_on_deny",
];

/// Provider IDs that were renamed; the new ID is used everywhere a provider is named.
pub(crate) fn provider_id(input: &str) -> &str {
    match input {
        "azure-cognitive-services" => "azure",
        "google-vertex-anthropic" => "google-vertex",
        other => other,
    }
}

pub(crate) struct Builder {
    pub(crate) out: Map<String, Value>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl Builder {
    pub(crate) fn invalid(&mut self, path: &[&str]) {
        self.push(Kind::Invalid, path, "skipped malformed recognized value");
    }

    pub(crate) fn push(&mut self, kind: Kind, path: &[&str], message: &str) {
        self.diagnostics.push(Diagnostic {
            kind,
            path: path.iter().map(|part| (*part).to_string()).collect(),
            message: message.to_string(),
        });
    }
}

/// Normalizes a parsed settings document. A document that is not an object is rejected.
pub fn normalize(input: &Value) -> Normalized {
    let Some(object) = input.as_object() else {
        let diagnostic = Diagnostic {
            kind: Kind::Invalid,
            path: vec!["$".into()],
            message: "rejected configuration because its root is not an object".into(),
        };
        return Normalized::Rejected { diagnostics: vec![diagnostic] };
    };
    let mut builder = Builder { out: Map::new(), diagnostics: Vec::new() };
    for key in ["logLevel", "server", "layout"] {
        if object.contains_key(key) {
            builder.push(Kind::Unsupported, &[key], "omitted unsupported legacy setting");
        }
    }
    translate_snapshot_and_update(object, &mut builder);
    translate_share_and_media(object, &mut builder);
    translate_references(object, &mut builder);
    translate_web_search(object, &mut builder);
    translate_permissions(object, &mut builder);
    translate_providers_policies(object, &mut builder);
    translate_skills(object, &mut builder);
    translate_mcp(object, &mut builder);
    translate_compaction(object, &mut builder);
    translate_experimental(object, &mut builder);
    translate_shell(object, &mut builder);
    translate_instructions_and_watcher(object, &mut builder);
    legacy::media(object, &mut builder);
    legacy::commands(object, &mut builder);
    legacy::agents(object, &mut builder);
    legacy::providers(object, &mut builder);
    legacy::plugins(object, &mut builder);
    translate_model(object, &mut builder);
    copy_remaining(object, &mut builder);
    let Some(schema) = Schema::config() else {
        let diagnostic = Diagnostic {
            kind: Kind::Invalid,
            path: vec!["$".into()],
            message: "rejected configuration because the settings schema could not be read".into(),
        };
        return Normalized::Rejected { diagnostics: vec![diagnostic] };
    };
    enforce_shapes(schema, &mut builder);
    Normalized::Normalized { encoded: builder.out, diagnostics: builder.diagnostics }
}

/// Every top-level setting of the output is checked against the settings schema, so a value of the wrong type is
/// skipped the same way the TypeScript loader skips it. Unknown keys are not in the schema and stay as written.
fn enforce_shapes(schema: &Schema, builder: &mut Builder) {
    let keys: Vec<String> = builder.out.keys().cloned().collect();
    for key in keys {
        schema::enforce_native_setting(schema, &key, &mut builder.out, &mut builder.diagnostics);
    }
}

fn translate_snapshot_and_update(object: &Map<String, Value>, builder: &mut Builder) {
    if let Some(value) = object.get("snapshot") {
        match value {
            Value::Bool(_) => {
                builder.out.insert("snapshots".into(), value.clone());
            }
            _ => builder.invalid(&["snapshot"]),
        }
    }
    let legacy = object.get("autoupdate").map(|value| match value {
        Value::Bool(true) => Some("auto"),
        Value::Bool(false) => Some("disable"),
        Value::String(text) if text == "notify" => Some("notify"),
        _ => None,
    });
    let native = object
        .get("update")
        .and_then(Value::as_str)
        .filter(|text| matches!(*text, "auto" | "disable" | "notify"));
    if object.contains_key("update") && native.is_none() {
        builder.invalid(&["update"]);
    }
    let chosen = native.or_else(|| legacy.flatten());
    if let Some(update) = chosen {
        builder.out.insert("update".into(), Value::String(update.into()));
    } else if legacy.is_some() {
        builder.invalid(&["autoupdate"]);
    }
}

/// `autoshare: true` means `share: "auto"`. A native `share` is copied later and overrides it.
fn translate_share_and_media(object: &Map<String, Value>, builder: &mut Builder) {
    if let Some(value) = object.get("autoshare") {
        match value {
            Value::Bool(true) => {
                builder.out.insert("share".into(), Value::String("auto".into()));
            }
            Value::Bool(false) => {}
            _ => builder.invalid(&["autoshare"]),
        }
    }
}

/// The legacy `reference` map and the native `references` map are merged; the native entry wins.
fn translate_references(object: &Map<String, Value>, builder: &mut Builder) {
    let legacy = object.get("reference");
    let native = object.get("references");
    if legacy.is_none() && native.is_none() {
        return;
    }
    let mut merged = Map::new();
    for (name, value) in [("reference", legacy), ("references", native)] {
        match value {
            Some(Value::Object(entries)) => {
                for (key, item) in entries {
                    merged.insert(key.clone(), item.clone());
                }
            }
            Some(_) => builder.invalid(&[name]),
            None => {}
        }
    }
    if legacy.is_some_and(Value::is_object) || native.is_some_and(Value::is_object) {
        builder.out.insert("references".into(), Value::Object(merged));
    }
}

fn translate_web_search(object: &Map<String, Value>, builder: &mut Builder) {
    let Some(value) = object.get("web_search") else { return };
    let Some(search) = value.as_object() else {
        builder.invalid(&["web_search"]);
        return;
    };
    let enabled = search.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let websearch = if enabled {
        let provider = search.get("provider").and_then(Value::as_str).unwrap_or("exa");
        serde_json::json!({ "provider": provider })
    } else {
        Value::Bool(false)
    };
    builder.out.insert("websearch".into(), websearch);
}

/// Legacy `tools` (boolean per action) and `permission` (allow/ask/deny) become permission rules, first, then the
/// native `permissions` list with renamed tools.
fn translate_permissions(object: &Map<String, Value>, builder: &mut Builder) {
    let mut rules: Vec<Value> = Vec::new();
    if let Some(tools) = object.get("tools") {
        match tools.as_object() {
            Some(entries) => {
                for (action, raw) in entries {
                    match raw.as_bool() {
                        Some(enabled) => rules.push(rule(
                            &normalize_action(action),
                            "*",
                            if enabled { "allow" } else { "deny" },
                        )),
                        None => builder.invalid(&["tools", action]),
                    }
                }
            }
            None => builder.invalid(&["tools"]),
        }
    }
    if let Some(permission) = object.get("permission") {
        legacy_permission(permission, &mut rules, builder);
    }
    if let Some(native) = object.get("permissions") {
        match native.as_array() {
            Some(items) => rules.extend(
                items
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| native_rule(item, &index.to_string(), builder)),
            ),
            None => builder.invalid(&["permissions"]),
        }
    }
    if !rules.is_empty() || object.get("permissions").is_some_and(Value::is_array) {
        builder.out.insert("permissions".into(), Value::Array(rules));
    }
}

fn legacy_permission(permission: &Value, rules: &mut Vec<Value>, builder: &mut Builder) {
    match permission {
        Value::String(effect) => match valid_effect(effect) {
            Some(effect) => rules.push(rule("*", "*", effect)),
            None => builder.invalid(&["permission"]),
        },
        Value::Object(entries) => {
            for (action, raw) in entries {
                match raw {
                    Value::String(effect) => match valid_effect(effect) {
                        Some(effect) => rules.push(rule(&normalize_action(action), "*", effect)),
                        None => builder.invalid(&["permission", action]),
                    },
                    Value::Object(resources) => {
                        for (resource, effect) in resources {
                            match effect.as_str().and_then(valid_effect) {
                                Some(effect) => {
                                    rules.push(rule(&normalize_action(action), resource, effect))
                                }
                                None => builder.invalid(&["permission", action]),
                            }
                        }
                    }
                    _ => builder.invalid(&["permission", action]),
                }
            }
        }
        _ => builder.invalid(&["permission"]),
    }
}

fn valid_effect(effect: &str) -> Option<&'static str> {
    match effect {
        "allow" => Some("allow"),
        "ask" => Some("ask"),
        "deny" => Some("deny"),
        _ => None,
    }
}

fn rule(action: &str, resource: &str, effect: &str) -> Value {
    serde_json::json!({ "action": action, "resource": resource, "effect": effect })
}

/// A native rule with a renamed tool; a rule missing a string field or with an unknown effect is skipped.
fn native_rule(item: &Value, index: &str, builder: &mut Builder) -> Option<Value> {
    let Some(entry) = item.as_object() else {
        builder.invalid(&["permissions", index]);
        return None;
    };
    let action = entry.get("action").and_then(Value::as_str);
    let resource = entry.get("resource").and_then(Value::as_str);
    let effect = entry.get("effect").and_then(Value::as_str).and_then(valid_effect);
    match (action, resource, effect) {
        (Some(action), Some(resource), Some(effect)) => {
            Some(rule(&renamed_tool(action), resource, effect))
        }
        _ => {
            builder.invalid(&["permissions", index]);
            None
        }
    }
}

/// Maps v1 permission and tool names onto their current action names.
pub fn normalize_action(action: &str) -> String {
    match action {
        "write" | "patch" | "apply_patch" => "edit".into(),
        "task" => "subagent".into(),
        "bash" => "shell".into(),
        other => renamed_tool(other),
    }
}

/// The media tools dropped their experimental prefix.
pub fn renamed_tool(action: &str) -> String {
    match action {
        "experimental_image_generate" => "generate_image".into(),
        "experimental_video_generate" => "generate_video".into(),
        other => other.into(),
    }
}

/// `enabled_providers` and `disabled_providers` become policy statements, placed before the native ones.
fn translate_providers_policies(object: &Map<String, Value>, builder: &mut Builder) {
    let mut generated: Vec<Value> = Vec::new();
    if let Some(enabled) = object.get("enabled_providers") {
        match enabled.as_array() {
            Some(items) => {
                let values = provider_names(items);
                if items.is_empty() || !values.is_empty() {
                    generated.push(serde_json::json!({ "action": "provider.use", "resource": "*", "effect": "deny" }));
                    for name in values.iter() {
                        generated.push(serde_json::json!({
                            "action": "provider.use",
                            "resource": provider_id(name),
                            "effect": "allow",
                        }));
                    }
                }
            }
            None => builder.invalid(&["enabled_providers"]),
        }
    }
    if let Some(disabled) = object.get("disabled_providers") {
        match disabled.as_array() {
            Some(items) => {
                for name in provider_names(items) {
                    generated.push(serde_json::json!({
                        "action": "provider.use",
                        "resource": provider_id(&name),
                        "effect": "deny",
                    }));
                }
            }
            None => builder.invalid(&["disabled_providers"]),
        }
    }
    let experimental =
        object.get("experimental").and_then(Value::as_object).and_then(|map| map.get("policies"));
    let listed = object.get("policies");
    let array_given =
        experimental.is_some_and(Value::is_array) || listed.is_some_and(Value::is_array);
    if generated.is_empty() && !array_given && experimental.is_none() && listed.is_none() {
        return;
    }
    let mut all = generated;
    if let Some(value) = experimental {
        all.extend(policy_items(value, &["experimental", "policies"], builder));
    }
    if let Some(value) = listed {
        all.extend(policy_items(value, &["policies"], builder));
    }
    if !all.is_empty() || array_given {
        builder.out.insert("policies".into(), Value::Array(all));
    }
}

/// The statements of one policy list. A list that is not an array, or a statement the schema refuses, is skipped with
/// a diagnostic that names its path, as the schema loader does.
fn policy_items(value: &Value, path: &[&str], builder: &mut Builder) -> Vec<Value> {
    let Some(items) = value.as_array() else {
        builder.invalid(path);
        return Vec::new();
    };
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            if let Some(statement) = valid_policy(item) {
                return Some(statement);
            }
            let index = index.to_string();
            let full: Vec<&str> =
                path.iter().copied().chain(std::iter::once(index.as_str())).collect();
            builder.invalid(&full);
            None
        })
        .collect()
}

/// The actions a policy statement may name. Any other action is a statement the loader does not know, so it is dropped.
const POLICY_ACTIONS: &[&str] = &[
    "provider.use",
    "tool.use",
    "experimental.tool.auto",
    "experimental.permission.save",
    "experimental.server.pair",
    "integration.connect",
    "integration.use",
    "mcp.use",
    "skill.use",
    "plugin.use",
    "websearch.use",
];

/// A policy statement with a known action, a string resource and an `allow` or `deny` effect.
fn valid_policy(item: &Value) -> Option<Value> {
    let action = item.get("action").and_then(Value::as_str)?;
    let resource = item.get("resource").and_then(Value::as_str)?;
    let effect = item.get("effect").and_then(Value::as_str)?;
    if !POLICY_ACTIONS.contains(&action) || !(effect == "allow" || effect == "deny") {
        return None;
    }
    let (action, resource) = legacy::policy_action(action, resource);
    Some(serde_json::json!({ "action": action, "resource": resource, "effect": effect }))
}

fn provider_names(items: &[Value]) -> Vec<String> {
    items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()
}

fn translate_skills(object: &Map<String, Value>, builder: &mut Builder) {
    let Some(skills) = object.get("skills") else { return };
    let list = match skills {
        Value::Array(items) => string_items(items, &["skills"], builder),
        Value::Object(entries) => {
            // A `learning` block that is already written wins over the old `skills.learn` list.
            if let Some(learn) = entries.get("learn").filter(|_| !object.contains_key("learning")) {
                builder.out.insert("learning".into(), serde_json::json!({ "skills": learn }));
            }
            let mut joined = Vec::new();
            for key in ["paths", "urls"] {
                match entries.get(key) {
                    None => {}
                    Some(Value::Array(items)) => {
                        joined.extend(string_items(items, &["skills", key], builder))
                    }
                    Some(_) => builder.invalid(&["skills", key]),
                }
            }
            joined
        }
        _ => {
            builder.invalid(&["skills"]);
            return;
        }
    };
    builder.out.insert("skills".into(), Value::Array(list));
}

/// The string entries of a list. Each entry that is not a string is skipped with a diagnostic that names its index.
fn string_items(items: &[Value], path: &[&str], builder: &mut Builder) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            if item.is_string() {
                return Some(item.clone());
            }
            let index = index.to_string();
            let full: Vec<&str> =
                path.iter().copied().chain(std::iter::once(index.as_str())).collect();
            builder.invalid(&full);
            None
        })
        .collect()
}

fn translate_instructions_and_watcher(object: &Map<String, Value>, builder: &mut Builder) {
    if let Some(instructions) = object.get("instructions") {
        match instructions.as_array() {
            Some(items) => {
                let list = string_items(items, &["instructions"], builder);
                builder.out.insert("instructions".into(), Value::Array(list));
            }
            None => builder.invalid(&["instructions"]),
        }
    }
    let Some(watcher) = object.get("watcher") else { return };
    let Some(entries) = watcher.as_object() else {
        builder.invalid(&["watcher"]);
        return;
    };
    let value = match entries.get("ignore") {
        None => Value::Object(Map::new()),
        Some(Value::Array(items)) => {
            serde_json::json!({ "ignore": string_items(items, &["watcher", "ignore"], builder) })
        }
        Some(_) => {
            builder.invalid(&["watcher", "ignore"]);
            Value::Object(Map::new())
        }
    };
    builder.out.insert("watcher".into(), value);
}

/// `compaction`: the 0.4.2 names `reserved`, `preserve_recent_tokens` and the top-level `keep` map onto `buffer` and
/// `keep.tokens`. Each value is checked against its own schema, so a bad one is skipped alone.
fn translate_compaction(object: &Map<String, Value>, builder: &mut Builder) {
    let Some(compaction) = object.get("compaction") else { return };
    let Some(entries) = compaction.as_object() else {
        builder.invalid(&["compaction"]);
        return;
    };
    let Some(schema) = Schema::config() else { return };
    let Some(node) = schema.setting("compaction") else { return };
    if entries.contains_key("tail_turns") {
        builder.push(
            Kind::Unsupported,
            &["compaction", "tail_turns"],
            "omitted unsupported legacy setting",
        );
    }
    if entries.contains_key("prune") {
        builder.push(
            Kind::Unsupported,
            &["compaction", "prune"],
            "omitted unsupported legacy setting",
        );
    }
    let mut result = Map::new();
    for key in ["auto", "background"] {
        if let Some(value) = entries.get(key) {
            checked_into(
                schema,
                schema.property(node, key),
                value,
                &["compaction", key],
                &mut result,
                key,
                builder,
            );
        }
    }
    let keep_node = schema.property(node, "keep");
    let native_keep = entries.get("keep").and_then(Value::as_object);
    if entries.contains_key("keep") && native_keep.is_none() {
        builder.invalid(&["compaction", "keep"]);
    }
    let tokens_node = keep_node.and_then(|keep| schema.property(keep, "tokens"));
    let legacy_tokens = entries.get("preserve_recent_tokens").and_then(|value| {
        checked(schema, tokens_node, value, &["compaction", "preserve_recent_tokens"], builder)
    });
    let native_tokens = native_keep.and_then(|keep| keep.get("tokens")).and_then(|value| {
        checked(schema, tokens_node, value, &["compaction", "keep", "tokens"], builder)
    });
    if let Some(tokens) = native_tokens.or(legacy_tokens) {
        result.insert("keep".into(), serde_json::json!({ "tokens": tokens }));
    }
    let buffer_node = schema.property(node, "buffer");
    let legacy_buffer = entries.get("reserved").and_then(|value| {
        checked(schema, buffer_node, value, &["compaction", "reserved"], builder)
    });
    let native_buffer = entries
        .get("buffer")
        .and_then(|value| checked(schema, buffer_node, value, &["compaction", "buffer"], builder));
    if let Some(buffer) = native_buffer.or(legacy_buffer) {
        result.insert("buffer".into(), buffer);
    }
    if !result.is_empty() || entries.is_empty() {
        builder.out.insert("compaction".into(), Value::Object(result));
    }
}

/// The value when its schema accepts it; otherwise a diagnostic at `path` and nothing.
fn checked(
    schema: &Schema,
    node: Option<&Value>,
    value: &Value,
    path: &[&str],
    builder: &mut Builder,
) -> Option<Value> {
    match node {
        Some(node) if schema.accepts(node, value) => Some(value.clone()),
        _ => {
            builder.invalid(path);
            None
        }
    }
}

fn checked_into(
    schema: &Schema,
    node: Option<&Value>,
    value: &Value,
    path: &[&str],
    result: &mut Map<String, Value>,
    key: &str,
    builder: &mut Builder,
) {
    if let Some(valid) = checked(schema, node, value, path, builder) {
        result.insert(key.into(), valid);
    }
}

/// Legacy `mcp` entries (`enabled`-only, or a bare server) and the `servers` map become one `mcp` block.
fn translate_mcp(object: &Map<String, Value>, builder: &mut Builder) {
    let mut timeout = Map::new();
    if let Some(value) = object.get("experimental").and_then(|value| value.get("mcp_timeout")) {
        match value.as_u64().filter(|number| *number > 0) {
            Some(number) => {
                timeout.insert("catalog".into(), Value::from(number));
                timeout.insert("execution".into(), Value::from(number));
            }
            None => builder.invalid(&["experimental", "mcp_timeout"]),
        }
    }
    let Some(mcp) = object.get("mcp") else {
        if !timeout.is_empty() {
            builder.out.insert("mcp".into(), serde_json::json!({ "timeout": timeout }));
        }
        return;
    };
    let Some(entries) = mcp.as_object() else {
        builder.invalid(&["mcp"]);
        return;
    };
    let mut legacy = Map::new();
    let mut native = Map::new();
    for (name, value) in entries {
        if is_enabled_only(value) {
            let enabled = value.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            legacy.insert(name.clone(), serde_json::json!({ "disabled": !enabled }));
        } else if name == "servers" && !is_direct_legacy(value) {
            copy_servers(value, &mut native, builder);
        } else if name == "timeout" && !is_direct_legacy(value) {
            normalize_mcp_timeout(value, &mut timeout, builder);
        } else if let Some(server) = legacy_server(value) {
            legacy.insert(name.clone(), server);
        } else {
            builder.invalid(&["mcp", name]);
        }
    }
    for (name, server) in native {
        legacy.insert(name, server);
    }
    if legacy.is_empty() && timeout.is_empty() {
        // An empty `mcp` object is kept as it is; entries that were all skipped leave no block.
        if entries.is_empty() {
            builder.out.insert("mcp".into(), Value::Object(Map::new()));
        }
        return;
    }
    let mut block = Map::new();
    if !timeout.is_empty() {
        block.insert("timeout".into(), Value::Object(timeout));
    }
    if !legacy.is_empty() {
        block.insert("servers".into(), Value::Object(legacy));
    }
    builder.out.insert("mcp".into(), Value::Object(block));
}

fn is_enabled_only(value: &Value) -> bool {
    value.as_object().is_some_and(|entry| {
        !entry.contains_key("type") && entry.get("enabled").is_some_and(Value::is_boolean)
    })
}

fn is_direct_legacy(value: &Value) -> bool {
    value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "local" || kind == "remote")
}

fn copy_servers(value: &Value, native: &mut Map<String, Value>, builder: &mut Builder) {
    let Some(entries) = value.as_object() else {
        builder.invalid(&["mcp", "servers"]);
        return;
    };
    for (name, server) in entries {
        native.insert(name.clone(), with_env_alias(&expand_timeout(server)));
    }
}

/// A bare-number timeout bounds every phase, as in the v1 settings.
fn expand_timeout(server: &Value) -> Value {
    let mut server = server.clone();
    if let Some(number) = server.get("timeout").and_then(Value::as_u64) {
        server["timeout"] =
            serde_json::json!({ "startup": number, "catalog": number, "execution": number });
    }
    server
}

/// `env` is the second name of `environment`; a key both give takes the `environment` value.
fn with_env_alias(server: &Value) -> Value {
    let (Some(entries), Some(env)) =
        (server.as_object(), server.get("env").and_then(Value::as_object))
    else {
        return server.clone();
    };
    let mut result = entries.clone();
    result.remove("env");
    let mut environment = env.clone();
    if let Some(own) = entries.get("environment").and_then(Value::as_object) {
        for (key, value) in own {
            environment.insert(key.clone(), value.clone());
        }
    }
    result.insert("environment".into(), Value::Object(environment));
    Value::Object(result)
}

fn normalize_mcp_timeout(value: &Value, timeout: &mut Map<String, Value>, builder: &mut Builder) {
    if let Some(number) = value.as_u64() {
        for key in ["startup", "catalog", "execution"] {
            timeout.insert(key.into(), Value::from(number));
        }
        return;
    }
    let Some(entries) = value.as_object() else {
        builder.invalid(&["mcp", "timeout"]);
        return;
    };
    let recognized: Vec<&str> = ["startup", "catalog", "execution"]
        .into_iter()
        .filter(|key| entries.contains_key(*key))
        .collect();
    if !entries.is_empty() && recognized.is_empty() {
        builder.invalid(&["mcp", "timeout"]);
        return;
    }
    for key in recognized {
        timeout.insert(key.into(), entries[key].clone());
    }
}

/// A legacy server: the `enabled` flag becomes `disabled`, and the old `env` alias is read.
fn legacy_server(value: &Value) -> Option<Value> {
    let entries = value.as_object()?;
    let mut server = expand_timeout(&with_env_alias(value));
    let map = server.as_object_mut()?;
    // The old `disabled` key is not read: only `enabled` decides, as in the v1 settings.
    map.remove("disabled");
    map.remove("enabled");
    if let Some(enabled) = entries.get("enabled").and_then(Value::as_bool) {
        map.insert("disabled".into(), Value::Bool(!enabled));
    }
    Some(server)
}

fn translate_experimental(object: &Map<String, Value>, builder: &mut Builder) {
    let mut result = Map::new();
    let experimental = object.get("experimental");
    if let Some(value) = experimental {
        match value.as_object() {
            Some(entries) => {
                for (key, item) in entries {
                    if matches!(key.as_str(), "policies" | "mcp_timeout") {
                        continue;
                    }
                    if UNSUPPORTED_EXPERIMENTAL.contains(&key.as_str()) {
                        builder.push(
                            Kind::Unsupported,
                            &["experimental", key],
                            "omitted unsupported legacy setting",
                        );
                        continue;
                    }
                    if matches!(key.as_str(), "automations" | "schedules") {
                        builder.push(
                            Kind::Removed,
                            &["experimental", key],
                            "Use the top-level automations setting.",
                        );
                        continue;
                    }
                    result.insert(key.clone(), item.clone());
                }
            }
            None => builder.invalid(&["experimental"]),
        }
    }
    for key in ["subagent_depth", "lsp_tool"] {
        let Some(value) = object.get(key) else { continue };
        if let Some(existing) = result.get(key) {
            if existing != value {
                builder.push(
                    Kind::Conflict,
                    &["experimental", key],
                    "two settings give different values",
                );
            }
            continue;
        }
        result.insert(key.into(), value.clone());
    }
    let empty_object =
        experimental.is_some_and(|value| value.as_object().is_some_and(Map::is_empty));
    if !result.is_empty() || empty_object {
        builder.out.insert("experimental".into(), Value::Object(result));
    }
}

fn translate_shell(object: &Map<String, Value>, builder: &mut Builder) {
    // A plain `shell` string is a native setting and is copied as written.
    if let Some(name) = object.get("shell").filter(|value| value.is_string()) {
        builder.out.insert("shell".into(), name.clone());
    }
    if object.get("shell").is_some_and(|value| !value.is_string() && !value.is_object()) {
        builder.invalid(&["shell"]);
    }
    let legacy = object.get("shell").filter(|value| value.is_object()).cloned();
    if let Some(native) = object.get("shell_options") {
        builder.out.insert("shell_options".into(), native.clone());
    } else if let Some(legacy) = legacy {
        builder.out.insert("shell_options".into(), legacy);
    }
}

/// A model is `provider/model`, optionally `#variant`, or an object with `providerID` and `model`. A value of another
/// shape is skipped, so the setting is simply absent.
fn translate_model(object: &Map<String, Value>, builder: &mut Builder) {
    let Some(value) = object.get("model") else { return };
    match model_selection(value) {
        Some(mut selection) => {
            if let Some(id) = selection
                .get("providerID")
                .and_then(Value::as_str)
                .map(|id| provider_id(id).to_string())
            {
                selection.insert("providerID".into(), Value::String(id));
            }
            builder.out.insert("model".into(), Value::Object(selection));
        }
        None => builder.invalid(&["model"]),
    }
}

fn model_selection(value: &Value) -> Option<Map<String, Value>> {
    match value {
        Value::String(text) => parse_short_model(text),
        Value::Object(entries) => {
            let provider = entries.get("providerID")?.as_str()?;
            let model = entries.get("model")?.as_str()?;
            let variant = match entries.get("variant") {
                None => None,
                Some(item) => {
                    Some(item.as_str().filter(|name| !name.is_empty() && !name.contains('#'))?)
                }
            };
            let valid = !provider.is_empty()
                && !provider.contains(['/', '#'])
                && !model.is_empty()
                && !model.contains('#');
            if !valid {
                return None;
            }
            let mut selection = Map::new();
            selection.insert("providerID".into(), Value::String(provider.into()));
            selection.insert("model".into(), Value::String(model.into()));
            if let Some(name) = variant {
                selection.insert("variant".into(), Value::String(name.into()));
            }
            Some(selection)
        }
        _ => None,
    }
}

/// `provider/model` or `provider/model#variant`, with the provider before the first slash.
pub(crate) fn parse_short_model(text: &str) -> Option<Map<String, Value>> {
    let (provider, rest) = text.split_once('/')?;
    if provider.is_empty() || provider.contains('#') {
        return None;
    }
    let (model, variant) = match rest.split_once('#') {
        Some((model, variant)) => (model, Some(variant)),
        None => (rest, None),
    };
    if model.is_empty() || variant.is_some_and(|name| name.is_empty() || name.contains('#')) {
        return None;
    }
    let mut selection = Map::new();
    selection.insert("providerID".into(), Value::String(provider.into()));
    selection.insert("model".into(), Value::String(model.into()));
    if let Some(name) = variant {
        selection.insert("variant".into(), Value::String(name.into()));
    }
    Some(selection)
}

fn copy_remaining(object: &Map<String, Value>, builder: &mut Builder) {
    for (key, value) in object {
        if TRANSLATED.contains(&key.as_str()) {
            continue;
        }
        builder.out.insert(key.clone(), value.clone());
    }
}
