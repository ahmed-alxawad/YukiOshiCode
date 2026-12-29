//! The settings schema of the TypeScript loader, as JSON Schema. The files in `src/schema/` are written by
//! `tests/golden/make.ts` from `packages/schema`, so the checks here follow the same shapes as the loader.
//!
//! Only the keywords the export uses are read. A schema that uses any other keyword refuses every value, so an
//! unknown shape is never accepted by accident.

use std::collections::HashMap;
use std::sync::OnceLock;

use fancy_regex::Regex;
use serde_json::{Map, Value};

use crate::normalize::{Diagnostic, Kind};

const CONFIG_SCHEMA: &str = include_str!("schema/config.json");
const AGENT_SCHEMA: &str = include_str!("schema/agent.json");

/// The definition of the settings document, and of one agent definition, inside each export.
const CONFIG_ROOT: &str = "Config.InfoEncoded";
const AGENT_ROOT: &str = "Config.AgentEncoded";

/// Keywords that only describe a schema and never decide whether a value is accepted.
/// `x-open` is written by `tests/golden/make.ts` on a struct that keeps the keys it does not name.
const ANNOTATIONS: &[&str] =
    &["description", "title", "identifier", "$schema", "dialect", "default", "examples", "x-open"];

/// Keywords this module reads. Any other keyword makes the schema refuse everything.
const KEYWORDS: &[&str] = &[
    "$ref",
    "type",
    "enum",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "anyOf",
    "allOf",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "pattern",
    "minLength",
    "minItems",
];

/// Nesting deeper than this refuses the value, so a hostile file cannot run the checks out of stack.
const MAX_DEPTH: usize = 64;

/// One exported schema with its definitions, and the compiled patterns it uses.
pub struct Schema {
    document: Value,
    root: &'static str,
    patterns: HashMap<String, Option<Regex>>,
}

/// How the TypeScript loader decodes a top-level setting: as one value, entry by entry for a map, or item by item for
/// a list. A bad entry is then skipped alone instead of the whole setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Whole,
    Map,
    List,
    /// A boolean that switches the domain on or off, or a map of entries by name (formatter and lsp).
    Selection,
    /// The MCP block: its timeout as a whole, and each server of `servers` on its own.
    Mcp,
    /// An object of named settings, each checked on its own (experimental). A name the schema does not know stays.
    Fields,
}

/// The shape each top-level setting is decoded with in `packages/core/src/config/normalize.ts`.
pub fn shape_of(key: &str) -> Shape {
    match key {
        "agents" | "commands" | "providers" | "identities" | "references" => Shape::Map,
        "instructions" | "plugins" => Shape::List,
        "formatter" | "lsp" => Shape::Selection,
        "mcp" => Shape::Mcp,
        "experimental" => Shape::Fields,
        _ => Shape::Whole,
    }
}

impl Schema {
    /// Reads an export. A document that is not JSON, or has no root definition, gives `None`.
    fn parse(text: &str, root: &str) -> Option<Schema> {
        let document: Value = serde_json::from_str(text).ok()?;
        let definitions = document.get("definitions")?.as_object()?;
        if !definitions.contains_key(root) {
            return None;
        }
        let mut schema = Schema { document, root: root_static(root)?, patterns: HashMap::new() };
        let mut found = Vec::new();
        collect_patterns(schema.document.get("definitions").unwrap_or(&Value::Null), &mut found);
        for pattern in found {
            let compiled = Regex::new(&pattern).ok();
            schema.patterns.insert(pattern, compiled);
        }
        Some(schema)
    }

