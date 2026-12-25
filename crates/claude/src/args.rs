//! The command line and the environment of a `claude` process.

use std::ffi::OsString;

use serde_json::Value;
use yukioshi_agent_protocol::SessionSpec;

/// Flags of every session. Permission prompts go over stdio, and the permission mode is always
/// `default`, so that no mode of Claude Code can skip a prompt.
const FIXED_ARGS: [&str; 11] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--include-partial-messages",
    "--permission-prompt-tool",
    "stdio",
    "--permission-mode=default",
    // Only the user's own settings are read. Project files come from the working folder, which
    // may be untrusted, and their allow rules would widen the policy of the job.
    "--setting-sources=user",
];

/// Builds the arguments of a session. `settings` is the policy, already turned into settings.
pub(crate) fn session_args(spec: &SessionSpec, settings: &Value) -> Vec<OsString> {
    let mut args: Vec<String> = FIXED_ARGS.iter().map(|arg| arg.to_string()).collect();
    args.push(format!("--settings={settings}"));
    if let Some(model) = &spec.model {
        args.push(format!("--model={model}"));
    }
    if let Some(effort) = &spec.effort {
        args.push(format!("--effort={effort}"));
    }
    if let Some(schema) = &spec.output_schema {
        args.push(format!("--json-schema={schema}"));
    }
    if let Some(id) = &spec.resume {
        args.push(format!("--resume={id}"));
    }
    if let Some(text) = &spec.instructions {
        args.push(format!("--append-system-prompt={text}"));
    }
    args.into_iter().map(OsString::from).collect()
}

/// Names of the variables of an outer Claude Code session. They would make the child believe it
/// runs inside that session, and `CLAUDE_CODE_*` can carry the outer session's sign-in.
pub(crate) fn session_variables() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| name == "CLAUDECODE" || name.starts_with("CLAUDE_CODE_"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn spec() -> SessionSpec {
        SessionSpec {
            cwd: PathBuf::from("/work"),
            model: None,
            effort: None,
            policy: Default::default(),
            output_schema: None,
            resume: None,
            instructions: None,
        }
    }

    fn text(args: &[OsString]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn fixed_flags_keep_prompts_on_and_never_skip_them() {
        let args = text(&session_args(&spec(), &json!({})));
        assert!(args.contains(&"--permission-mode=default".to_string()));
        assert!(args.windows(2).any(|pair| pair == ["--permission-prompt-tool", "stdio"]));
        for forbidden in ["bypassPermissions", "dontAsk", "acceptEdits", "auto", "dangerously"] {
            assert!(args.iter().all(|arg| !arg.contains(forbidden)), "found {forbidden}");
        }
    }

    #[test]
    fn optional_values_are_added_in_equals_form() {
        let mut session = spec();
        session.model = Some("haiku".into());
        session.effort = Some("low".into());
        session.resume = Some("abc".into());
        session.instructions = Some("-keep it short".into());
        session.output_schema = Some(json!({"type": "object"}));
        let args = text(&session_args(&session, &json!({"permissions": {}})));
        assert!(args.contains(&"--model=haiku".to_string()));
        assert!(args.contains(&"--effort=low".to_string()));
        assert!(args.contains(&"--resume=abc".to_string()));
        assert!(args.contains(&"--append-system-prompt=-keep it short".to_string()));
        assert!(args.contains(&"--json-schema={\"type\":\"object\"}".to_string()));
        assert!(args.contains(&"--settings={\"permissions\":{}}".to_string()));
    }
}
