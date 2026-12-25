//! The permission rules of a job. Every part of the backend decides a permission request with
//! `decide_permission`, so one rule gives one answer wherever it is checked.

use crate::{Access, Action, Effect, Policy, PolicyRule};

/// Decides a permission request. `targets` are everything the request names: each file of a
/// change, each command. An empty slice means the request names nothing, which only a deny can
/// answer.
///
/// `Some(Deny)` when any target is denied, `Some(Allow)` only when every target is allowed, and
/// `None` when the user has to answer.
pub fn decide_permission(policy: &Policy, action: Action, targets: &[&str]) -> Option<Effect> {
    if is_hard_limit(policy, action) {
        return Some(Effect::Deny);
    }
    if targets.is_empty() {
        let denied = policy.rules.iter().any(|rule| {
            rule.action == action && rule.effect == Effect::Deny && glob(&rule.pattern, "")
        });
        return denied.then_some(Effect::Deny);
    }
    let mut every_allowed = true;
    for target in targets {
        match decide_target(policy, action, target) {
            Some(Effect::Deny) => return Some(Effect::Deny),
            Some(_) => {}
            None => every_allowed = false,
        }
    }
    every_allowed.then_some(Effect::Allow)
}

/// Access and the network setting are limits that no rule can widen.
fn is_hard_limit(policy: &Policy, action: Action) -> bool {
    match action {
        Action::Edit => policy.access == Access::ReadOnly,
        Action::Network => !policy.network,
        Action::Command | Action::Read | Action::Tool => false,
    }
}

/// Any matching deny wins. Otherwise the first matching rule decides, and an allow counts only
/// where its `*` cannot stretch over more than it was written for.
fn decide_target(policy: &Policy, action: Action, target: &str) -> Option<Effect> {
    let mut matching =
        policy.rules.iter().filter(|rule| rule.action == action && glob(&rule.pattern, target));
    let first = matching.clone().next()?;
    if matching.any(|rule| rule.effect == Effect::Deny) {
        return Some(Effect::Deny);
    }
    let allowed = first.effect == Effect::Allow && !stretches(first, action, target);
    allowed.then_some(Effect::Allow)
}

/// An allow with `*` must not reach a command that chains, redirects or substitutes, or a path
/// that climbs up with `..`. A pattern without `*` names one text, so it cannot stretch.
fn stretches(rule: &PolicyRule, action: Action, target: &str) -> bool {
    if !rule.pattern.contains('*') {
        return false;
    }
    match action {
        Action::Command => {
            target.contains([';', '&', '|', '<', '>', '`', '\n', '\r']) || target.contains("$(")
        }
        Action::Edit | Action::Read => target.split(['/', '\\']).any(|part| part == ".."),
        Action::Network | Action::Tool => false,
    }
}

