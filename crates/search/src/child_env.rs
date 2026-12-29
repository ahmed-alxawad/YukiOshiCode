//! The environment of the child programs the code search package starts, such as Graphify.
//!
//! YukiOshi's own passwords and sign-ins never reach a child. The user's other variables pass through, because
//! those programs need them (PATH, proxies, toolchains, the user's own keys).

use std::ffi::OsString;

/// Variables of YukiOshi that carry the server password or a sign-in. No child program needs them.
pub const OWN_SECRET_VARIABLES: [&str; 5] = [
    "YUKIOSHI_PASSWORD",
    "YUKIOSHI_SERVER_PASSWORD",
    "YUKIOSHI_AUTH_CONTENT",
    "YUKIOSHI_API_KEY",
    "YUKIOSHI_SSH_ASKPASS_TOKEN",
];

const HIDE_LIST_VARIABLE: &str = "YUKIOSHI_SHELL_HIDE_ENV";
/// Used when PATHEXT is missing on Windows: without it PowerShell opens a program in a window of its own.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// The environment of this process, filtered for a child program. Windows names are compared without case.
pub fn child_environment() -> Vec<(OsString, OsString)> {
    let host: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    filter_environment(&host, cfg!(windows))
}

/// Filters a host environment: drops YukiOshi's secrets and the names listed in `YUKIOSHI_SHELL_HIDE_ENV`.
/// On Windows, adds PATHEXT when the host has none.
pub fn filter_environment(
    host: &[(OsString, OsString)],
    case_insensitive: bool,
) -> Vec<(OsString, OsString)> {
    let key = |name: &str| if case_insensitive { name.to_uppercase() } else { name.to_string() };
    let hidden: Vec<String> = hidden_names(host).iter().map(|name| key(name)).collect();
    let secrets: Vec<String> = OWN_SECRET_VARIABLES.iter().map(|name| key(name)).collect();
    let mut env: Vec<(OsString, OsString)> = host
        .iter()
        .filter(|(name, _)| {
            let name = key(&name.to_string_lossy());
            !hidden.contains(&name) && !secrets.contains(&name)
        })
        .cloned()
        .collect();
    if case_insensitive && !env.iter().any(|(name, _)| key(&name.to_string_lossy()) == "PATHEXT") {
        env.push((OsString::from("PATHEXT"), OsString::from(DEFAULT_PATHEXT)));
    }
    env
}

/// The names listed, comma separated, in the variable that hides variables from child programs.
fn hidden_names(host: &[(OsString, OsString)]) -> Vec<String> {
    host.iter()
        .filter(|(name, _)| name.to_string_lossy() == HIDE_LIST_VARIABLE)
        .flat_map(|(_, value)| {
            value
                .to_string_lossy()
                .split(',')
                .map(|name| name.trim().to_string())
                .collect::<Vec<_>>()
        })
        .filter(|name| !name.is_empty())
        .collect()
}
