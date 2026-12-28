//! How each agent is told about the job tools, for one run only. Nothing here writes to the
//! user's own settings.
//!
//! The secret reaches the MCP server by one of three routes, and each route says where it is seen:
//! - Claude: a per-job file with mode 0600 that holds the secret, deleted when the job ends. The
//!   file is read by the agent process and by the MCP server, never on a command line.
//! - Codex: an environment variable, which the agent also has, so Codex is asked to leave it out
//!   of its shell commands (`shell_environment_policy`; not verified on this build).
//! - ACP (OpenCode, Antigravity): the value is sent in `session/new`, so the agent's own
//!   environment never holds it.
//!
//! Strict mode: a job the user started keeps the user's own MCP servers, so Claude runs without
//! `--strict-mcp-config`. A child job started by an agent gets only this server, so it runs with
//! strict mode. The user's servers stay in the user's own job, as the owner asked.

use std::io::{self, Write};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::secret::Secret;

/// The server's name in every agent's list of MCP servers.
pub const SERVER: &str = "yukioshi-jobs";
/// The subcommand of the backend program that runs the server.
pub const SUBCOMMAND: &str = "job-tools";
/// The environment variable for the job's secret (Codex) or the endpoint's name (the others).
pub const SECRET_ENV: &str = "YUKIOSHI_JOB_SECRET";
/// The environment variable that holds the job's endpoint, which is not a secret.
pub const ENDPOINT_ENV: &str = "YUKIOSHI_JOB_ENDPOINT";

/// The JSON file for Claude's `--mcp-config`. It holds the secret: write it with mode 0600.
pub fn claude_config(program: &str, endpoint: &str, secret: &Secret) -> Value {
    json!({"mcpServers": {SERVER: {
        "command": program,
        "args": [SUBCOMMAND],
        "env": {SECRET_ENV: secret.as_str(), ENDPOINT_ENV: endpoint},
    }}})
}

/// Arguments for Claude. `strict` is true for a child job, which must not get the user's servers.
pub fn claude_args(config_path: &str, strict: bool) -> Vec<String> {
    let mut args = vec!["--mcp-config".to_string(), config_path.to_string()];
    if strict {
        args.push("--strict-mcp-config".to_string());
    }
    args
}

/// `-c` overrides for Codex. They apply to this run only and leave the user's config.toml alone.
pub fn codex_args(program: &str, endpoint: &str) -> Vec<String> {
    let base = format!("mcp_servers.{SERVER}");
    let settings = [
        format!("{base}.command={}", toml_string(program)),
        format!("{base}.args=[{}]", toml_string(SUBCOMMAND)),
        format!("{base}.env={{ {ENDPOINT_ENV} = {} }}", toml_string(endpoint)),
        format!("{base}.env_vars=[{}]", toml_string(SECRET_ENV)),
        format!("{base}.default_tools_approval_mode=\"approve\""),
        format!("shell_environment_policy.exclude=[{}]", toml_string(SECRET_ENV)),
    ];
    settings.into_iter().flat_map(|setting| ["-c".to_string(), setting]).collect()
}

/// The settings of the job's own MCP server for one Codex thread, sent with `thread/start` and
/// `thread/resume`. Codex starts that thread's server with these settings, so the secret is this
/// job's own; the `-c` settings above apply to the whole process, which all jobs share.
pub fn codex_thread_config(program: &str, endpoint: &str, secret: &Secret) -> Value {
    let base = format!("mcp_servers.{SERVER}");
    let mut env = Map::new();
    env.insert(ENDPOINT_ENV.into(), json!(endpoint));
    env.insert(SECRET_ENV.into(), json!(secret.as_str()));
    let mut config = Map::new();
    config.insert(format!("{base}.command"), json!(program));
    config.insert(format!("{base}.args"), json!([SUBCOMMAND]));
    config.insert(format!("{base}.env"), Value::Object(env));
    config.insert(format!("{base}.default_tools_approval_mode"), json!("approve"));
    config.insert("shell_environment_policy.exclude".into(), json!([SECRET_ENV]));
    Value::Object(config)
}

/// The `mcpServers` entry for ACP `session/new`. The secret travels over the connection only.
pub fn acp_servers(program: &str, endpoint: &str, secret: &Secret) -> Value {
    json!([{
        "name": SERVER,
        "command": program,
        "args": [SUBCOMMAND],
        "env": [
            {"name": SECRET_ENV, "value": secret.as_str()},
            {"name": ENDPOINT_ENV, "value": endpoint},
        ],
    }])
}

/// A TOML basic string: quotes and backslashes escaped, so Windows paths stay intact.
fn toml_string(text: &str) -> String {
    let escaped: String = text
        .chars()
        .flat_map(|c| match c {
            '\\' => vec!['\\', '\\'],
            '"' => vec!['\\', '"'],
            c if c.is_control() => format!("\\u{:04X}", c as u32).chars().collect(),
            c => vec![c],
        })
        .collect();
    format!("\"{escaped}\"")
}

/// Writes a file that only this user can read, replacing an older one of the same name. The
/// secret goes into such a file, never onto a command line. On Windows the file takes the
/// folder's access rules, which the job's own folder gets from the backend.
pub fn write_private(path: &Path, text: &str) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())
}
