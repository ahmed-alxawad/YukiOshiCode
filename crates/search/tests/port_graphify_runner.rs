//! Tests of the Graphify command runner with made-up programs. The programs are shell scripts written into a
//! temporary folder, so these tests run on Unix only; the message and environment rules are tested everywhere.

use std::ffi::OsString;
use std::time::Duration;

use yukioshi_search::child_env::filter_environment;
use yukioshi_search::graph::graphify::{
    GraphifyConfig, exit_message, run_graphify, timeout_message,
};

fn pairs(list: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    list.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

fn names(env: &[(OsString, OsString)]) -> Vec<String> {
    env.iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect()
}

#[test]
fn exit_message_names_the_code_and_the_last_three_lines() {
    assert_eq!(exit_message(Some(3), "a\nb\nc\nd\n"), "Graphify exited with code 3: b c d");
}

#[test]
fn exit_message_handles_windows_line_ends_and_a_missing_code() {
    assert_eq!(exit_message(None, "one\r\ntwo\r\n"), "Graphify exited with code null: one two");
    assert_eq!(exit_message(Some(1), ""), "Graphify exited with code 1: ");
}

#[test]
fn timeout_message_rounds_the_limit_to_whole_seconds() {
    assert_eq!(timeout_message(Duration::from_secs(30)), "Graphify timed out after 30s.");
    assert_eq!(timeout_message(Duration::from_millis(1500)), "Graphify timed out after 2s.");
}

#[test]
fn environment_drops_yukioshi_secrets_and_hidden_names() {
    let host = pairs(&[
        ("PATH", "/usr/bin"),
        ("HTTPS_PROXY", "http://proxy.example"),
        ("YUKIOSHI_PASSWORD", "lease"),
        ("YUKIOSHI_AUTH_CONTENT", "{}"),
        ("YUKIOSHI_TERMINAL", "1"),
        ("YUKIOSHI_SHELL_HIDE_ENV", "AWS_SECRET, HTTPS_PROXY"),
        ("AWS_SECRET", "x"),
    ]);

    let env = filter_environment(&host, false);

    assert_eq!(names(&env), ["PATH", "YUKIOSHI_TERMINAL", "YUKIOSHI_SHELL_HIDE_ENV"]);
}

#[test]
fn environment_compares_names_without_case_on_windows_and_adds_pathext() {
    let host = pairs(&[("Path", "C:\\tools"), ("yukioshi_password", "lease")]);

    let env = filter_environment(&host, true);

    assert_eq!(names(&env), ["Path", "PATHEXT"]);
    assert_eq!(
        env.last().map(|(_, v)| v.to_string_lossy().into_owned()),
        Some(".COM;.EXE;.BAT;.CMD".to_string())
    );
}

#[test]
fn environment_keeps_an_existing_pathext() {
    let host = pairs(&[("PATHEXT", ".EXE")]);
    assert_eq!(filter_environment(&host, true).len(), 1);
}

#[test]
fn no_command_is_reported_without_starting_anything() {
    let config = GraphifyConfig::default();
    assert_eq!(run_graphify(&config), (false, "No Graphify command is configured.".to_string()));
}

#[test]
fn a_missing_program_is_reported_as_not_started() {
    let dir = tempfile::tempdir().expect("folder");
    let config = GraphifyConfig {
        workspace_root: dir.path().to_path_buf(),
        command: Some(dir.path().join("no-such-program").to_string_lossy().into_owned()),
        args: Some(Vec::new()),
        ..Default::default()
    };
    let (ok, message) = run_graphify(&config);
    assert!(!ok);
    assert!(message.starts_with("Graphify could not start: "), "{message}");
}

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;

    /// Writes a shell script as the made-up Graphify program and returns its config.
    fn program(body: &str, timeout: Option<Duration>) -> (tempfile::TempDir, GraphifyConfig) {
        let dir = tempfile::tempdir().expect("folder");
        let script: PathBuf = dir.path().join("fake-graphify");
        fs::write(&script, format!("#!/bin/sh\n{body}\n")).expect("script");
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("mode");
        let config = GraphifyConfig {
            workspace_root: dir.path().to_path_buf(),
            command: Some(script.to_string_lossy().into_owned()),
            args: Some(Vec::new()),
            timeout,
            ..Default::default()
        };
        (dir, config)
    }

    #[test]
    fn a_normal_run_reports_the_rebuild() {
        let (_dir, config) = program("echo working", None);
        assert_eq!(run_graphify(&config), (true, "Graphify rebuilt the graph.".to_string()));
    }

    #[test]
    fn a_failing_run_reports_its_code_and_the_end_of_its_error_output() {
        let (_dir, config) =
            program("echo a >&2; echo b >&2; echo c >&2; echo d >&2; exit 3", None);
        assert_eq!(
            run_graphify(&config),
            (false, "Graphify exited with code 3: b c d".to_string())
        );
    }

    #[test]
    fn a_run_past_its_time_limit_is_stopped_and_reported() {
        let (_dir, config) = program("exec sleep 30", Some(Duration::from_millis(1500)));
        let started = Instant::now();

        let result = run_graphify(&config);

        assert_eq!(result, (false, "Graphify timed out after 2s.".to_string()));
        assert!(started.elapsed() < Duration::from_secs(10), "the run was not stopped in time");
    }

    #[test]
    fn very_long_error_output_does_not_block_the_program() {
        // About 4 MB of error output: far more than a pipe holds, so a runner that waits before reading would hang.
        let (_dir, config) = program(
            "head -c 4000000 /dev/zero | tr '\\0' x >&2; echo >&2; echo one >&2; echo two >&2; echo three >&2; exit 1",
            Some(Duration::from_secs(20)),
        );
        let started = Instant::now();

        let result = run_graphify(&config);

        assert_eq!(result, (false, "Graphify exited with code 1: one two three".to_string()));
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}
