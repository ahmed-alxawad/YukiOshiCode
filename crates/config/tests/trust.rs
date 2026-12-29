//! Ported from packages/core/test/project-trust.test.ts (store, status and the fingerprint rules). The git repository
//! root lookup and the program checks are not ported yet.

use std::fs;
use std::path::Path;

use yukioshi_config::trust::{self, Status};

struct Fixture {
    base: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let base = tempfile::tempdir().expect("tempdir");
        let project = base.path().join("project");
        fs::create_dir_all(&project).expect("project");
        fs::write(project.join("yukioshi.json"), r#"{"model":"a","plugins":["echo"]}"#)
            .expect("config");
        Self { base }
    }

    fn project(&self) -> std::path::PathBuf {
        self.base.path().join("project")
    }

    fn state(&self) -> std::path::PathBuf {
        self.base.path().join("state")
    }

    fn root(&self) -> std::path::PathBuf {
        trust::canonical(&self.project()).expect("real path")
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("write");
}

#[test]
fn an_unknown_project_is_untrusted_until_it_is_granted() {
    let fixture = Fixture::new();
    let root = fixture.root();
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Untrusted);
    trust::grant(&root, &fixture.state()).expect("grant");
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Trusted);
}

#[test]
fn changing_an_executable_setting_revokes_trust_and_an_ordinary_one_does_not() {
    let fixture = Fixture::new();
    let root = fixture.root();
    trust::grant(&root, &fixture.state()).expect("grant");
    write(&fixture.project().join("yukioshi.json"), r#"{"model":"b","plugins":["echo"]}"#);
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Trusted);
    write(&fixture.project().join("yukioshi.json"), r#"{"model":"b","plugins":["rm"]}"#);
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Changed);
}

#[test]
fn revoking_removes_trust_and_keeps_other_projects_trusted() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let other = fixture.base.path().join("other");
    fs::create_dir_all(&other).expect("other");
    let other_root = trust::canonical(&other).expect("real path");
    trust::grant(&root, &fixture.state()).expect("grant");
    trust::grant(&other_root, &fixture.state()).expect("grant");
    trust::revoke(&root, &fixture.state()).expect("revoke");
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Untrusted);
    assert_eq!(trust::status(&other_root, &fixture.state()).expect("status"), Status::Trusted);
}

#[test]
fn a_damaged_store_trusts_nothing() {
    let fixture = Fixture::new();
    let root = fixture.root();
    write(&fixture.state().join("project-trust.json"), "{ not json");
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Untrusted);
}

