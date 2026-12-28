//! The environment a child starts with: the backend's own, without what would
//! confuse the child, plus the mark that ties the child to this backend.

use std::collections::BTreeMap;

use yukioshi_agent_protocol::{AGENT_MARK_ENV, ProcessSpec};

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

/// Name endings of variables that hold a secret: tokens, passwords, keys and the
/// backend's own login. Compared in upper case.
const SECRET_SUFFIXES: &[&str] = &[
    "_TOKEN",
    "_SECRET",
    "_PASSWORD",
    "_PASSWD",
    "_PASSPHRASE",
    "_KEY",
    "_APIKEY",
    "_CREDENTIALS",
    "_AUTH_CONTENT",
];

/// Whole names that hold a secret, though their endings do not say so: a database password, a
/// database address with its password, a GitHub token, an npm or Docker registry login.
const SECRET_NAMES: &[&str] = &[
    "PGPASSWORD",
    "MYSQL_PWD",
    "DATABASE_URL",
    "GITHUB_PAT",
    "NPM_CONFIG__AUTH",
    "DOCKER_AUTH_CONFIG",
];

/// Sockets and display or session variables. They name the user's running services (an SSH agent,
/// the session bus with every keyring secret, the Wayland or X display), which a job must not reach
/// by default. A user who needs one lists it in the environment the job keeps.
const SOCKET_VARS: &[&str] = &[
    "SSH_AUTH_SOCK",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "GPG_AGENT_INFO",
];

/// Parts of names that hold a secret wherever they stand, such as the cloud
/// access key id that follows the access key.
const SECRET_PARTS: &[&str] = &["_ACCESS_KEY"];

/// Whether a variable name looks like it holds a secret. Names are matched in
/// upper case, so the rule holds on every system.
fn is_secret_name(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    SECRET_SUFFIXES.iter().any(|suffix| upper.ends_with(suffix))
        || SECRET_NAMES.contains(&upper.as_str())
        || SECRET_PARTS.iter().any(|part| upper.contains(part))
}

/// Drops the keys that would confuse a child or hold a secret, and sets the
/// mark to `token`. A mark inherited from another backend is dropped too: it
/// must not link the child to that backend's leftovers. Only the names are
/// logged, never the values.
pub fn clean_env(base: BTreeMap<String, String>, token: &str) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for (key, value) in base {
        if is_confusing(&key) || is_secret_name(&key) || is_named(&key, SOCKET_VARS) {
            tracing::info!(name = %key, "environment variable not passed to the agent");
        } else {
            env.insert(key, value);
        }
    }
    env.insert(AGENT_MARK_ENV.to_owned(), token.to_owned());
    env
}

/// The whole environment of one child: the backend's cleaned one, then the
/// names the user keeps, then the caller's additions and removals. The mark
/// cannot be removed.
pub(crate) fn child_env(spec: &ProcessSpec, token: &str) -> BTreeMap<String, String> {
    child_env_from(spec, inherited(), token)
}

/// `child_env` for a given backend environment.
fn child_env_from(
    spec: &ProcessSpec,
    base: BTreeMap<String, String>,
    token: &str,
) -> BTreeMap<String, String> {
    let mut env = clean_env(base.clone(), token);
    env.extend(kept(&spec.env_keep, &base));
    env.extend(spec.env_set.clone());
    for name in &spec.env_remove {
        if !is_named(name, &[AGENT_MARK_ENV]) {
            env.remove(name);
        }
    }
    env
}

/// The values of the names the user keeps, from the backend's environment. Confusing names and
/// the backend's own secrets are never kept, whatever the user lists.
fn kept(names: &[String], base: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for name in names.iter().filter(|name| !name.is_empty()) {
        if is_own_secret(name) || is_confusing(name) {
            tracing::info!(name = %name, "environment variable kept by the user is refused");
            continue;
        }
        if let Some((key, value)) = base.iter().find(|(key, _)| is_named(key, &[name.as_str()])) {
            env.insert(key.clone(), value.clone());
        }
    }
    env
}

/// The backend's own secrets: its server password, its job secrets and the like.
fn is_own_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let own = upper.starts_with("YUKIOSHI") || upper.starts_with("OPENCODE");
    own && (is_secret_name(name) || upper.contains("SERVER"))
}

