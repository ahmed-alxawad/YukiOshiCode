//! The permission rules of a job. Every part of the backend decides a permission request with
//! `decide_permission`, so one rule gives one answer wherever it is checked.

use crate::paths::{NamedPath, ProjectRoot, absolute_in, normalize, relative_to};
use crate::{Access, Action, Effect, Policy, PolicyRule};

/// Windows and macOS file systems ignore case, so names are matched that way on them.
const IGNORE_CASE: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// Decides a permission request. `targets` are everything the request names: each file of a
/// change, each command. Paths are judged against the project `root`. An empty slice means the
/// request names nothing, which only a deny can answer.
///
/// `Some(Deny)` when any target is denied, `Some(Allow)` only when every target is allowed, and
/// `None` when the user has to answer.
pub fn decide_permission(
    policy: &Policy,
    root: &ProjectRoot,
    action: Action,
    targets: &[NamedPath],
) -> Option<Effect> {
    decide_with_case(policy, root, action, targets, IGNORE_CASE)
}

/// The check with the case rule given, so that both behaviours can be tested on any system.
fn decide_with_case(
    policy: &Policy,
    root: &ProjectRoot,
    action: Action,
    targets: &[NamedPath],
    ignore_case: bool,
) -> Option<Effect> {
    if is_hard_limit(policy, action) {
        return Some(Effect::Deny);
    }
    if targets.is_empty() {
        let denied = policy.rules.iter().any(|rule| {
            rule.action == action
                && rule.effect == Effect::Deny
                && matches(&rule.pattern, "", action, ignore_case)
        });
        return denied.then_some(Effect::Deny);
    }
    let mut every_allowed = true;
    for target in targets {
        match decide_target(policy, root, action, target, ignore_case) {
            Some(Effect::Deny) => return Some(Effect::Deny),
            Some(_) => {}
            None => every_allowed = false,
        }
    }
    every_allowed.then_some(Effect::Allow)
}

/// Whether an approval of a place still counts under the policy: an edit that project access
/// limits to the project does not count outside the root. `real` is the place of the file.
pub fn approval_reaches(policy: &Policy, root: &ProjectRoot, action: Action, real: &str) -> bool {
    let outside = relative_to(root.root(), &normalize(real), IGNORE_CASE).is_none();
    !(policy.access == Access::Project && action == Action::Edit && outside)
}

/// Access and the network setting are limits that no rule can widen.
fn is_hard_limit(policy: &Policy, action: Action) -> bool {
    match action {
        Action::Edit => policy.access == Access::ReadOnly,
        Action::Network => !policy.network.permitted(),
        Action::Command | Action::Read | Action::Tool => false,
    }
}

fn decide_target(
    policy: &Policy,
    root: &ProjectRoot,
    action: Action,
    target: &NamedPath,
    ignore_case: bool,
) -> Option<Effect> {
    match action {
        Action::Edit | Action::Read => decide_file(policy, root, action, target, ignore_case),
        Action::Command | Action::Network | Action::Tool => {
            decide_text(policy, action, &target.text, ignore_case)
        }
    }
}

/// Any matching deny wins. Otherwise the first matching rule decides, and an allow counts only
/// where its `*` cannot stretch over more than it was written for.
fn decide_text(policy: &Policy, action: Action, text: &str, ignore_case: bool) -> Option<Effect> {
    let mut matching = policy
        .rules
        .iter()
        .filter(|rule| rule.action == action && matches(&rule.pattern, text, action, ignore_case));
    let first = matching.clone().next()?;
    if matching.any(|rule| rule.effect == Effect::Deny) {
        return Some(Effect::Deny);
    }
    let allowed = first.effect == Effect::Allow
        && !stretches(first, action, text)
        && read_only_allows(policy, action, first, text);
    allowed.then_some(Effect::Allow)
}

/// Under read-only access a command is allowed only when its rule names a program, so that a
/// general allow cannot reach anything, and when it writes no file, by a redirection or `tee`.
fn read_only_allows(policy: &Policy, action: Action, rule: &PolicyRule, text: &str) -> bool {
    if policy.access != Access::ReadOnly || action != Action::Command {
        return true;
    }
    names_program(&rule.pattern) && !writes_to_a_file(text)
}

fn names_program(pattern: &str) -> bool {
    pattern.split_whitespace().next().is_some_and(|word| !word.contains('*'))
}

fn writes_to_a_file(text: &str) -> bool {
    text.contains('>')
        || text
            .split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')'))
            .any(|word| word == "tee")
}

