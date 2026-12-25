//! Decides a permission request from the policy of the job. Used for the requests that Claude Code
//! still sends after its own settings were applied. Anything not decided here goes to the user.

use yukioshi_agent_protocol::{Access, Action, Effect, Policy, PolicyRule};

/// The effect of the first rule that matches, or `None` when the user has to answer.
pub(crate) fn decide(policy: &Policy, action: Action, target: &str) -> Option<Effect> {
    if target.is_empty() {
        return None;
    }
    if action == Action::Edit && policy.access == Access::ReadOnly {
        return Some(Effect::Deny);
    }
    if action == Action::Network && !policy.network {
        return Some(Effect::Deny);
    }
    if action == Action::Command && has_shell_syntax(target) {
        // A rule compares the whole text, but a compound command runs several commands. Only a
        // deny is safe to apply to it.
        return matching_rules(policy, action, target)
            .any(|rule| rule.effect == Effect::Deny)
            .then_some(Effect::Deny);
    }
    matching_rules(policy, action, target).next().map(|rule| rule.effect)
}

fn matching_rules<'a>(
    policy: &'a Policy,
    action: Action,
    target: &'a str,
) -> impl Iterator<Item = &'a PolicyRule> {
    policy.rules.iter().filter(move |rule| rule.action == action && glob(&rule.pattern, target))
}

fn has_shell_syntax(command: &str) -> bool {
    ["&&", "||", ";", "|", "&", "\n", "`", "$(", ">", "<"]
        .iter()
        .any(|operator| command.contains(operator))
}

/// Matches `text` against `pattern`, where `*` stands for any text and everything else is literal.
fn glob(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let [first, middle @ .., last] = parts.as_slice() else {
        return false;
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    for part in middle {
        match rest.find(part) {
            Some(index) => rest = &rest[index + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(rules: Vec<(Action, &str, Effect)>) -> Policy {
        Policy {
            rules: rules
                .into_iter()
                .map(|(action, pattern, effect)| PolicyRule {
                    action,
                    pattern: pattern.to_string(),
                    effect,
                })
                .collect(),
            ..Policy::default()
        }
    }

    #[test]
    fn glob_matches_literal_and_wildcards() {
        assert!(glob("echo hi", "echo hi"));
        assert!(!glob("echo hi", "echo hi there"));
        assert!(glob("*", ""));
        assert!(glob("npm test*", "npm test --watch"));
        assert!(glob("a*b*c", "a x b y c"));
        assert!(!glob("a*b*c", "a x c y b"));
        assert!(!glob("ab*", "a"));
        assert!(!glob("a*a", "a"));
    }

    #[test]
    fn first_matching_rule_decides() {
        let p = policy(vec![
            (Action::Command, "git *", Effect::Allow),
            (Action::Command, "git push*", Effect::Deny),
        ]);
        assert_eq!(decide(&p, Action::Command, "git push origin"), Some(Effect::Allow));
        let q = policy(vec![
            (Action::Command, "git push*", Effect::Deny),
            (Action::Command, "git *", Effect::Allow),
        ]);
        assert_eq!(decide(&q, Action::Command, "git push origin"), Some(Effect::Deny));
    }

    #[test]
    fn no_match_and_ask_leave_the_decision_to_the_user() {
        let p = policy(vec![(Action::Command, "ls*", Effect::Ask)]);
        assert_eq!(decide(&p, Action::Command, "ls -la"), Some(Effect::Ask));
        assert_eq!(decide(&p, Action::Command, "make"), None);
    }

    #[test]
    fn an_empty_target_is_never_decided_by_a_rule() {
        let p = policy(vec![(Action::Command, "*", Effect::Allow)]);
        assert_eq!(decide(&p, Action::Command, ""), None);
    }

    #[test]
    fn a_compound_command_is_only_ever_denied_never_allowed() {
        let p = policy(vec![
            (Action::Command, "echo *", Effect::Allow),
            (Action::Command, "rm *", Effect::Deny),
        ]);
        assert_eq!(decide(&p, Action::Command, "echo a && rm -rf b"), None);
        assert_eq!(decide(&p, Action::Command, "echo a; rm x"), None);
        let denied = policy(vec![(Action::Command, "echo *", Effect::Deny)]);
        assert_eq!(decide(&denied, Action::Command, "echo a > out.txt"), Some(Effect::Deny));
    }

    #[test]
    fn read_only_and_no_network_are_checked_before_the_rules() {
        let read_only = Policy {
            access: Access::ReadOnly,
            rules: vec![PolicyRule {
                action: Action::Edit,
                pattern: "*".into(),
                effect: Effect::Allow,
            }],
            ..Policy::default()
        };
        assert_eq!(decide(&read_only, Action::Edit, "src/main.rs"), Some(Effect::Deny));
        let offline = Policy { network: false, ..Policy::default() };
        assert_eq!(decide(&offline, Action::Network, "https://example.com"), Some(Effect::Deny));
    }
}
