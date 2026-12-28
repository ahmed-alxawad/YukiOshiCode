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
    // The complete list decides when the adapter gave one: one denied name denies the request, and
    // only names that are all allowed allow it. A blank name in the list makes it unjudgeable, so
    // only a deny can answer it. Without a list, the single target stands for the request, and a
    // request with no known name asks.
    let named: Vec<String> = match &request.targets {
        Some(list) if list.iter().all(|name| !name.trim().is_empty()) => list.clone(),
        Some(_) => Vec::new(),
        None => request.target.iter().filter(|target| !target.trim().is_empty()).cloned().collect(),
    };
    let targets: Vec<NamedPath> =
        named.iter().map(|name| named_target(project, action, name)).collect();
    decide_permission(policy, project, action, &targets)
}

/// Whether `wanted` takes away something that `running` allows: access, the network, or a deny rule
/// it does not have yet. Such a policy does not wait for the running turn; the turn is stopped and
/// the session reopens with it. A change of the asking rules alone is not stricter.
pub fn is_stricter(wanted: &Policy, running: &Policy) -> bool {
    wanted.access < running.access
        || wanted.network < running.network
        || wanted
            .rules
            .iter()
            .any(|rule| rule.effect == Effect::Deny && !running.rules.contains(rule))
}

/// The policy a child job has once its parent's policy narrows it: the narrower access and network
/// setting, its own rules, and the rules of the parent that deny or ask. An allow of the parent
/// never widens the job.
pub fn narrow(own: &Policy, parent: &Policy) -> Policy {
    let mut rules = own.rules.clone();
    for rule in parent.rules.iter().filter(|rule| rule.effect != Effect::Allow) {
        if !rules.contains(rule) {
            rules.push(rule.clone());
        }
    }
    Policy {
        access: own.access.min(parent.access),
        network: own.network.min(parent.network),
        rules,
    }
}

