//! The permission policy: rules in layers, evaluated last-match-wins, with `ask` settled by a fallback layer.
//!
//! A policy is a tree. `Rules` is a list. `Override` puts a list on top of a base: a matching rule of the list wins over
//! the base. `Fallback` settles `ask` results with a second policy, and never overrides `allow` or `deny`.
//!
//! Path rules ignore case on macOS and Windows, and Windows compares action names without case. Each function takes the
//! platform, so the answer for a Linux rule set is the same on every computer.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::js;
use crate::names;
use crate::own_name;
use crate::platform::Platform;
use crate::rule::{Effect, Rule};
use crate::wildcard;

/// The actions whose resources are file paths.
pub const PATH_ACTIONS: [&str; 3] = ["external_directory", "read", "edit"];

/// The permission for a change a model makes to an automation. No mode approves it.
pub const AUTOMATION_CHANGE: &str = "yukioshi_automation_change";

/// Actions that only an allow rule naming them grants. A blanket allow does not grant them.
pub const EXPLICIT_ACTIONS: [&str; 2] = ["artifact_publish", AUTOMATION_CHANGE];

/// Optional settings of one evaluation.
/// A lookup of the case rule of a paired machine, by the machine's name.
pub type CaseLookup<'a> = &'a dyn Fn(&str) -> Option<bool>;

#[derive(Clone, Copy, Default)]
pub struct Options<'a> {
    /// The operating system whose case rules apply. Defaults to the platform this program was built for.
    pub platform: Option<Platform>,
    /// Whether file paths in the current location ignore case. `None` uses the platform's rule.
    pub case_insensitive: Option<bool>,
    /// Whether file paths on a paired machine ignore case, when known. `None` falls through to the rule above.
    pub machine_case_insensitive: Option<CaseLookup<'a>>,
}

impl Options<'_> {
    fn platform(&self) -> Platform {
        self.platform.unwrap_or_default()
    }
}

/// A policy: rules, a rule list on top of a base, or a fallback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag", rename_all = "lowercase")]
pub enum Policy {
    Rules { rules: Vec<Rule> },
    Override { base: Box<Policy>, next: Vec<Rule> },
    Fallback { base: Box<Policy>, secondary: Box<Policy> },
}

impl Policy {
    /// A policy of one list of rules.
    pub fn from_rules(rules: Vec<Rule>) -> Self {
        Self::Rules { rules }
    }

    /// The policy with no rules.
    pub fn empty() -> Self {
        Self::Rules { rules: Vec::new() }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Rules { rules } if rules.is_empty())
    }
}

/// A last-match-wins layer on top of `base`. An empty layer leaves `base` as it is.
pub fn override_policy(base: Policy, next: Vec<Rule>) -> Policy {
    if next.is_empty() {
        return base;
    }
    match base {
        Policy::Rules { mut rules } => {
            rules.extend(next);
            Policy::Rules { rules }
        }
        base => Policy::Override { base: Box::new(base), next },
    }
}

/// Settles `ask` results with `secondary`. `deny` and `allow` from `base` stay as they are.
pub fn fallback(base: Policy, secondary: Policy) -> Policy {
    if base.is_empty() {
        return secondary;
    }
    if secondary.is_empty() {
        return base;
    }
    Policy::Fallback { base: Box::new(base), secondary: Box::new(secondary) }
}

/// True for an action or resource pattern that matches every string: one or more `*`, optionally followed by ` *`.
pub fn is_universal_pattern(pattern: &str) -> bool {
    let without_stars = pattern.trim_start_matches('*');
    let star_count = pattern.len() - without_stars.len();
    star_count > 0 && (without_stars.is_empty() || without_stars == " *")
}

/// Whether a resource of `action` ignores case. Path actions follow the path rules, and the other actions follow the
/// platform. A resource is given when there is one; `None` is an action without a resource.
pub fn ignores_case(action: &str, resource: Option<&str>, options: &Options) -> bool {
    let platform = options.platform();
    if !PATH_ACTIONS.contains(&action) {
        return platform.is_windows();
    }
    if let Some(answer) = resource.and_then(|resource| case_from_resource(resource, options)) {
        return answer;
    }
    options.case_insensitive.unwrap_or_else(|| platform.ignores_path_case_by_default())
}