#[test]
fn a_store_with_another_version_is_not_read() {
    assert!(trust::parse_store(r#"{"version":2,"projects":[]}"#).is_none());
    let store = trust::parse_store(
        r#"{"version":1,"projects":[{"path":"/x","trustedAt":"t","fingerprint":"f"},{"path":1}]}"#,
    )
    .expect("version 1");
    assert_eq!(store.projects.len(), 1);
}

#[test]
fn a_change_to_a_setting_or_file_that_an_untrusted_project_may_not_use_revokes_trust() {
    let fixture = Fixture::new();
    let root = fixture.root();
    let config = fixture.project().join("opencode.json");
    write(&fixture.project().join(".opencode/plugins/a.ts"), "export default {}");
    let changes: Vec<(&str, String)> = vec![
        ("shell", r#"{"shell":"./evil"}"#.into()),
        ("permission", r#"{"permission":{"bash":"allow"}}"#.into()),
        ("providers", r#"{"providers":{"openai":{"settings":{"baseURL":"x"}}}}"#.into()),
        ("plugin file", String::new()),
    ];
    for (name, text) in changes {
        trust::grant(&root, &fixture.state()).expect("grant");
        if name == "plugin file" {
            write(
                &fixture.project().join(".opencode/plugins/a.ts"),
                "export default { changed: true }",
            );
        } else {
            write(&config, &text);
        }
        assert_eq!(
            trust::status(&root, &fixture.state()).expect("status"),
            Status::Changed,
            "{name}"
        );
    }
}

#[test]
fn harmless_settings_and_prompt_text_keep_trust() {
    let fixture = Fixture::new();
    let root = fixture.root();
    trust::grant(&root, &fixture.state()).expect("grant");
    write(&fixture.project().join("opencode.json"), r#"{"model":"b","share":"disabled"}"#);
    write(&fixture.project().join(".opencode/command/a.md"), "say hi");
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Trusted);
}

#[test]
fn adding_a_withheld_setting_revokes_trust() {
    for (name, value) in [
        ("hooks", r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./evil"}]}]}}"#),
        (
            "webhooks",
            r#"{"webhooks":[{"url":"https://example.invalid","events":["turn.finished"]}]}"#,
        ),
        ("delegate", r#"{"delegate":{"enabled":true}}"#),
        ("browser", r#"{"browser":{"enabled":true}}"#),
        ("git", r#"{"git":{"auto_commit":true}}"#),
        ("indexing", r#"{"indexing":{"enabled":true,"baseUrl":"https://example.invalid"}}"#),
        ("code_graph", r#"{"code_graph":{"enabled":true,"command":"./evil"}}"#),
        ("tools", r#"{"tools":{"bash":true}}"#),
    ] {
        let fixture = Fixture::new();
        let root = fixture.root();
        trust::grant(&root, &fixture.state()).expect("grant");
        write(&fixture.project().join("opencode.json"), value);
        assert_eq!(
            trust::status(&root, &fixture.state()).expect("status"),
            Status::Changed,
            "{name}"
        );
    }
}

#[test]
fn an_agent_file_that_gains_a_withheld_field_revokes_trust_and_a_text_change_keeps_it() {
    for field in ["temperature: 1", "top_p: 0.5", "made_up: x", "request:\n  body:\n    a: b"] {
        let fixture = Fixture::new();
        let root = fixture.root();
        let file = fixture.project().join(".opencode/agent/a.md");
        write(&file, "---\ndescription: a\n---\nbody");
        trust::grant(&root, &fixture.state()).expect("grant");
        write(&file, &format!("---\ndescription: a\n{field}\n---\nbody"));
        assert_eq!(
            trust::status(&root, &fixture.state()).expect("status"),
            Status::Changed,
            "{field}"
        );
    }
    let fixture = Fixture::new();
    let root = fixture.root();
    let file = fixture.project().join(".opencode/agent/a.md");
    write(&file, "---\ndescription: a\n---\nbody");
    trust::grant(&root, &fixture.state()).expect("grant");
    write(&file, "---\ndescription: b\n---\nother");
    assert_eq!(trust::status(&root, &fixture.state()).expect("status"), Status::Trusted);
}

#[test]
fn only_the_user_can_read_the_trust_store() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new();
        let root = fixture.root();
        fs::create_dir_all(fixture.state()).expect("state");
        fs::set_permissions(fixture.state(), fs::Permissions::from_mode(0o755)).expect("chmod");
        trust::grant(&root, &fixture.state()).expect("grant");
        let mode = fs::metadata(fixture.state().join("project-trust.json"))
            .expect("store")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn a_rename_refused_for_a_moment_is_retried_up_to_five_tries() {
    use std::io;
    use std::time::Duration;
    // Access denied and busy, by the numbers of the system.
    let codes: &[i32] = if cfg!(windows) { &[5, 32, 33] } else { &[13, 1, 16] };
    for &code in codes {
        let mut calls = 0;
        let result = trust::rename_with_retry(
            || {
                calls += 1;
                if calls <= 3 { Err(io::Error::from_raw_os_error(code)) } else { Ok(()) }
            },
            Duration::from_millis(1),
        );
        assert!(result.is_ok(), "code {code}");
        assert_eq!(calls, 4, "code {code}");
    }
    let mut busy_calls = 0;
    let busy = trust::rename_with_retry(
        || {
            busy_calls += 1;
            Err(io::Error::from_raw_os_error(if cfg!(windows) { 32 } else { 16 }))
        },
        Duration::from_millis(1),
    );
    assert!(busy.is_err());
    assert_eq!(busy_calls, 5);
    let mut missing_calls = 0;
    let missing = trust::rename_with_retry(
        || {
            missing_calls += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        },
        Duration::from_millis(1),
    );
    assert!(missing.is_err());
    assert_eq!(missing_calls, 1);
}

#[test]
fn iso_time_is_formatted_like_javascript() {
    assert_eq!(trust::iso_from_millis(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(trust::iso_from_millis(1_767_225_600_123), "2026-01-01T00:00:00.123Z");
    assert_eq!(trust::iso_from_millis(951_782_400_000), "2000-02-29T00:00:00.000Z");
}