/// The effect of a request while a turn runs under `running`, and a policy `waiting` is waiting to
/// reopen the session with. A deny of either denies, and only an allow of both allows, so a
/// stricter policy counts from now on and a looser one waits for the turn to end.
pub fn decide_while_waiting(
    running: &Policy,
    waiting: Option<&Policy>,
    project: &ProjectRoot,
    request: &Request,
) -> Option<Effect> {
    let now = decide(running, project, request);
    let Some(waiting) = waiting else { return now };
    match (now, decide(waiting, project, request)) {
        (Some(Effect::Deny), _) | (_, Some(Effect::Deny)) => Some(Effect::Deny),
        (Some(Effect::Allow), Some(Effect::Allow)) => Some(Effect::Allow),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::{Access, Action, PolicyRule};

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
            targets: None,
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

    /// A change of several files, which names every one of them in `targets`.
    fn change(targets: Option<&[&str]>) -> Request {
        Request {
            id: "c".into(),
            kind: RequestKind::Permission,
            title: "change files".into(),
            detail: None,
            action: Some(Action::Edit),
            target: None,
            targets: targets.map(|list| list.iter().map(|name| name.to_string()).collect()),
            options: Vec::new(),
        }
    }

    fn edit_rule(pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action: Action::Edit, pattern: pattern.into(), effect }
    }

    /// One denied file among several denies the whole change, wherever it stands in the list.
    #[test]
    fn a_denied_file_among_several_denies_the_whole_change() {
        let policy = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![edit_rule("*.env", Effect::Deny)],
        };
        let request = change(Some(&["/w/a.rs", "/w/b.env"]));
        assert_eq!(decide(&policy, &project(), &request), Some(Effect::Deny));
        let first = change(Some(&["/w/b.env", "/w/a.rs"]));
        assert_eq!(decide(&policy, &project(), &first), Some(Effect::Deny));
    }

    /// Several files are allowed only when every one of them is allowed; one unknown file asks.
    #[test]
    fn several_files_are_allowed_only_when_every_one_is() {
        let policy = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![edit_rule("src/*", Effect::Allow)],
        };
        // A real project folder, so that the names are absolute on every system.
        let root = tempfile::tempdir().expect("a folder");
        let project = yukioshi_agent_protocol::project_root(root.path());
        let a = format!("{}/src/a.rs", project.root());
        let b = format!("{}/src/b.rs", project.root());
        let c = format!("{}/other/c.rs", project.root());
        let inside = change(Some(&[a.as_str(), b.as_str()]));
        assert_eq!(decide(&policy, &project, &inside), Some(Effect::Allow));
        let mixed = change(Some(&[a.as_str(), c.as_str()]));
        assert_eq!(decide(&policy, &project, &mixed), None);
    }

    /// A request whose names the adapter does not know asks, and only a deny can answer it.
    #[test]
    fn a_change_with_an_unknown_list_asks_unless_a_deny_covers_it() {
        let allow_all = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![edit_rule("*", Effect::Allow)],
        };
        assert_eq!(decide(&allow_all, &project(), &change(None)), None);
        let deny_all = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![edit_rule("*", Effect::Deny)],
        };
        assert_eq!(decide(&deny_all, &project(), &change(None)), Some(Effect::Deny));
    }

    fn read(target: &str) -> Request {
        Request {
            id: "read".into(),
            kind: RequestKind::Permission,
            title: "read a file".into(),
            detail: None,
            action: Some(Action::Read),
            target: Some(target.into()),
            targets: Some(vec![target.into()]),
            options: Vec::new(),
        }
    }

    fn rule_for(action: Action, pattern: &str, effect: Effect) -> PolicyRule {
        PolicyRule { action, pattern: pattern.into(), effect }
    }

    /// A file inside the project is read without a question when no rule is about reads.
    #[test]
    fn a_file_inside_the_project_is_read_without_a_question_by_default() {
        let root = tempfile::tempdir().expect("a folder");
        // The root is made the way a job makes it: canonical, so that a short Windows folder
        // name such as RUNNER~1 is judged as the place it is.
        let project = yukioshi_agent_protocol::project_root(root.path());
        let inside = format!("{}/src/main.rs", project.root());
        let policy = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: Vec::new(),
        };
        assert_eq!(
            decide(&policy, &project, &read(&inside)),
            Some(Effect::Allow),
            "a read of {inside} inside {} must need no question",
            project.root()
        );
    }

    /// A deny rule wins over the default, also for a link inside the project that leads to a
    /// denied file: the target is resolved before the rule is matched.
    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_project_to_a_denied_file_is_refused() {
        let root = tempfile::tempdir().expect("a folder");
        let secret = tempfile::tempdir().expect("a folder");
        let env = secret.path().join("prod.env");
        std::fs::write(&env, "KEY=1").expect("a file");
        let link = root.path().join("config.txt");
        std::os::unix::fs::symlink(&env, &link).expect("a link");
        let project =
            ProjectRoot::new(root.path().to_str().unwrap(), root.path().to_str().unwrap());
        let policy = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![rule_for(Action::Read, "*.env", Effect::Deny)],
        };
        let through_link = link.to_string_lossy().into_owned();
        assert_eq!(decide(&policy, &project, &read(&through_link)), Some(Effect::Deny));
    }

    /// A rule about reads, even an ask, takes the default away; so does a file outside the project.
    #[test]
    fn a_rule_about_reads_or_a_file_outside_the_project_still_asks() {
        let root = tempfile::tempdir().expect("a folder");
        let project =
            ProjectRoot::new(root.path().to_str().unwrap(), root.path().to_str().unwrap());
        let inside = root.path().join("notes.md").to_string_lossy().into_owned();
        let with_ask = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![rule_for(Action::Read, "*.md", Effect::Ask)],
        };
        assert_eq!(decide(&with_ask, &project, &read(&inside)), None);
        let none = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: Vec::new(),
        };
        assert_eq!(decide(&none, &project, &read("/elsewhere/outside.txt")), None);
    }

    /// A deny that a stricter running policy adds during the turn wins over the default too.
    #[test]
    fn a_read_denied_by_a_stricter_waiting_policy_is_refused_while_the_turn_runs() {
        let root = tempfile::tempdir().expect("a folder");
        let project =
            ProjectRoot::new(root.path().to_str().unwrap(), root.path().to_str().unwrap());
        let env = root.path().join(".env").to_string_lossy().into_owned();
        let running = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: Vec::new(),
        };
        let waiting = Policy {
            access: Access::Project,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![rule_for(Action::Read, "*.env", Effect::Deny)],
        };
        assert_eq!(
            decide_while_waiting(&running, Some(&waiting), &project, &read(&env)),
            Some(Effect::Deny)
        );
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

    /// Only less access, no network or a new deny rule is stricter; asking rules alone are not.
    #[test]
    fn a_policy_is_stricter_only_when_it_takes_access_network_or_a_deny_away() {
        let full = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Full,
            rules: Vec::new(),
        };
        let project = Policy { access: Access::Project, ..full.clone() };
        let read_only = Policy { access: Access::ReadOnly, ..full.clone() };
        assert!(is_stricter(&project, &full));
        assert!(is_stricter(&read_only, &project));
        assert!(!is_stricter(&full, &read_only));
        let offline = Policy { network: yukioshi_agent_protocol::Network::Off, ..full.clone() };
        assert!(is_stricter(&offline, &full));
        assert!(!is_stricter(&full, &offline));
        let deny = PolicyRule {
            action: Action::Command,
            pattern: "git push*".into(),
            effect: Effect::Deny,
        };
        let denying = Policy { rules: vec![deny.clone()], ..full.clone() };
        assert!(is_stricter(&denying, &full));
        assert!(!is_stricter(&denying, &denying));
        let ask = PolicyRule { effect: Effect::Ask, ..deny };
        assert!(!is_stricter(&Policy { rules: vec![ask], ..full.clone() }, &full));
    }

    #[test]
    fn a_stricter_waiting_policy_denies_and_asks_while_the_turn_runs() {
        let running = Policy::default();
        let mut waiting = Policy::default();
        waiting.rules.push(PolicyRule {
            action: Action::Command,
            pattern: "git push*".into(),
            effect: Effect::Deny,
        });
        let push = command(Some("git push"));
        assert_eq!(decide(&running, &project(), &push), None);
        let allowed = allow_git();
        assert_eq!(decide(&allowed, &project(), &command(Some("git status"))), Some(Effect::Allow));
        assert_eq!(
            decide_while_waiting(
                &allowed,
                Some(&waiting),
                &project(),
                &command(Some("git status"))
            ),
            None
        );
        assert_eq!(
            decide_while_waiting(&allowed, Some(&waiting), &project(), &push),
            Some(Effect::Deny)
        );
        assert_eq!(decide_while_waiting(&allowed, None, &project(), &push), Some(Effect::Allow));
    }

    #[test]
    fn a_parent_narrows_a_child_but_never_widens_it() {
        let deny =
            PolicyRule { action: Action::Command, pattern: "rm*".into(), effect: Effect::Deny };
        let own_allow =
            PolicyRule { action: Action::Command, pattern: "git *".into(), effect: Effect::Allow };
        let own = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Full,
            rules: vec![own_allow.clone()],
        };
        let parent = Policy {
            access: Access::ReadOnly,
            network: yukioshi_agent_protocol::Network::Off,
            rules: vec![deny.clone()],
        };
        let narrowed = narrow(&own, &parent);
        assert_eq!(narrowed.access, Access::ReadOnly);
        assert_eq!(narrowed.network, yukioshi_agent_protocol::Network::Off);
        assert_eq!(narrowed.rules, vec![own_allow, deny]);
        let wider = Policy {
            access: Access::Full,
            network: yukioshi_agent_protocol::Network::Full,
            rules: vec![],
        };
        assert_eq!(narrow(&narrowed, &wider), narrowed);
    }
}