    /// The settings schema: the root of `packages/schema/src/config.ts`.
    pub fn config() -> Option<&'static Schema> {
        static CONFIG: OnceLock<Option<Schema>> = OnceLock::new();
        CONFIG.get_or_init(|| Schema::parse(CONFIG_SCHEMA, CONFIG_ROOT)).as_ref()
    }

    /// The agent definition schema: the root of `packages/schema/src/config/agent.ts`.
    pub fn agent() -> Option<&'static Schema> {
        static AGENT: OnceLock<Option<Schema>> = OnceLock::new();
        AGENT.get_or_init(|| Schema::parse(AGENT_SCHEMA, AGENT_ROOT)).as_ref()
    }

    /// The schema of one top-level setting of the settings document, if the schema names it.
    pub fn setting(&self, key: &str) -> Option<&Value> {
        self.document.get("definitions")?.get(self.root)?.get("properties")?.get(key)
    }

    /// The schema of one property of an object schema, following `$ref` links.
    pub fn property<'a>(&'a self, node: &'a Value, name: &str) -> Option<&'a Value> {
        self.direct(node)?.get("properties")?.get(name)
    }

    /// The object branch of an `anyOf` schema, or the schema itself when it is an object.
    fn object_branch<'a>(&'a self, node: &'a Value) -> Option<&'a Value> {
        let node = self.direct(node)?;
        if let Some(branches) = node.get("anyOf").and_then(Value::as_array) {
            return branches
                .iter()
                .filter_map(|branch| self.direct(branch))
                .find(|branch| branch.get("type").and_then(Value::as_str) == Some("object"));
        }
        (node.get("type").and_then(Value::as_str) == Some("object")).then_some(node)
    }

    /// Follows `$ref` links to the schema they name, so the keyword that decides the shape can be read.
    fn direct<'a>(&'a self, node: &'a Value) -> Option<&'a Value> {
        match node.get("$ref").and_then(Value::as_str) {
            Some(reference) => self.resolve(reference),
            None => Some(node),
        }
    }

    /// The definition of the agent root, which the agent schema checks a whole agent against.
    pub fn setting_root(&self) -> Option<&Value> {
        self.document.get("definitions")?.get(self.root)
    }

    /// The value as the TypeScript decoder keeps it: a key that a struct-like node does not name is dropped at every
    /// depth, and a union keeps the first branch that accepts the stripped value. A value that fits no branch is
    /// returned as it is, so the caller's check refuses it. Maps are not entered: their entries are left as they are.
    pub fn strip_to(&self, node: &Value, value: &Value) -> Value {
        self.strip_at(node, value, 0, false)
    }

    /// As `strip_to`, and also inside every map of the value: the entries of a map are structs of their own (the
    /// providers, for one), so the keys they do not name are dropped too.
    pub fn strip_native(&self, node: &Value, value: &Value) -> Value {
        self.strip_at(node, value, 0, true)
    }

    fn strip_at(&self, node: &Value, value: &Value, depth: usize, deep: bool) -> Value {
        if depth > MAX_DEPTH {
            return value.clone();
        }
        let Some(resolved) = self.direct(node) else {
            return value.clone();
        };
        if let Some(branches) = resolved.get("anyOf").and_then(Value::as_array) {
            for branch in branches {
                let stripped = self.strip_at(branch, value, depth + 1, deep);
                if self.accepts(branch, &stripped) {
                    return stripped;
                }
            }
            return value.clone();
        }
        match value {
            Value::Object(object) => self.strip_object(resolved, object, depth, deep),
            Value::Array(items) => match resolved.get("items") {
                Some(item_node) => Value::Array(
                    items
                        .iter()
                        .map(|item| self.strip_at(item_node, item, depth + 1, deep))
                        .collect(),
                ),
                None => value.clone(),
            },
            _ => value.clone(),
        }
    }

    /// One object. A struct keeps only the keys it names, unless it is marked open; a map (no named keys) keeps its
    /// keys and, when `deep`, checks each entry against its value schema.
    fn strip_object(
        &self,
        resolved: &Value,
        object: &Map<String, Value>,
        depth: usize,
        deep: bool,
    ) -> Value {
        if let Some(properties) = resolved.get("properties").and_then(Value::as_object) {
            let open = resolved.get("x-open") == Some(&Value::Bool(true));
            return Value::Object(
                object
                    .iter()
                    .filter_map(|(key, item)| match properties.get(key) {
                        Some(child) => {
                            Some((key.clone(), self.strip_at(child, item, depth + 1, deep)))
                        }
                        None if open => Some((key.clone(), item.clone())),
                        None => None,
                    })
                    .collect(),
            );
        }
        match resolved.get("additionalProperties").filter(|entry| entry.is_object()) {
            Some(entry_node) if deep => Value::Object(
                object
                    .iter()
                    .map(|(key, item)| {
                        (key.clone(), self.strip_at(entry_node, item, depth + 1, deep))
                    })
                    .collect(),
            ),
            _ => Value::Object(object.clone()),
        }
    }

    /// The schema of one property of an agent definition.
    pub fn agent_property(&self, key: &str) -> Option<&Value> {
        self.document.get("definitions")?.get(self.root)?.get("properties")?.get(key)
    }

    /// True when `value` is accepted by the root of this export (the settings document or one agent definition).
    pub fn accepts_root(&self, value: &Value) -> bool {
        match self.document.get("definitions").and_then(|d| d.get(self.root)) {
            Some(node) => self.accepts(node, value),
            None => false,
        }
    }

    /// The names of the top-level properties of the root, for checks that compare key sets.
    pub fn property_names(&self) -> Vec<String> {
        self.document
            .get("definitions")
            .and_then(|d| d.get(self.root))
            .and_then(|node| node.get("properties"))
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// True when `value` is accepted by `node`, a schema of this export.
    pub fn accepts(&self, node: &Value, value: &Value) -> bool {
        self.accepts_at(node, value, 0)
    }

    fn accepts_at(&self, node: &Value, value: &Value, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        match node {
            Value::Bool(accept) => *accept,
            Value::Object(keywords) => self.accepts_keywords(keywords, value, depth),
            _ => false,
        }
    }

    fn accepts_keywords(&self, keywords: &Map<String, Value>, value: &Value, depth: usize) -> bool {
        let known = keywords
            .keys()
            .all(|key| KEYWORDS.contains(&key.as_str()) || ANNOTATIONS.contains(&key.as_str()));
        if !known {
            return false;
        }
        let checks = [
            self.reference_ok(keywords, value, depth),
            keywords.get("type").is_none_or(|kind| type_matches(kind, value)),
            keywords
                .get("enum")
                .is_none_or(|choices| choices.as_array().is_some_and(|list| list.contains(value))),
            keywords.get("allOf").is_none_or(|list| self.all_of(list, value, depth)),
            keywords.get("anyOf").is_none_or(|list| self.any_of(list, value, depth)),
            self.number_bounds_ok(keywords, value),
            self.pattern_ok(keywords, value),
            self.length_ok(keywords, value),
            self.object_ok(keywords, value, depth),
            self.array_ok(keywords, value, depth),
        ];
        checks.iter().all(|passed| *passed)
    }

    fn reference_ok(&self, keywords: &Map<String, Value>, value: &Value, depth: usize) -> bool {
        let Some(reference) = keywords.get("$ref") else {
            return true;
        };
        let Some(target) = reference.as_str().and_then(|text| self.resolve(text)) else {
            return false;
        };
        self.accepts_at(target, value, depth + 1)
    }

    fn resolve(&self, reference: &str) -> Option<&Value> {
        let name = reference.strip_prefix("#/$defs/")?;
        self.document.get("definitions")?.get(name)
    }

    fn all_of(&self, list: &Value, value: &Value, depth: usize) -> bool {
        list.as_array()
            .is_some_and(|items| items.iter().all(|item| self.accepts_at(item, value, depth + 1)))
    }

    fn any_of(&self, list: &Value, value: &Value, depth: usize) -> bool {
        list.as_array().is_some_and(|items| {
            optional_branches(items).iter().any(|item| self.accepts_at(item, value, depth + 1))
        })
    }

    fn number_bounds_ok(&self, keywords: &Map<String, Value>, value: &Value) -> bool {
        let Some(number) = value.as_f64() else {
            return true;
        };
        let below = keywords.get("minimum").and_then(Value::as_f64).is_none_or(|min| number >= min);
        let above = keywords.get("maximum").and_then(Value::as_f64).is_none_or(|max| number <= max);
        let over =
            keywords.get("exclusiveMinimum").and_then(Value::as_f64).is_none_or(|min| number > min);
        below && above && over
    }

    fn pattern_ok(&self, keywords: &Map<String, Value>, value: &Value) -> bool {
        let Some(pattern) = keywords.get("pattern").and_then(Value::as_str) else {
            return true;
        };
        let Some(text) = value.as_str() else {
            return true;
        };
        match self.patterns.get(pattern).and_then(Option::as_ref) {
            Some(regex) => regex.is_match(text).unwrap_or(false),
            None => false,
        }
    }

    /// `minLength` and `minItems`: the export adds them where the loader refuses an empty string or list. A string
    /// counts without its surrounding white space, because the loader trims before it checks.
    fn length_ok(&self, keywords: &Map<String, Value>, value: &Value) -> bool {
        let text_ok =
            keywords.get("minLength").and_then(Value::as_u64).is_none_or(|min| {
                match value.as_str() {
                    Some(text) => text.trim().chars().count() as u64 >= min,
                    None => true,
                }
            });
        let items_ok =
            keywords.get("minItems").and_then(Value::as_u64).is_none_or(|min| {
                match value.as_array() {
                    Some(items) => items.len() as u64 >= min,
                    None => true,
                }
            });
        text_ok && items_ok
    }

    fn object_ok(&self, keywords: &Map<String, Value>, value: &Value, depth: usize) -> bool {
        let Some(object) = value.as_object() else {
            return true;
        };
        let properties = keywords.get("properties").and_then(Value::as_object);
        let required_present =
            keywords.get("required").and_then(Value::as_array).is_none_or(|names| {
                names.iter().all(|name| name.as_str().is_some_and(|key| object.contains_key(key)))
            });
        if !required_present {
            return false;
        }
        let known_ok = properties.is_none_or(|map| {
            map.iter().all(|(name, node)| {
                object.get(name).is_none_or(|item| self.accepts_at(node, item, depth + 1))
            })
        });
        let extras_ok = keywords.get("additionalProperties").is_none_or(|extra| {
            object
                .iter()
                .filter(|(name, _)| !properties.is_some_and(|map| map.contains_key(name.as_str())))
                .all(|(_, item)| self.accepts_at(extra, item, depth + 1))
        });
        known_ok && extras_ok
    }

    fn array_ok(&self, keywords: &Map<String, Value>, value: &Value, depth: usize) -> bool {
        let Some(items) = value.as_array() else {
            return true;
        };
        keywords
            .get("items")
            .is_none_or(|node| items.iter().all(|item| self.accepts_at(node, item, depth + 1)))
    }
}

