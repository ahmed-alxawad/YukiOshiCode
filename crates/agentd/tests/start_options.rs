//! The options that the user's configuration passes when the backend starts. A bad one is refused
//! before anything runs; `--version` ends the run, so these tests need no folder and no socket.

use std::process::{Command, Output};

fn run(words: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yukioshi-agentd"))
        .args(words)
        .output()
        .expect("the backend program starts")
}

fn refused(words: &[&str]) -> String {
    let output = run(words);
    assert_eq!(output.status.code(), Some(2), "{words:?} must be refused");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn a_program_is_given_per_agent_by_name_or_full_path() {
    let full = std::env::temp_dir().join("claude-cli");
    let full = full.to_str().expect("temporary folder is text");
    let set = format!("claude={full}");
    let output = run(&["--program", &set, "--program", "codex=codex", "--version"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(refused(&["--program", "claude=relative/cli", "--version"]).contains("full path"));
}

#[test]
fn a_program_needs_a_known_agent_and_a_value() {
    assert!(refused(&["--program", "claude", "--version"]).contains("agent=program"));
    assert!(refused(&["--program", "gemini=gemini", "--version"]).contains("unknown agent"));
    assert!(refused(&["--program", "claude=", "--version"]).contains("empty"));
}

#[test]
fn an_agent_may_be_given_only_once() {
    let codex_full = std::env::temp_dir().join("codex-cli").display().to_string();
    let codex_set = format!("codex={codex_full}");
    assert!(
        refused(&["--program", "codex=codex", "--program", codex_set.as_str(), "--version"])
            .contains("twice")
    );
}

#[test]
fn keep_running_is_accepted_with_the_others() {
    let output = run(&["--keep-running", "--version"]);
    assert_eq!(output.status.code(), Some(0));
}