// A resource that names a machine, a workspace or the local host decides the case rule by its prefix. `None` means the
// resource names none of them, so the rule of the action applies.
fn case_from_resource(resource: &str, options: &Options) -> Option<bool> {
    if is_windows_rest(resource) {
        return Some(true);
    }
    let colon = resource.find(':')?;
    let prefix = &resource[..colon];
    // The TypeScript checks that the colon is past the second code unit, so a prefix of one unit does not count.
    if js::utf16_len(prefix) <= 1 {
        return None;
    }
    let rest = &resource[colon + 1..];
    if (prefix == "local" || names::is_machine_name(prefix) || names::is_workspace_id(prefix))
        && is_windows_rest(rest)
    {
        return Some(true);
    }
    // Workspaces are case-sensitive on every host, when their path is POSIX.
    if names::is_workspace_id(prefix) {
        return Some(false);
    }
    if names::is_machine_name(prefix) && is_machine_rest(rest) {
        let platform = options.platform();
        let from_machine = options.machine_case_insensitive.and_then(|lookup| lookup(prefix));
        return Some(
            from_machine
                .or(options.case_insensitive)
                .unwrap_or_else(|| platform.ignores_path_case_by_default()),
        );
    }
    None
}

/// A Windows path: a drive letter, `//` or `\\`.
fn is_windows_rest(text: &str) -> bool {
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || text.starts_with("//") || text.starts_with("\\\\")
}

/// The path of a paired machine's resource: an absolute path, `~`, a Windows path, a backslash or a lone `*`.
fn is_machine_rest(text: &str) -> bool {
    let bytes = text.as_bytes();
    let absolute = text.starts_with('/') && !text.starts_with("//");
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    absolute || text.starts_with('~') || drive || text.starts_with('\\') || text == "*"
}

fn matches_action(rule: &Rule, action: &str, platform: Platform) -> bool {
    let named = own_name::current(&rule.action);
    if rule.effect == Effect::Allow && named != action && EXPLICIT_ACTIONS.contains(&action) {
        return false;
    }
    wildcard::matches_on(platform, action, &named)
}

fn match_last<'a>(
    rules: &'a [Rule],
    action: &str,
    resource: &str,
    options: &Options,
) -> Option<&'a Rule> {
    let ignore_case = ignores_case(action, Some(resource), options);
    let platform = options.platform();
    rules.iter().rev().find(|rule| {
        matches_action(rule, action, platform)
            && wildcard::matches(resource, &rule.resource, ignore_case)
    })
}

fn evaluate_rule<'a>(
    policy: &'a Policy,
    action: &str,
    resource: &str,
    options: &Options,
) -> Option<&'a Rule> {
    match policy {
        Policy::Rules { rules } => match_last(rules, action, resource, options),
        Policy::Override { base, next } => match_last(next, action, resource, options)
            .or_else(|| evaluate_rule(base, action, resource, options)),
        Policy::Fallback { base, secondary } => {
            let primary = evaluate_rule(base, action, resource, options);
            if let Some(rule) = primary.filter(|rule| rule.effect != Effect::Ask) {
                return Some(rule);
            }
            evaluate_rule(secondary, action, resource, options).or(primary)
        }
    }
}

/// The rule that decides a resource, or `None` when no rule matches. A `None` means `ask`.
pub fn matching_rule<'a>(
    policy: &'a Policy,
    action: &str,
    resource: &str,
    options: &Options,
) -> Option<&'a Rule> {
    evaluate_rule(policy, action, resource, options)
}

/// The effect of a resource: the matching rule's effect, or `ask` when no rule matches.
pub fn evaluate(policy: &Policy, action: &str, resource: &str, options: &Options) -> Effect {
    matching_rule(policy, action, resource, options).map_or(Effect::Ask, |rule| rule.effect)
}

/// The combined effect of several resources: `deny` beats `ask`, which beats `allow`.
pub fn evaluate_all(
    policy: &Policy,
    action: &str,
    resources: &[&str],
    options: &Options,
) -> Effect {
    let effects: Vec<Effect> =
        resources.iter().map(|resource| evaluate(policy, action, resource, options)).collect();
    if effects.contains(&Effect::Deny) {
        Effect::Deny
    } else if effects.contains(&Effect::Ask) {
        Effect::Ask
    } else {
        Effect::Allow
    }
}