/// A file is denied when a deny matches any form of it. It is allowed only when it leads inside
/// the project root and the rules allow its relative form, or when a rule without `*` names its
/// absolute place exactly. A file whose place is unknown is never allowed.
fn decide_file(
    policy: &Policy,
    root: &ProjectRoot,
    action: Action,
    target: &NamedPath,
    ignore_case: bool,
) -> Option<Effect> {
    let forms = file_forms(root, target, ignore_case);
    let denied = policy.rules.iter().any(|rule| {
        rule.action == action
            && rule.effect == Effect::Deny
            && forms.iter().any(|form| matches(&rule.pattern, form, action, ignore_case))
    });
    if denied {
        return Some(Effect::Deny);
    }
    let real = normalize(target.real.as_deref()?);
    let relative = relative_to(root.root(), &real, ignore_case);
    if policy.access == Access::Project && action == Action::Edit && relative.is_none() {
        return None;
    }
    if first_file_rule(&policy.rules, action, relative.as_deref(), &real, &target.text, ignore_case)
    {
        return Some(Effect::Allow);
    }
    // A read inside the project needs no rule when the policy has no rule about reads at all. A
    // rule about reads, even an ask, takes that default away. The deny above has already won.
    let read_by_default = action == Action::Read
        && relative.is_some()
        && policy.rules.iter().all(|rule| rule.action != Action::Read);
    read_by_default.then_some(Effect::Allow)
}

/// Every form a file deny must match: as written, absolute from the working folder, relative to
/// the root, and the place it leads to with links followed, in both absolute and relative form.
fn file_forms(root: &ProjectRoot, target: &NamedPath, ignore_case: bool) -> Vec<String> {
    let lexical = absolute_in(root.folder(), &target.text);
    let mut forms = vec![normalize(&target.text), lexical.clone()];
    forms.extend(relative_to(root.root(), &lexical, ignore_case));
    if let Some(real) = target.real.as_deref() {
        let real = normalize(real);
        forms.extend(relative_to(root.root(), &real, ignore_case));
        forms.push(real);
    }
    forms
}

