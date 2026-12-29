//! Ported from packages/core/test/config/variable behaviour: `{env:}` and `{file:}` placeholders in settings text.

use std::fs;
use std::path::PathBuf;

use yukioshi_config::paths::Env;
use yukioshi_config::substitute::{self, Input, Origin, ProjectScope, substitute_env};

fn env() -> Env {
    [("YUKI_TEST_WORD", "word"), ("YUKI_TEST_QUOTE", "say \"hi\"\\")]
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect()
}

#[test]
fn a_raw_value_is_used_unless_it_breaks_the_json() {
    assert_eq!(substitute_env(r#"{"a":"{env:YUKI_TEST_WORD}"}"#, &env(), None), r#"{"a":"word"}"#);
    assert_eq!(
        substitute_env(r#"{"a":"{env:YUKI_TEST_QUOTE}"}"#, &env(), None),
        r#"{"a":"say \"hi\"\\"}"#
    );
}

#[test]
fn a_missing_variable_is_empty_and_an_empty_placeholder_is_left_alone() {
    assert_eq!(
        substitute_env(r#"{"a":"{env:YUKI_TEST_MISSING_NAME}"}"#, &env(), None),
        r#"{"a":""}"#
    );
    assert_eq!(substitute_env(r#"{"a":"{env:}"}"#, &env(), None), r#"{"a":"{env:}"}"#);
}

#[test]
fn an_untrusted_project_reads_no_variable() {
    let scope = ProjectScope { root: PathBuf::from("/made/up"), trusted: false };
    assert_eq!(
        substitute_env(r#"{"a":"{env:YUKI_TEST_WORD}"}"#, &env(), Some(&scope)),
        r#"{"a":""}"#
    );
    let trusted = ProjectScope { root: PathBuf::from("/made/up"), trusted: true };
    assert_eq!(
        substitute_env(r#"{"a":"{env:YUKI_TEST_WORD}"}"#, &env(), Some(&trusted)),
        r#"{"a":"word"}"#
    );
}

#[test]
fn a_file_placeholder_is_replaced_by_its_trimmed_text_and_a_comment_line_keeps_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let folder = fs::canonicalize(dir.path()).expect("real path");
    fs::write(folder.join("note.txt"), "  made up \"note\"\n").expect("write");
    let origin = folder.join("opencode.json");
    let text = "// {file:note.txt}\n{\"x\":\"{file:note.txt}\",\"y\":\"{file:missing.txt}\"}";
    let result = substitute::substitute(Input {
        text,
        origin: Origin::File(&origin),
        env: &env(),
        project: None,
        home: None,
    });
    assert_eq!(result, "// {file:note.txt}\n{\"x\":\"made up \\\"note\\\"\",\"y\":\"\"}");
}

#[test]
fn a_file_that_leaves_the_project_is_not_read() {
    let dir = tempfile::tempdir().expect("tempdir");
    let folder = fs::canonicalize(dir.path()).expect("real path");
    let project = folder.join("project");
    fs::create_dir_all(&project).expect("project");
    fs::write(folder.join("outside.txt"), "secret text").expect("write");
    let origin = project.join("opencode.json");
    let scope = ProjectScope { root: project.clone(), trusted: true };
    let result = substitute::substitute(Input {
        text: r#"{"x":"{file:../outside.txt}"}"#,
        origin: Origin::File(&origin),
        env: &env(),
        project: Some(&scope),
        home: None,
    });
    assert_eq!(result, r#"{"x":""}"#);
}
