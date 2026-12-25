//! The environment a child starts with: the backend's own, without what would
//! confuse the child, plus the mark that ties the child to this backend.

use std::collections::BTreeMap;

use yukioshi_agent_protocol::ProcessSpec;

/// Variable that marks every process a backend starts. Its value is the child's token.
pub const MARK_VAR: &str = "YUKIOSHI_AGENT_MARK";

/// Provider keys. Each agent signs in with its own login, so a key inherited
/// from the user's shell would bill the wrong account (agent-protocols.md, sections 1.11, 2.11, 3.11, 4).
const PROVIDER_KEYS: &[&str] = &[
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "GEMINI_API_KEY",
];

/// Variables a surrounding Claude Code session sets; a nested Claude Code would
/// take itself for a child of that session (agent-protocols.md, section 2.11).
const SESSION_VARS: &[&str] = &["CLAUDECODE", "CLAUDE_CODE_CHILD_SESSION"];

/// Drops the keys that would confuse a child and sets the mark to `token`.
/// A mark inherited from another backend is dropped too: it must not link the
/// child to that backend's leftovers.
pub fn clean_env(base: BTreeMap<String, String>, token: &str) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = base
        .into_iter()
        .filter(|(key, _)| {
            !is_named(key, PROVIDER_KEYS)
                && !is_named(key, SESSION_VARS)
                && !is_named(key, &[MARK_VAR])
        })
        .collect();
    env.insert(MARK_VAR.to_owned(), token.to_owned());
    env
}

/// The whole environment of one child: the backend's cleaned one, then the
/// caller's additions and removals. The mark cannot be removed.
pub(crate) fn child_env(spec: &ProcessSpec, token: &str) -> BTreeMap<String, String> {
    let mut env = clean_env(inherited(), token);
    env.extend(spec.env_set.clone());
    for name in &spec.env_remove {
        if !is_named(name, &[MARK_VAR]) {
            env.remove(name);
        }
    }
    env
}

/// The backend's environment. Entries that are not UTF-8 are dropped, because a
/// spec carries text only.
fn inherited() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// Environment names are case-insensitive on Windows.
pub(crate) fn is_named(key: &str, names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| if cfg!(windows) { key.eq_ignore_ascii_case(name) } else { key == *name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_env_drops_provider_keys_and_session_marks_and_sets_the_mark() {
        let base = BTreeMap::from(
            [
                ("PATH", "/usr/bin"),
                ("HOME", "/home/user"),
                ("ANTHROPIC_API_KEY", "key"),
                ("CLAUDECODE", "1"),
                (MARK_VAR, "inherited-token"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        let env = clean_env(base, "child-token");
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/user"));
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        assert!(!env.contains_key("CLAUDECODE"));
        assert_eq!(env.get(MARK_VAR).map(String::as_str), Some("child-token"));
    }
}