/// The first rule in the order of the policy that matches the file decides, whichever form of the
/// file it matches: the relative form, or the absolute place for a rule without `*`. An allow
/// counts only where its `*` cannot stretch over what the agent wrote.
fn first_file_rule(
    rules: &[PolicyRule],
    action: Action,
    relative: Option<&str>,
    real: &str,
    written: &str,
    ignore_case: bool,
) -> bool {
    let first = rules.iter().filter(|rule| rule.action == action).find(|rule| {
        relative.is_some_and(|form| matches(&rule.pattern, form, action, ignore_case))
            || (!rule.pattern.contains('*') && matches(&rule.pattern, real, action, ignore_case))
    });
    first.is_some_and(|rule| rule.effect == Effect::Allow && !stretches(rule, action, written))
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

/// Whether a rule pattern matches a text. Commands and paths treat `\` as `/`, and on a system that
/// ignores case they ignore case too, as YukiOshi's own matching does. Hosts and tool names match
/// as written.
fn matches(pattern: &str, text: &str, action: Action, ignore_case: bool) -> bool {
    match action {
        Action::Network | Action::Tool => glob(pattern, text),
        Action::Command | Action::Edit | Action::Read => {
            let fold = |part: &str| {
                let part = part.replace('\\', "/");
                // Unicode lower case, so an accented name matches its capital on macOS too.
                if ignore_case { part.to_lowercase() } else { part }
            };
            glob(&fold(pattern), &fold(text))
        }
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

    const ROOT: &str = "/w/project";

    /// Decides as a job whose folder is the root, with the case rule given.
    fn decide_in(
        policy: &Policy,
        action: Action,
        targets: &[&str],
        ignore_case: bool,
    ) -> Option<Effect> {
        let root = ProjectRoot::new(ROOT, ROOT);
        let named: Vec<NamedPath> =
            targets.iter().map(|text| NamedPath::without_links(ROOT, text)).collect();
        decide_with_case(policy, &root, action, &named, ignore_case)
    }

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
        Policy { rules, network: crate::Network::Full, ..Policy::default() }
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
                    network: crate::Network::Off,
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
            let got = decide_in(&case.policy, case.action, case.targets, false);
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

    #[test]
    fn an_absolute_path_is_judged_by_its_relative_form_too() {
        use Action::Edit;
        use Effect::{Allow, Deny};
        let policy = with_rules(vec![rule(Edit, "*", Allow), rule(Edit, "secrets/*", Deny)]);
        assert_eq!(decide_in(&policy, Edit, &["/w/project/secrets/x"], false), Some(Deny));
    }

    #[test]
    fn a_backslash_separates_the_parts_of_a_path_rule() {
        use Action::Edit;
        use Effect::{Allow, Deny};
        let policy = with_rules(vec![rule(Edit, "*", Allow), rule(Edit, "secrets/*", Deny)]);
        assert_eq!(decide_in(&policy, Edit, &["secrets\\x"], false), Some(Deny));
    }

    #[test]
    fn a_backslash_separates_the_parts_of_a_command_rule() {
        use Action::Command;
        use Effect::{Allow, Deny};
        let policy = with_rules(vec![rule(Command, "*", Allow), rule(Command, "tools/*", Deny)]);
        assert_eq!(decide_in(&policy, Command, &["tools\\run"], false), Some(Deny));
    }

    #[test]
    fn a_wildcard_allow_does_not_reach_outside_the_root() {
        use Action::{Edit, Read};
        use Effect::Allow;
        let policy = with_rules(vec![rule(Edit, "*", Allow), rule(Read, "*", Allow)]);
        assert_eq!(decide_in(&policy, Edit, &["/etc/passwd"], false), None);
        assert_eq!(decide_in(&policy, Read, &["../other/x"], false), None);
    }

    #[test]
    fn a_relative_file_is_judged_from_the_folder_of_the_job() {
        use Action::Edit;
        use Effect::{Allow, Deny};
        let root = ProjectRoot::new(ROOT, "/w/project/sub");
        let policy = with_rules(vec![rule(Edit, "sub/*", Allow), rule(Edit, "x", Deny)]);
        let inside = NamedPath::without_links("/w/project/sub", "a.rs");
        let climbs = NamedPath::without_links("/w/project/sub", "../x");
        assert_eq!(decide_with_case(&policy, &root, Edit, &[inside], false), Some(Allow));
        assert_eq!(decide_with_case(&policy, &root, Edit, &[climbs], false), Some(Deny));
    }

    #[test]
    fn a_deny_on_the_place_a_link_leads_to_denies_the_link() {
        use Action::Edit;
        use Effect::{Allow, Deny};
        let root = ProjectRoot::new(ROOT, ROOT);
        let policy = with_rules(vec![rule(Edit, "*", Allow), rule(Edit, "/etc/*", Deny)]);
        let link = NamedPath { text: "link.txt".into(), real: Some("/etc/hosts".into()) };
        assert_eq!(decide_with_case(&policy, &root, Edit, &[link], false), Some(Deny));
    }

    #[test]
    fn a_link_out_of_the_root_is_not_allowed_by_a_wildcard() {
        use Action::Edit;
        use Effect::Allow;
        let root = ProjectRoot::new(ROOT, ROOT);
        let policy = with_rules(vec![rule(Edit, "*", Allow)]);
        let link = NamedPath { text: "link.txt".into(), real: Some("/etc/hosts".into()) };
        assert_eq!(decide_with_case(&policy, &root, Edit, &[link], false), None);
    }

    #[test]
    fn an_approval_does_not_reach_an_edit_outside_the_project_under_project_access() {
        let project = Policy { access: Access::Project, ..Policy::default() };
        let full = Policy { access: Access::Full, ..Policy::default() };
        assert!(!approval_reaches(&project, &ProjectRoot::new(ROOT, ROOT), Action::Edit, "/etc/x"));
        assert!(approval_reaches(&full, &ProjectRoot::new(ROOT, ROOT), Action::Edit, "/etc/x"));
        assert!(approval_reaches(
            &project,
            &ProjectRoot::new(ROOT, ROOT),
            Action::Edit,
            "/w/project/a"
        ));
    }

    #[test]
    fn the_first_rule_in_order_decides_whichever_form_of_the_file_it_names() {
        use Action::Edit;
        use Effect::{Allow, Ask};
        let policy = Policy {
            access: Access::Full,
            ..with_rules(vec![
                rule(Edit, "/w/project/src/secret.rs", Ask),
                rule(Edit, "src/*", Allow),
            ])
        };
        assert_eq!(decide_in(&policy, Edit, &["src/secret.rs"], false), None);
        assert_eq!(decide_in(&policy, Edit, &["src/lib.rs"], false), Some(Allow));
    }

    #[test]
    fn an_absolute_name_without_wildcard_allows_exactly_that_place() {
        use Action::Edit;
        use Effect::Allow;
        let policy =
            Policy { access: Access::Full, ..with_rules(vec![rule(Edit, "/etc/hosts", Allow)]) };
        assert_eq!(decide_in(&policy, Edit, &["/etc/hosts"], false), Some(Allow));
        assert_eq!(decide_in(&policy, Edit, &["/etc/passwd"], false), None);
    }

    #[test]
    fn project_access_never_lets_an_allow_edit_outside_the_root() {
        use Action::Edit;
        use Effect::{Allow, Deny};
        let allow_hosts = Policy {
            access: Access::Project,
            network: crate::Network::Full,
            rules: vec![rule(Edit, "/etc/hosts", Allow)],
        };
        assert_eq!(decide_in(&allow_hosts, Edit, &["/etc/hosts"], false), None);
        let full = Policy { access: Access::Full, ..allow_hosts.clone() };
        assert_eq!(decide_in(&full, Edit, &["/etc/hosts"], false), Some(Allow));
        let deny_etc = Policy {
            access: Access::Project,
            network: crate::Network::Full,
            rules: vec![rule(Edit, "*", Allow), rule(Edit, "/etc/*", Deny)],
        };
        assert_eq!(decide_in(&deny_etc, Edit, &["/etc/hosts"], false), Some(Deny));
    }

    #[test]
    fn read_only_commands_need_a_named_program_and_no_file_writes() {
        use Action::Command;
        use Effect::{Allow, Deny};
        let read_only =
            |rules| Policy { access: Access::ReadOnly, network: crate::Network::Full, rules };
        let general = read_only(vec![rule(Command, "*", Allow)]);
        assert_eq!(decide_in(&general, Command, &["ls"], false), None);
        let diff = read_only(vec![rule(Command, "git diff *", Allow)]);
        assert_eq!(decide_in(&diff, Command, &["git diff HEAD"], false), Some(Allow));
        let writes = read_only(vec![
            rule(Command, "echo hi > out.txt", Allow),
            rule(Command, "cat a | tee b", Allow),
        ]);
        assert_eq!(decide_in(&writes, Command, &["echo hi > out.txt"], false), None);
        assert_eq!(decide_in(&writes, Command, &["cat a | tee b"], false), None);
        let denied =
            read_only(vec![rule(Command, "git diff *", Allow), rule(Command, "git diff*", Deny)]);
        assert_eq!(decide_in(&denied, Command, &["git diff HEAD"], false), Some(Deny));
        let project = Policy {
            access: Access::Project,
            network: crate::Network::Full,
            rules: vec![rule(Command, "echo hi > out.txt", Allow)],
        };
        assert_eq!(decide_in(&project, Command, &["echo hi > out.txt"], false), Some(Allow));
    }

    #[test]
    fn a_file_whose_place_is_unknown_is_never_allowed() {
        use Action::Edit;
        use Effect::Allow;
        let root = ProjectRoot::new(ROOT, ROOT);
        let policy = with_rules(vec![rule(Edit, "*", Allow)]);
        let unknown = NamedPath::text("a.rs");
        assert_eq!(decide_with_case(&policy, &root, Edit, &[unknown], false), None);
    }

    #[test]
    fn case_is_ignored_only_where_the_system_ignores_it() {
        use Action::{Command, Edit};
        use Effect::{Allow, Deny};
        let policy = with_rules(vec![
            rule(Edit, "*", Allow),
            rule(Edit, "secrets/*", Deny),
            rule(Command, "*", Allow),
            rule(Command, "tools/*", Deny),
        ]);
        assert_eq!(decide_in(&policy, Edit, &["Secrets/x"], true), Some(Deny));
        assert_eq!(decide_in(&policy, Edit, &["Secrets/x"], false), Some(Allow));
        assert_eq!(decide_in(&policy, Command, &["TOOLS/run"], true), Some(Deny));
        assert_eq!(decide_in(&policy, Command, &["TOOLS/run"], false), Some(Allow));
    }

    #[test]
    fn accented_names_match_across_case_where_the_system_ignores_case() {
        use Action::Edit;
        assert!(matches("dossier/é*", "Dossier/É/a.txt", Edit, true));
        assert!(!matches("dossier/é*", "Dossier/É/a.txt", Edit, false));
    }

    #[test]
    fn hosts_and_tools_keep_their_case() {
        use Action::Tool;
        use Effect::{Allow, Deny};
        let policy = with_rules(vec![rule(Tool, "*", Allow), rule(Tool, "mcp__Docs__*", Deny)]);
        assert_eq!(decide_in(&policy, Tool, &["mcp__docs__search"], true), Some(Allow));
    }
}
