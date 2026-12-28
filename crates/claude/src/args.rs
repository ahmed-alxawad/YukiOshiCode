//! The command line and the environment of a `claude` process.

use std::ffi::OsString;
use std::io;

use serde_json::Value;
use yukioshi_agent_protocol::{AgentError, SessionSpec};

/// Longest text of the instructions that goes on the command line, when no file is used.
pub(crate) const INSTRUCTIONS_ARG_LIMIT: usize = 6000;
/// Longest JSON schema on the command line. A Windows command line, through a `.cmd` shim, is short.
pub(crate) fn schema_limit() -> usize {
    if cfg!(windows) { 6000 } else { 100_000 }
}
/// The file in the job's folder that holds the instructions, when Claude Code reads one.
pub(crate) const INSTRUCTIONS_FILE: &str = "system-prompt.txt";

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

/// Builds the arguments of a session. `settings` is the policy, already turned into settings. The
/// instructions are not here: they go by a file or by `instruction_arg`.
pub(crate) fn session_args(
    spec: &SessionSpec,
    settings: &Value,
) -> Result<Vec<OsString>, AgentError> {
    let mut args: Vec<String> = FIXED_ARGS.iter().map(|arg| arg.to_string()).collect();
    args.push(format!("--settings={settings}"));
    if let Some(model) = &spec.model {
        args.push(format!("--model={model}"));
    }
    if let Some(effort) = &spec.effort {
        args.push(format!("--effort={effort}"));
    }
    if let Some(schema) = &spec.output_schema {
        let text = schema.to_string();
        if text.len() > schema_limit() {
            return Err(too_long("the output schema", schema_limit(), text.len()));
        }
        args.push(format!("--json-schema={text}"));
    }
    if let Some(id) = &spec.resume {
        args.push(format!("--resume={id}"));
    }
    Ok(args.into_iter().map(OsString::from).collect())
}

/// The instructions on the command line. Only a short text fits there, so a longer one needs the
/// file route, which needs a job folder and a Claude Code that reads the file.
pub(crate) fn instruction_arg(text: &str) -> Result<OsString, AgentError> {
    if text.len() > INSTRUCTIONS_ARG_LIMIT {
        return Err(AgentError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "the instructions are {} bytes, and only {INSTRUCTIONS_ARG_LIMIT} fit on the \
                 command line; they need a job with job tools and a Claude Code that reads a file",
                text.len()
            ),
        )));
    }
    Ok(OsString::from(format!("--append-system-prompt={text}")))
}

/// Whether the output of `claude --help` names the flag that reads the instructions from a file.
pub(crate) fn help_has_instruction_file(help: &str) -> bool {
    help.contains("append-system-prompt[-file]") || help.contains("append-system-prompt-file")
}

fn too_long(what: &str, limit: usize, size: usize) -> AgentError {
    AgentError::Io(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{what} is {size} bytes, and the limit on this system is {limit} bytes"),
    ))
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
            isolation: Default::default(),
            resume_as: Default::default(),
            cwd: PathBuf::from("/work"),
            model: None,
            effort: None,
            policy: Default::default(),
            output_schema: None,
            resume: None,
            instructions: None,
            job_tools: None,
        }
    }

    fn text(args: &[OsString]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn fixed_flags_keep_prompts_on_and_never_skip_them() {
        let args = text(&session_args(&spec(), &json!({})).unwrap());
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
        session.output_schema = Some(json!({"type": "object"}));
        let args = text(&session_args(&session, &json!({"permissions": {}})).unwrap());
        assert!(args.contains(&"--model=haiku".to_string()));
        assert!(args.contains(&"--effort=low".to_string()));
        assert!(args.contains(&"--resume=abc".to_string()));
        assert!(args.contains(&"--json-schema={\"type\":\"object\"}".to_string()));
        assert!(args.contains(&"--settings={\"permissions\":{}}".to_string()));
    }

    #[test]
    fn a_short_instruction_text_is_an_argument_and_a_long_one_is_refused() {
        let short = "b".repeat(INSTRUCTIONS_ARG_LIMIT);
        assert_eq!(
            instruction_arg(&short).unwrap(),
            OsString::from(format!("--append-system-prompt={short}"))
        );
        let long = "b".repeat(INSTRUCTIONS_ARG_LIMIT + 1);
        let error = instruction_arg(&long).unwrap_err();
        assert!(error.to_string().contains("6001 bytes"), "{error}");
    }

    #[test]
    fn a_schema_over_the_limit_is_refused_with_its_size() {
        let mut session = spec();
        session.output_schema = Some(json!("x".repeat(schema_limit())));
        let error = session_args(&session, &json!({})).unwrap_err();
        assert!(error.to_string().contains(&schema_limit().to_string()), "{error}");
    }

    #[test]
    fn the_help_text_must_name_the_instruction_file_flag() {
        assert!(help_has_instruction_file("  --append-system-prompt[-file] <prompt>  Add"));
        assert!(help_has_instruction_file("--append-system-prompt-file <file>"));
        assert!(!help_has_instruction_file("  --system-prompt[-file] <prompt>"));
        assert!(!help_has_instruction_file("  --append-system-prompt <prompt>"));
    }
}
