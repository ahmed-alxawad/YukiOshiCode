//! Rules on one top-level argument of a call to an MCP tool.
//!
//! A deny or ask rule whose resource is `<name>:<pattern>`, such as `repo:acme*`, applies to a call when the argument
//! `name` matches the pattern. Only tightening is possible here: a matching deny refuses the call, a matching ask makes
//! it ask. An allow on an argument is never applied, so it cannot loosen anything. A rule whose name part has `*` or `?`,
//! or that has no `:`, is not an argument rule and is left to the normal evaluation.

use serde_json::{Map, Value};

use crate::js;
use crate::platform::Platform;
use crate::policy::Policy;
use crate::rule::{Effect, Rule};
use crate::wildcard;

/// The argument name and value pattern of a rule's resource, or `None` when it names no single argument.
pub fn parse(resource: &str) -> Option<(&str, &str)> {
    let colon = resource.find(':')?;
    if colon == 0 {
        return None;
    }
    let name = &resource[..colon];
    if name.contains(['*', '?']) {
        return None;
    }
    Some((name, &resource[colon + 1..]))
}

/// The effect the argument rules give a call, or `None` when none applies. `deny` wins over `ask`.
///
/// Only an MCP call is looked at: its metadata has an `mcp` key, and its arguments are the `input` object. A call whose
/// `mcp` key is `null` still counts as MCP. The arguments are compared as data, so a `*` or `:` in a value is an
/// ordinary character.
pub fn effect(
    policy: &Policy,
    action: &str,
    metadata: Option<&Map<String, Value>>,
    platform: Platform,
) -> Option<Effect> {
    let metadata = metadata?;
    metadata.get("mcp")?;
    let arguments = metadata.get("input")?.as_object()?;
    let mut result = None;
    for rule in rules_of(policy) {
        if !applies_to_action(rule, action, platform) {
            continue;
        }
        let Some((name, pattern)) = parse(&rule.resource) else {
            continue;
        };
        if !argument_matches(arguments, name, pattern) {
            continue;
        }
        if rule.effect == Effect::Deny {
            return Some(Effect::Deny);
        }
        result = Some(Effect::Ask);
    }
    result
}

fn applies_to_action(rule: &Rule, action: &str, platform: Platform) -> bool {
    (rule.effect == Effect::Deny || rule.effect == Effect::Ask)
        && wildcard::matches_on(platform, action, &rule.action)
}

// A parameter name is compared without case, and a value without case or surrounding spaces: a server that accepts
// `Repo` or `ACME` or ` acme` acts on `repo` or `acme` too.
fn argument_matches(arguments: &Map<String, Value>, name: &str, pattern: &str) -> bool {
    let wanted = name.to_lowercase();
    arguments
        .iter()
        .filter(|(key, _)| key.to_lowercase() == wanted)
        .flat_map(|(_, value)| value_texts(value))
        .any(|text| wildcard::matches(&text, pattern, true))
}

/// The texts an argument value can match by. A list matches when one item does. An object or `null` matches by its JSON
/// text, so a deny on the argument cannot be dodged by sending it in another shape.
fn value_texts(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.iter().flat_map(value_texts).collect(),
        Value::Object(_) | Value::Null => vec![js::json_stringify(value)],
        scalar => {
            let text = js::scalar_text(scalar);
            let trimmed = js::trim(&text).to_string();
            vec![text, trimmed]
        }
    }
}

fn rules_of(policy: &Policy) -> Vec<&Rule> {
    match policy {
        Policy::Rules { rules } => rules.iter().collect(),
        Policy::Override { base, next } => {
            let mut rules = rules_of(base);
            rules.extend(next.iter());
            rules
        }
        Policy::Fallback { base, secondary } => {
            let mut rules = rules_of(base);
            rules.extend(rules_of(secondary));
            rules
        }
    }
}
