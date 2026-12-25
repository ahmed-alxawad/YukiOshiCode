//! Decides a permission request from the rules of the job's policy.

use yukioshi_agent_protocol::{Action, Effect, Policy, Request, RequestKind};

/// The effect a rule decides on, or `None` when the user has to.
///
/// Any matching deny wins. Otherwise the first matching rule counts. An allow rule does not count
/// where its `*` could stretch over more than it was written for: a command that chains or
/// redirects, or a path that climbs up with `..`.
pub fn decide(policy: &Policy, request: &Request) -> Option<Effect> {
    if request.kind != RequestKind::Permission {
        return None;
    }
    let (action, target) = (request.action?, request.target.as_deref()?);
    let mut matching =
        policy.rules.iter().filter(|rule| rule.action == action && matches(&rule.pattern, target));
    let first = matching.next()?;
    if first.effect == Effect::Deny || matching.any(|rule| rule.effect == Effect::Deny) {
        return Some(Effect::Deny);
    }
    let too_wide = first.effect == Effect::Allow
        && first.pattern != "*"
        && first.pattern != target
        && escapes(action, target);
    match first.effect {
        Effect::Allow if !too_wide => Some(Effect::Allow),
        _ => None,
    }
}

fn escapes(action: Action, target: &str) -> bool {
    match action {
        Action::Command => {
            target.contains([';', '&', '|', '<', '>', '`', '\n', '\r']) || target.contains("$(")
        }
        Action::Edit | Action::Read => target.split(['/', '\\']).any(|part| part == ".."),
        Action::Network | Action::Tool => false,
    }
}

/// `*` stands for any text, everything else is literal.
fn matches(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let head = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(head) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(tail) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    rest.ends_with(tail)
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::PolicyRule;

    use super::*;

    fn policy(rules: &[(&str, Effect)]) -> Policy {
        let rules = rules.iter().map(|(pattern, effect)| PolicyRule {
            action: Action::Command,
            pattern: (*pattern).into(),
            effect: *effect,
        });
        Policy { rules: rules.collect(), ..Policy::default() }
    }

    fn command(target: &str) -> Request {
        Request {
            id: "r".into(),
            kind: RequestKind::Permission,
            title: "run".into(),
            detail: None,
            action: Some(Action::Command),
            target: Some(target.into()),
            options: Vec::new(),
        }
    }

    #[test]
    fn deny_wins_over_an_earlier_allow() {
        let policy = policy(&[("git *", Effect::Allow), ("git push*", Effect::Deny)]);
        assert_eq!(decide(&policy, &command("git push")), Some(Effect::Deny));
        assert_eq!(decide(&policy, &command("git log")), Some(Effect::Allow));
        assert_eq!(decide(&policy, &command("ls")), None);
    }

    #[test]
    fn ask_is_left_to_the_user() {
        let policy = policy(&[("git push*", Effect::Ask), ("*", Effect::Allow)]);
        assert_eq!(decide(&policy, &command("git push")), None);
    }

    #[test]
    fn a_wildcard_does_not_allow_a_chained_command() {
        let policy = policy(&[("git status*", Effect::Allow)]);
        for target in ["git status; rm -rf /", "git status && x", "git status $(x)"] {
            assert_eq!(decide(&policy, &command(target)), None, "{target}");
        }
    }

    #[test]
    fn patterns_match_literally_around_the_stars() {
        assert!(matches("a*c*e", "abcde"));
        assert!(matches("a.c", "a.c"));
        assert!(!matches("a.c", "abc"));
        assert!(!matches("a*a", "a"));
    }
}
