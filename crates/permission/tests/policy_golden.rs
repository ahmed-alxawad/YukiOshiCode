//! Rule evaluation against the golden cases of the TypeScript policy: effects, combined effects, reachability,
//! relevant and scoped rules, and the case rule of each resource.

mod common;

use std::collections::HashMap;

use serde::Deserialize;
use yukioshi_permission::policy::{self, Options};
use yukioshi_permission::{Effect, Policy, Rule};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoldenOptions {
    case_insensitive: Option<bool>,
    machine: HashMap<String, bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    platform: String,
    policy: Policy,
    action: String,
    resources: Vec<String>,
    options: GoldenOptions,
    effects: Vec<String>,
    evaluate_all: String,
    is_action_denied: bool,
    has_deny: bool,
    reachable: Vec<String>,
    relevant: Vec<Rule>,
    scoped: Vec<Rule>,
    ignores_case: Vec<bool>,
}

#[derive(Deserialize)]
struct Universal {
    pattern: String,
    result: bool,
}

#[derive(Deserialize)]
struct File {
    cases: Vec<Case>,
    universal: Vec<Universal>,
}

fn effect_text(effect: Effect) -> &'static str {
    effect.as_str()
}

fn check_case(case: &Case, differences: &mut Vec<String>) {
    let platform = common::platform(&case.platform);
    let machine = case.options.machine.clone();
    let lookup = move |name: &str| machine.get(name).copied();
    let lookup_ref: &dyn Fn(&str) -> Option<bool> = &lookup;
    let options = Options {
        platform: Some(platform),
        case_insensitive: case.options.case_insensitive,
        machine_case_insensitive: Some(lookup_ref),
    };
    let label = format!("{} {:?} on {:?}", case.platform, case.action, case.resources);

    let effects: Vec<&str> = case
        .resources
        .iter()
        .map(|resource| {
            effect_text(policy::evaluate(&case.policy, &case.action, resource, &options))
        })
        .collect();
    if effects != case.effects.iter().map(String::as_str).collect::<Vec<_>>() {
        differences.push(format!("{label}: effects {effects:?}, TypeScript {:?}", case.effects));
    }

    let resources: Vec<&str> = case.resources.iter().map(String::as_str).collect();
    let combined =
        effect_text(policy::evaluate_all(&case.policy, &case.action, &resources, &options));
    if combined != case.evaluate_all {
        differences
            .push(format!("{label}: evaluateAll {combined}, TypeScript {}", case.evaluate_all));
    }

    let denied = policy::is_action_denied(&case.policy, &case.action, platform);
    if denied != case.is_action_denied {
        differences.push(format!(
            "{label}: isActionDenied {denied}, TypeScript {}",
            case.is_action_denied
        ));
    }
    let has_deny = policy::has_deny(&case.policy, &case.action, platform);
    if has_deny != case.has_deny {
        differences.push(format!("{label}: hasDeny {has_deny}, TypeScript {}", case.has_deny));
    }

    let mut reachable: Vec<&str> = policy::reachable_effects(&case.policy, &case.action, platform)
        .into_iter()
        .map(effect_text)
        .collect();
    reachable.sort_unstable();
    let mut expected_reachable: Vec<&str> = case.reachable.iter().map(String::as_str).collect();
    expected_reachable.sort_unstable();
    if reachable != expected_reachable {
        differences
            .push(format!("{label}: reachable {reachable:?}, TypeScript {expected_reachable:?}"));
    }

    let relevant: Vec<Rule> =
        policy::relevant(&case.policy, &case.action, platform).into_iter().cloned().collect();
    if relevant != case.relevant {
        differences.push(format!("{label}: relevant rules differ"));
    }
    let scoped: Vec<Rule> =
        policy::scoped_rules(&case.policy, &case.action, platform).into_iter().cloned().collect();
    if scoped != case.scoped {
        differences.push(format!("{label}: scoped rules differ"));
    }

    for (resource, expected) in case.resources.iter().zip(&case.ignores_case) {
        let got = policy::ignores_case(&case.action, Some(resource), &options);
        if got != *expected {
            differences
                .push(format!("{label}: ignoresCase {resource:?} is {got}, TypeScript {expected}"));
        }
    }
}

#[test]
fn policy_matches_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/policy.json"));
    let mut differences = Vec::new();
    let mut evaluations = 0usize;
    for case in &file.cases {
        check_case(case, &mut differences);
        evaluations += case.resources.len();
    }
    common::assert_no_differences("policy", file.cases.len(), &differences);
    assert!(file.cases.len() >= 1_500, "the golden file must hold the full set of cases");
    assert!(
        evaluations >= 2_000,
        "the golden cases must cover at least 2,000 rule and resource evaluations"
    );
}

#[test]
fn universal_patterns_match_the_typescript() {
    let file: File = common::load(include_str!("golden/policy.json"));
    for case in &file.universal {
        assert_eq!(
            policy::is_universal_pattern(&case.pattern),
            case.result,
            "pattern {:?}",
            case.pattern
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IgnoreCase {
    platform: String,
    action: String,
    resource: Option<String>,
    options: GoldenOptions,
    result: bool,
}

#[derive(Deserialize)]
struct IgnoreFile {
    cases: Vec<IgnoreCase>,
}

#[test]
fn ignores_case_matches_the_typescript_on_every_golden_case() {
    let file: IgnoreFile = common::load(include_str!("golden/ignores-case.json"));
    let mut differences = Vec::new();
    for case in &file.cases {
        let platform = common::platform(&case.platform);
        let machine = case.options.machine.clone();
        let lookup = move |name: &str| machine.get(name).copied();
        let lookup_ref: &dyn Fn(&str) -> Option<bool> = &lookup;
        let options = Options {
            platform: Some(platform),
            case_insensitive: case.options.case_insensitive,
            machine_case_insensitive: Some(lookup_ref),
        };
        let got = policy::ignores_case(&case.action, case.resource.as_deref(), &options);
        if got != case.result {
            differences.push(format!(
                "{} {:?} {:?}: {got}, TypeScript {}",
                case.platform, case.action, case.resource, case.result
            ));
        }
    }
    common::assert_no_differences("ignores-case", file.cases.len(), &differences);
}