fn root_static(root: &str) -> Option<&'static str> {
    [CONFIG_ROOT, AGENT_ROOT].into_iter().find(|known| *known == root)
}

/// The branches an `anyOf` really accepts. The export adds `null` next to every optional field, because an absent
/// key has no JSON value; the loader refuses an explicit `null`. So a two-branch `anyOf` with a `null` branch is read
/// as the other branch alone. A wider union, such as a JSON value, keeps `null`.
fn optional_branches(items: &[Value]) -> Vec<&Value> {
    if let [first, second] = items {
        if is_null_branch(second) {
            return vec![first];
        }
        if is_null_branch(first) {
            return vec![second];
        }
    }
    items.iter().collect()
}

fn is_null_branch(node: &Value) -> bool {
    node.get("type").and_then(Value::as_str) == Some("null")
        && node.as_object().is_some_and(|map| map.len() == 1)
}

fn type_matches(kind: &Value, value: &Value) -> bool {
    let Some(name) = kind.as_str() else {
        return false;
    };
    match name {
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "object" => value.is_object(),
        "array" => value.is_array(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|number| number.fract() == 0.0),
        _ => false,
    }
}

/// Finds every pattern string in the definitions, so each one is compiled once.
fn collect_patterns(node: &Value, found: &mut Vec<String>) {
    match node {
        Value::Object(map) => {
            for (key, child) in map {
                if key == "pattern" {
                    if let Some(text) = child.as_str() {
                        found.push(text.to_string());
                    }
                } else {
                    collect_patterns(child, found);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| collect_patterns(item, found)),
        _ => {}
    }
}

/// The agent `color` is decoded with `catchDecoding`: a value the schema refuses is dropped, and the agent still
/// loads. The export shows the pattern but not the catch, so the catch is applied here, before the check.
pub fn drop_caught_color(agent_schema: &Schema, agent: &mut Map<String, Value>) {
    let Some(node) = agent_schema.agent_property("color") else {
        return;
    };
    if agent.get("color").is_some_and(|value| !agent_schema.accepts(node, value)) {
        agent.remove("color");
    }
}

/// Applies the agent colour catch to every agent of the `agents` map before the map is checked.
fn prune_agent_colors(out: &mut Map<String, Value>) {
    let Some(agent_schema) = Schema::agent() else {
        return;
    };
    if let Some(Value::Object(agents)) = out.get_mut("agents") {
        for agent in agents.values_mut().filter_map(Value::as_object_mut) {
            drop_caught_color(agent_schema, agent);
        }
    }
}

/// Checks one top-level setting of `out` against the schema, the way the loader does. A value that is refused is
/// removed with a diagnostic; for a map or a list only the bad entries are removed.
pub fn enforce_setting(
    schema: &Schema,
    key: &str,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    enforce(schema, key, out, diagnostics, false);
}

/// Checks a native setting once every old format has been converted: as `enforce_setting`, and every struct drops
/// the keys its schema does not name, also inside the maps of the setting.
pub fn enforce_native_setting(
    schema: &Schema,
    key: &str,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    enforce(schema, key, out, diagnostics, true);
}

fn enforce(
    schema: &Schema,
    key: &str,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
    deep: bool,
) {
    let Some(node) = schema.setting(key) else {
        return;
    };
    if key == "agents" {
        prune_agent_colors(out);
    }
    let path = vec![key.to_string()];
    let Some(node) = schema.direct(node) else {
        out.remove(key);
        push_invalid(diagnostics, path);
        return;
    };
    let Some(raw) = out.get(key) else {
        return;
    };
    // The loader decodes a setting before it keeps it, so a key the schema does not name is dropped at every depth.
    let stripped = if deep { schema.strip_native(node, raw) } else { schema.strip_to(node, raw) };
    out.insert(key.to_string(), stripped);
    let Some(value) = out.get(key) else {
        return;
    };
    match shape_of(key) {
        Shape::Whole => {
            if !schema.accepts(node, value) {
                out.remove(key);
                push_invalid(diagnostics, path);
            }
        }
        Shape::Map => {
            let Some(entries) = value.as_object() else {
                out.remove(key);
                push_invalid(diagnostics, path);
                return;
            };
            let Some(entry_node) = node.get("additionalProperties") else {
                out.remove(key);
                push_invalid(diagnostics, path);
                return;
            };
            let refused: Vec<String> = entries
                .iter()
                .filter(|(_, item)| !schema.accepts(entry_node, item))
                .map(|(name, _)| name.clone())
                .collect();
            for name in &refused {
                push_invalid(diagnostics, vec![key.to_string(), name.clone()]);
            }
            if let Some(Value::Object(map)) = out.get_mut(key) {
                map.retain(|name, _| !refused.contains(name));
            }
        }
        Shape::Selection => enforce_selection(schema, key, node, out, diagnostics),
        Shape::Mcp => enforce_mcp(schema, node, out, diagnostics),
        Shape::Fields => enforce_fields(schema, key, node, out, diagnostics),
        Shape::List => {
            let Some(items) = value.as_array() else {
                out.remove(key);
                push_invalid(diagnostics, path);
                return;
            };
            let Some(item_node) = node.get("items") else {
                out.remove(key);
                push_invalid(diagnostics, path);
                return;
            };
            let kept: Vec<Value> = items
                .iter()
                .enumerate()
                .filter_map(|(index, item)| {
                    if schema.accepts(item_node, item) {
                        Some(item.clone())
                    } else {
                        push_invalid(diagnostics, vec![key.to_string(), index.to_string()]);
                        None
                    }
                })
                .collect();
            out.insert(key.to_string(), Value::Array(kept));
        }
    }
}

/// Each named setting of an object is checked on its own, so one bad value does not drop the others. A block that is
/// left with nothing is removed, as the loader leaves it out when none of its settings survive.
fn enforce_fields(
    schema: &Schema,
    key: &str,
    node: &Value,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(Value::Object(block)) = out.get(key).cloned() else {
        out.remove(key);
        push_invalid(diagnostics, vec![key.to_string()]);
        return;
    };
    let mut kept = Map::new();
    for (name, item) in &block {
        match schema.property(node, name) {
            Some(part) if !schema.accepts(part, item) => {
                push_invalid(diagnostics, vec![key.to_string(), name.clone()]);
            }
            _ => {
                kept.insert(name.clone(), item.clone());
            }
        }
    }
    if kept.is_empty() && !block.is_empty() {
        out.remove(key);
    } else {
        out.insert(key.to_string(), Value::Object(kept));
    }
}

/// The MCP block keeps every part that the schema accepts. `servers` is checked server by server, as the TypeScript
/// loader decodes it, so one bad server does not drop the timeout or the other servers.
fn enforce_mcp(
    schema: &Schema,
    node: &Value,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(block) = out.get("mcp").and_then(Value::as_object).cloned() else {
        out.remove("mcp");
        push_invalid(diagnostics, vec!["mcp".to_string()]);
        return;
    };
    let Some(properties) =
        schema.direct(node).and_then(|node| node.get("properties")).and_then(Value::as_object)
    else {
        out.remove("mcp");
        push_invalid(diagnostics, vec!["mcp".to_string()]);
        return;
    };
    let mut kept = Map::new();
    for (name, item) in &block {
        let Some(part) = properties.get(name) else {
            kept.insert(name.clone(), item.clone());
            continue;
        };
        if name != "servers" {
            if schema.accepts(part, item) {
                kept.insert(name.clone(), item.clone());
            } else {
                push_invalid(diagnostics, vec!["mcp".to_string(), name.clone()]);
            }
            continue;
        }
        let Some(servers) = item.as_object() else {
            push_invalid(diagnostics, vec!["mcp".to_string(), name.clone()]);
            continue;
        };
        let entry_node = schema.direct(part).and_then(|node| node.get("additionalProperties"));
        let Some(entry_node) = entry_node else {
            push_invalid(diagnostics, vec!["mcp".to_string(), name.clone()]);
            continue;
        };
        let mut kept_servers = Map::new();
        for (server_name, server) in servers {
            if schema.accepts(entry_node, server) {
                kept_servers.insert(server_name.clone(), server.clone());
            } else {
                push_invalid(
                    diagnostics,
                    vec!["mcp".to_string(), name.clone(), server_name.clone()],
                );
            }
        }
        if !kept_servers.is_empty() || servers.is_empty() {
            kept.insert(name.clone(), Value::Object(kept_servers));
        }
    }
    out.insert("mcp".to_string(), Value::Object(kept));
}

/// The TypeScript loader keeps a selection map when it is an object with surviving entries, or an empty object. A value
/// that is neither a boolean nor an object is skipped as a whole.
fn enforce_selection(
    schema: &Schema,
    key: &str,
    node: &Value,
    out: &mut Map<String, Value>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let path = vec![key.to_string()];
    let Some(value) = out.get(key).cloned() else {
        return;
    };
    let entries = match &value {
        Value::Bool(_) => {
            if !schema.accepts(node, &value) {
                out.remove(key);
                push_invalid(diagnostics, path);
            }
            return;
        }
        Value::Object(entries) => entries,
        _ => {
            out.remove(key);
            push_invalid(diagnostics, path);
            return;
        }
    };
    let entry_node =
        schema.object_branch(node).and_then(|branch| branch.get("additionalProperties"));
    let Some(entry_node) = entry_node else {
        out.remove(key);
        push_invalid(diagnostics, path);
        return;
    };
    let mut kept = Map::new();
    for (name, item) in entries {
        if schema.accepts(entry_node, item) {
            kept.insert(name.clone(), item.clone());
        } else {
            push_invalid(diagnostics, vec![key.to_string(), name.clone()]);
        }
    }
    if kept.is_empty() && !entries.is_empty() {
        out.remove(key);
    } else {
        out.insert(key.to_string(), Value::Object(kept));
    }
}

fn push_invalid(diagnostics: &mut Vec<Diagnostic>, path: Vec<String>) {
    diagnostics.push(Diagnostic {
        kind: Kind::Invalid,
        path,
        message: "skipped malformed recognized value".to_string(),
    });
}