fn is_confusing(name: &str) -> bool {
    is_named(name, PROVIDER_KEYS)
        || is_named(name, SESSION_VARS)
        || is_named(name, &[AGENT_MARK_ENV])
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
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn clean_env_drops_provider_keys_and_session_marks_and_sets_the_mark() {
        let base = BTreeMap::from(
            [
                ("PATH", "/usr/bin"),
                ("HOME", "/home/user"),
                ("ANTHROPIC_API_KEY", "key"),
                ("CLAUDECODE", "1"),
                (AGENT_MARK_ENV, "inherited-token"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        let env = clean_env(base, "child-token");
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/user"));
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        assert!(!env.contains_key("CLAUDECODE"));
        assert_eq!(env.get(AGENT_MARK_ENV).map(String::as_str), Some("child-token"));
    }

    #[test]
    fn clean_env_drops_secret_looking_names_and_keeps_program_names() {
        let base = BTreeMap::from(
            [
                ("PATH", "/usr/bin"),
                ("HOME", "/home/user"),
                ("XDG_CONFIG_HOME", "/home/user/.config"),
                ("LANG", "en_US.UTF-8"),
                ("HTTPS_PROXY", "http://proxy:3128"),
                ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
                ("SSL_CERT_FILE", "/etc/ssl/cert.pem"),
                ("YUKIOSHI_SERVER_PASSWORD", "server-secret"),
                ("YUKIOSHI_SERVER_USERNAME", "owner"),
                ("OPENCODE_SERVER_PASSWORD", "server-secret"),
                ("GITHUB_TOKEN", "ghp"),
                ("AWS_SECRET_ACCESS_KEY", "aws"),
                ("AWS_ACCESS_KEY_ID", "aws-id"),
                ("NPM_TOKEN", "npm"),
                ("DB_PASSWORD", "db"),
                ("SOME_API_KEY", "api"),
                ("YUKIOSHI_AUTH_CONTENT", "{}"),
                ("YUKIOSHI_EXPERIMENTAL_OUTPUT_TOKEN_MAX", "4096"),
                ("SSH_AUTH_SOCK", "/run/user/1000/ssh"),
                ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
                ("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("PGPASSWORD", "pg"),
                ("DATABASE_URL", "postgres://u:p@h/db"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        let env = clean_env(base, "child-token");
        for kept in [
            "PATH",
            "HOME",
            "XDG_CONFIG_HOME",
            "LANG",
            "HTTPS_PROXY",
            "SSL_CERT_FILE",
            "YUKIOSHI_SERVER_USERNAME",
            "YUKIOSHI_EXPERIMENTAL_OUTPUT_TOKEN_MAX",
        ] {
            assert!(env.contains_key(kept), "{kept} should reach the child");
        }
        for dropped in [
            "SSH_AUTH_SOCK",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "PGPASSWORD",
            "DATABASE_URL",
            "YUKIOSHI_SERVER_PASSWORD",
            "OPENCODE_SERVER_PASSWORD",
            "GITHUB_TOKEN",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_ACCESS_KEY_ID",
            "NPM_TOKEN",
            "DB_PASSWORD",
            "SOME_API_KEY",
            "YUKIOSHI_AUTH_CONTENT",
        ] {
            assert!(!env.contains_key(dropped), "{dropped} must not reach the child");
        }
    }

    fn spec_keeping(names: &[&str]) -> ProcessSpec {
        ProcessSpec {
            program: PathBuf::from("/usr/bin/agent"),
            args: Vec::new(),
            cwd: PathBuf::from("/w"),
            env_set: BTreeMap::new(),
            env_remove: Vec::new(),
            env_keep: names.iter().map(|name| name.to_string()).collect(),
        }
    }

    #[test]
    fn a_name_the_user_keeps_reaches_the_child_and_the_backends_own_secrets_never_do() {
        let base = BTreeMap::from(
            [
                ("AWS_ACCESS_KEY_ID", "aws-id"),
                ("AWS_SECRET_ACCESS_KEY", "aws-secret"),
                ("GITHUB_TOKEN", "ghp"),
                ("YUKIOSHI_SERVER_PASSWORD", "server-secret"),
                ("OPENCODE_SERVER_PASSWORD", "server-secret"),
                ("YUKIOSHI_JOB_SECRET", "job-secret"),
                ("ANTHROPIC_API_KEY", "provider"),
            ]
            .map(|(k, v)| (k.to_owned(), v.to_owned())),
        );
        let names = [
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "GITHUB_TOKEN",
            "YUKIOSHI_SERVER_PASSWORD",
            "OPENCODE_SERVER_PASSWORD",
            "YUKIOSHI_JOB_SECRET",
            "ANTHROPIC_API_KEY",
            AGENT_MARK_ENV,
            "",
        ];
        let env = child_env_from(&spec_keeping(&names), base, "child-token");
        for kept in ["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY", "GITHUB_TOKEN"] {
            assert!(env.contains_key(kept), "{kept} should reach the child");
        }
        for never in [
            "YUKIOSHI_SERVER_PASSWORD",
            "OPENCODE_SERVER_PASSWORD",
            "YUKIOSHI_JOB_SECRET",
            "ANTHROPIC_API_KEY",
        ] {
            assert!(!env.contains_key(never), "{never} must not reach the child");
        }
        assert_eq!(env.get(AGENT_MARK_ENV).map(String::as_str), Some("child-token"));
    }

    #[test]
    fn without_a_name_the_secret_is_still_dropped() {
        let base = BTreeMap::from([("GITHUB_TOKEN".to_owned(), "ghp".to_owned())]);
        let env = child_env_from(&spec_keeping(&[]), base, "child-token");
        assert!(!env.contains_key("GITHUB_TOKEN"));
    }
}