/// `*` stands for any text, everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let head = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(head) else {
        return false;
    };
    let mut middle: Vec<&str> = parts.collect();
    let Some(tail) = middle.pop() else {
        return rest.is_empty();
    };
    for part in middle {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Case {
        name: &'static str,
        policy: Policy,
        action: Action,
        targets: &'static [&'static str],
        expected: Option<Effect>,
    }

    fn rule(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    fn with_rules(rules: Vec<PolicyRule>) -> Policy {
        Policy { rules, network: true, ..Policy::default() }
    }

    #[test]
    fn permission_table() {
        use Action::{Command, Edit, Network, Read, Tool};
        use Effect::{Allow, Ask, Deny};
        let cases = vec![
            Case {
                name: "a plain command under a wildcard allow",
                policy: with_rules(vec![rule(Command, "git *", Allow)]),
                action: Command,
                targets: &["git status"],
                expected: Some(Allow),
            },
            Case {
                name: "a chained command is not covered by a wildcard allow",
                policy: with_rules(vec![rule(Command, "git *", Allow)]),
                action: Command,
                targets: &["git status && rm -rf x"],
                expected: None,
            },
            Case {
                name: "a semicolon, pipe, redirect, newline or substitution is chaining too",
                policy: with_rules(vec![rule(Command, "git *", Allow)]),
                action: Command,
                targets: &["git log; x", "git log | sh", "git log > out", "git log\nx", "git $(x)"],
                expected: None,
            },
            Case {
                name: "a bare wildcard allow does not reach a chained command",
                policy: with_rules(vec![rule(Command, "*", Allow)]),
                action: Command,
                targets: &["ls && rm x"],
                expected: None,
            },
            Case {
                name: "a bare wildcard allow covers a plain command",
                policy: with_rules(vec![rule(Command, "*", Allow)]),
                action: Command,
                targets: &["ls"],
                expected: Some(Allow),
            },
            Case {
                name: "an allow without wildcard names one text, chaining included",
                policy: with_rules(vec![rule(Command, "make && make test", Allow)]),
                action: Command,
                targets: &["make && make test"],
                expected: Some(Allow),
            },
            Case {
                name: "any matching deny wins, whatever the order",
                policy: with_rules(vec![
                    rule(Command, "git *", Allow),
                    rule(Command, "git push*", Deny),
                ]),
                action: Command,
                targets: &["git push"],
                expected: Some(Deny),
            },
            Case {
                name: "a deny later in the list still wins over a first allow",
                policy: with_rules(vec![rule(Command, "git *", Allow), rule(Command, "*", Deny)]),
                action: Command,
                targets: &["git log"],
                expected: Some(Deny),
            },
            Case {
                name: "an ask rule leaves the answer to the user",
                policy: with_rules(vec![
                    rule(Command, "git push*", Ask),
                    rule(Command, "*", Allow),
                ]),
                action: Command,
                targets: &["git push"],
                expected: None,
            },
            Case {
                name: "no matching rule leaves the answer to the user",
                policy: with_rules(vec![rule(Command, "git *", Allow)]),
                action: Command,
                targets: &["ls"],
                expected: None,
            },
            Case {
                name: "every target allowed allows the request",
                policy: with_rules(vec![rule(Edit, "src/*", Allow)]),
                action: Edit,
                targets: &["src/a.rs", "src/b.rs"],
                expected: Some(Allow),
            },
            Case {
                name: "one target not allowed leaves the request to the user",
                policy: with_rules(vec![rule(Edit, "src/*", Allow)]),
                action: Edit,
                targets: &["src/a.rs", "docs/b.md"],
                expected: None,
            },
            Case {
                name: "one target denied denies the request",
                policy: with_rules(vec![rule(Edit, "src/*", Allow), rule(Edit, "*.env", Deny)]),
                action: Edit,
                targets: &["src/a.rs", "src/.env"],
                expected: Some(Deny),
            },
            Case {
                name: "a path that climbs with .. is not covered by a wildcard allow",
                policy: with_rules(vec![rule(Edit, "src/*", Allow)]),
                action: Edit,
                targets: &["src/../secret.txt"],
                expected: None,
            },
            Case {
                name: "a windows path that climbs with .. is not covered either",
                policy: with_rules(vec![rule(Read, "*", Allow)]),
                action: Read,
                targets: &["src\\..\\secret.txt"],
                expected: None,
            },
            Case {
                name: "a file named with two dots but not a parent step is fine",
                policy: with_rules(vec![rule(Read, "*", Allow)]),
                action: Read,
                targets: &["src/a..b.rs"],
                expected: Some(Allow),
            },
            Case {
                name: "an unknown target can only be denied by a rule",
                policy: with_rules(vec![rule(Edit, "*", Allow)]),
                action: Edit,
                targets: &[],
                expected: None,
            },
            Case {
                name: "an unknown target is denied by a bare deny",
                policy: with_rules(vec![rule(Edit, "*", Deny)]),
                action: Edit,
                targets: &[],
                expected: Some(Deny),
            },
            Case {
                name: "a deny for a named text does not match an unknown target",
                policy: with_rules(vec![rule(Command, "git *", Deny)]),
                action: Command,
                targets: &[],
                expected: None,
            },
            Case {
                name: "a rule for another action does not apply",
                policy: with_rules(vec![rule(Command, "x", Deny)]),
                action: Edit,
                targets: &["x"],
                expected: None,
            },
            Case {
                name: "read-only access denies every edit, even an allowed one",
                policy: Policy {
                    access: Access::ReadOnly,
                    rules: vec![rule(Edit, "*", Allow)],
                    ..Policy::default()
                },
                action: Edit,
                targets: &["src/a.rs"],
                expected: Some(Deny),
            },
            Case {
                name: "no network denies a network request, even an allowed one",
                policy: Policy {
                    network: false,
                    rules: vec![rule(Network, "*", Allow)],
                    ..Policy::default()
                },
                action: Network,
                targets: &["example.com"],
                expected: Some(Deny),
            },
            Case {
                name: "network with an allow rule is allowed",
                policy: with_rules(vec![rule(Network, "example.com", Allow)]),
                action: Network,
                targets: &["example.com"],
                expected: Some(Allow),
            },
            Case {
                name: "a tool name is matched as it is",
                policy: with_rules(vec![rule(Tool, "mcp__docs__*", Allow)]),
                action: Tool,
                targets: &["mcp__docs__search"],
                expected: Some(Allow),
            },
        ];
        for case in cases {
            let got = decide_permission(&case.policy, case.action, case.targets);
            assert_eq!(got, case.expected, "{}", case.name);
        }
    }

    #[test]
    fn patterns_match_literally_around_the_stars() {
        assert!(glob("a*c*e", "abcde"));
        assert!(glob("a.c", "a.c"));
        assert!(!glob("a.c", "abc"));
        assert!(!glob("a*a", "a"));
        assert!(!glob("ab*", "a"));
        assert!(glob("*", ""));
    }
}