fn fold_reachable(
    initial: BTreeSet<Effect>,
    rules: &[Rule],
    action: &str,
    platform: Platform,
) -> BTreeSet<Effect> {
    let mut reachable = initial;
    for rule in rules {
        if !matches_action(rule, action, platform) {
            continue;
        }
        if is_universal_pattern(&rule.resource) {
            reachable.clear();
        }
        reachable.insert(rule.effect);
    }
    reachable
}

/// An over-approximation of the effects `evaluate` can return for any resource of `action`. Every concrete outcome is
/// a member of the returned set.
pub fn reachable_effects(policy: &Policy, action: &str, platform: Platform) -> BTreeSet<Effect> {
    match policy {
        Policy::Rules { rules } => {
            fold_reachable(BTreeSet::from([Effect::Ask]), rules, action, platform)
        }
        Policy::Override { base, next } => {
            fold_reachable(reachable_effects(base, action, platform), next, action, platform)
        }
        Policy::Fallback { base, secondary } => {
            let base_effects = reachable_effects(base, action, platform);
            if !base_effects.contains(&Effect::Ask) {
                return base_effects;
            }
            let mut result = base_effects;
            result.remove(&Effect::Ask);
            result.extend(reachable_effects(secondary, action, platform));
            result
        }
    }
}

/// True only when every resource of `action` is guaranteed `deny`. Narrow denies never make a blanket deny weaker.
pub fn is_action_denied(policy: &Policy, action: &str, platform: Platform) -> bool {
    let effects = reachable_effects(policy, action, platform);
    effects.len() == 1 && effects.contains(&Effect::Deny)
}

/// True when some resource of `action` can evaluate to `deny`.
pub fn has_deny(policy: &Policy, action: &str, platform: Platform) -> bool {
    reachable_effects(policy, action, platform).contains(&Effect::Deny)
}

/// The rules that match `action`, for error reporting. The rules of a fallback are listed after the base unless the base
/// cannot ask, as the TypeScript does.
pub fn relevant<'a>(policy: &'a Policy, action: &str, platform: Platform) -> Vec<&'a Rule> {
    match policy {
        Policy::Rules { rules } => {
            rules.iter().filter(|rule| matches_action(rule, action, platform)).collect()
        }
        Policy::Override { base, next } => {
            let mut result = relevant(base, action, platform);
            result.extend(next.iter().filter(|rule| matches_action(rule, action, platform)));
            result
        }
        Policy::Fallback { base, secondary } => {
            let base_rules = relevant(base, action, platform);
            if !reachable_effects(base, action, platform).contains(&Effect::Ask) {
                return base_rules;
            }
            let mut result = relevant(secondary, action, platform);
            result.extend(base_rules);
            result
        }
    }
}

// The rules that still apply to `action` after the last blanket rule: a universal rule drops every rule before it.
fn live_scoped<'a>(
    initial: Vec<&'a Rule>,
    rules: &'a [Rule],
    action: &str,
    platform: Platform,
) -> Vec<&'a Rule> {
    let mut live = initial;
    for rule in rules {
        if !matches_action(rule, action, platform) {
            continue;
        }
        if is_universal_pattern(&rule.resource) {
            live.clear();
        } else {
            live.push(rule);
        }
    }
    live
}

/// The non-universal rules for `action` that no later universal rule has superseded. They keep scoped `ask` and `deny`
/// rules without bringing back rules a blanket rule has overridden.
pub fn scoped_rules<'a>(policy: &'a Policy, action: &str, platform: Platform) -> Vec<&'a Rule> {
    match policy {
        Policy::Rules { rules } => live_scoped(Vec::new(), rules, action, platform),
        Policy::Override { base, next } => {
            live_scoped(scoped_rules(base, action, platform), next, action, platform)
        }
        Policy::Fallback { base, secondary } => {
            let base_rules = scoped_rules(base, action, platform);
            if !reachable_effects(base, action, platform).contains(&Effect::Ask) {
                return base_rules;
            }
            let mut result = scoped_rules(secondary, action, platform);
            result.extend(base_rules);
            result
        }
    }
}
