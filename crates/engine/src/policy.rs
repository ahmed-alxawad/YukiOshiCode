//! Decides a permission request from the rules of the job's policy.

use yukioshi_agent_protocol::{
    Effect, NamedPath, Policy, ProjectRoot, Request, RequestKind, decide_permission, named_target,
};

/// The effect the policy gives a request, or `None` when the user has to answer.
pub fn decide(policy: &Policy, project: &ProjectRoot, request: &Request) -> Option<Effect> {
    if request.kind != RequestKind::Permission {
        return None;
    }
    let action = request.action?;
    let targets: Vec<NamedPath> = request
        .target
        .as_deref()
        .filter(|target| !target.trim().is_empty())
        .map(|target| named_target(project, action, target))
        .into_iter()
        .collect();
    decide_permission(policy, project, action, &targets)
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::{Action, PolicyRule};

    use super::*;

    fn project() -> ProjectRoot {
        ProjectRoot::new("/w", "/w")
    }

    fn command(target: Option<&str>) -> Request {
        Request {
            id: "r".into(),
            kind: RequestKind::Permission,
            title: "run".into(),
            detail: None,
            action: Some(Action::Command),
            target: target.map(str::to_string),
            options: Vec::new(),
        }
    }

    fn allow_git() -> Policy {
        let rule =
            PolicyRule { action: Action::Command, pattern: "git *".into(), effect: Effect::Allow };
        Policy { rules: vec![rule], ..Policy::default() }
    }

    #[test]
    fn a_chained_command_is_not_allowed_by_a_wildcard() {
        let policy = allow_git();
        assert_eq!(decide(&policy, &project(), &command(Some("git status"))), Some(Effect::Allow));
        assert_eq!(decide(&policy, &project(), &command(Some("git status && rm -rf x"))), None);
    }

    #[test]
    fn a_blank_target_names_nothing_and_is_never_allowed_by_a_wildcard() {
        let rule =
            PolicyRule { action: Action::Command, pattern: "*".into(), effect: Effect::Allow };
        let policy = Policy { rules: vec![rule], ..Policy::default() };
        assert_eq!(decide(&policy, &project(), &command(Some(""))), None);
        assert_eq!(decide(&policy, &project(), &command(Some("  "))), None);
    }

    #[test]
    fn a_request_without_a_known_target_is_never_allowed() {
        assert_eq!(decide(&allow_git(), &project(), &command(None)), None);
    }
}
