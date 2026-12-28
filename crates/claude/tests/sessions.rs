//! Listing and resuming Claude Code sessions. Every file is made up and lives in a temporary
//! folder that stands in for `~/.claude`; the user's own folder is never read.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use yukioshi_agent_claude::ClaudeAdapter;
use yukioshi_agent_protocol::testing::{PlainSpawner, UnsandboxedSpawner};
use yukioshi_agent_protocol::*;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-claude");
const INIT_ID: &str = "REQ-INIT";

/// A temporary home: the configuration folder and the working folders below it.
struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().expect("a temporary folder") }
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join("config")
    }

    /// A working folder that exists. `name` may contain slashes.
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join("work").join(name);
        fs::create_dir_all(&path).expect("a working folder");
        path
    }

    fn adapter(&self) -> ClaudeAdapter {
        ClaudeAdapter::new(
            Arc::new(PlainSpawner),
            PathBuf::from(FAKE),
            self.dir.path().join("scratch"),
        )
        .with_config_dir(self.config())
    }
}

/// The folder name as Claude Code writes it, for ASCII paths.
fn encode(folder: &Path) -> String {
    folder
        .to_str()
        .expect("an ASCII path")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The `projects` folder of one working folder, created.
fn project_dir(config: &Path, folder: &Path) -> PathBuf {
    let dir = config.join("projects").join(encode(folder));
    fs::create_dir_all(&dir).expect("a project folder");
    dir
}

fn write_lines(path: &Path, lines: &[Value]) {
    let mut text = String::new();
    for line in lines {
        text.push_str(&line.to_string());
        text.push('\n');
    }
    fs::write(path, text).expect("a session file");
}

/// Makes a file look as if it was last changed `seconds` ago.
fn age(path: &Path, seconds: u64) {
    let when = SystemTime::now() - Duration::from_secs(seconds);
    fs::OpenOptions::new().write(true).open(path).expect("open").set_modified(when).expect("mtime");
}

fn user_text(cwd: &Path, text: &str) -> Value {
    json!({"type": "user", "cwd": cwd.display().to_string(), "message": {"role": "user", "content": text}})
}

fn summary(text: &str) -> Value {
    json!({"type": "summary", "summary": text})
}

async fn listed(adapter: &ClaudeAdapter, folder: &Path) -> Vec<SessionSummary> {
    adapter.list_sessions(folder).await.expect("the listing")
}

fn ids(sessions: &[SessionSummary]) -> Vec<&str> {
    sessions.iter().map(|session| session.id.as_str()).collect()
}

#[tokio::test]
async fn a_normal_listing_is_newest_first_with_titles() {
    let home = Home::new();
    let folder = home.folder("app");
    let project = project_dir(&home.config(), &folder);
    write_lines(
        &project.join("old.jsonl"),
        &[summary("Older work"), user_text(&folder, "Older question")],
    );
    write_lines(&project.join("mid.jsonl"), &[user_text(&folder, "Asked about the parser")]);
    write_lines(
        &project.join("new.jsonl"),
        &[
            json!({"type": "user", "cwd": folder.display().to_string(), "isMeta": true, "message": {"role": "user", "content": "meta"}}),
            json!({"type": "user", "cwd": folder.display().to_string(), "message": {"role": "user", "content": [{"type": "text", "text": "Latest question"}]}}),
        ],
    );
    age(&project.join("old.jsonl"), 3 * 3600);
    age(&project.join("mid.jsonl"), 2 * 3600);
    age(&project.join("new.jsonl"), 3600);

    let sessions = listed(&home.adapter(), &folder).await;
    assert_eq!(ids(&sessions), ["new", "mid", "old"]);
    assert_eq!(sessions[0].title.as_deref(), Some("Latest question"));
    assert_eq!(sessions[1].title.as_deref(), Some("Asked about the parser"));
    assert_eq!(sessions[2].title.as_deref(), Some("Older work"));
    assert!(sessions.iter().all(|session| session.updated.is_some()));
}

#[tokio::test]
async fn a_missing_folder_lists_nothing() {
    let home = Home::new();
    let folder = home.folder("empty");
    assert!(listed(&home.adapter(), &folder).await.is_empty());
}

#[tokio::test]
async fn a_huge_file_is_read_only_at_its_start_and_end() {
    let home = Home::new();
    let folder = home.folder("big");
    let project = project_dir(&home.config(), &folder);
    let mut text = String::new();
    text.push_str(&user_text(&folder, "First question").to_string());
    text.push('\n');
    let filler = format!(
        "{}\n",
        json!({"type": "assistant", "cwd": folder.display().to_string(), "pad": "x".repeat(1000)})
    );
    // About 3 MB: the middle holds a summary that must never be read.
    while text.len() < 1_500_000 {
        text.push_str(&filler);
    }
    text.push_str(&json!({"type": "summary", "summary": "MIDDLE MARKER"}).to_string());
    text.push('\n');
    while text.len() < 3_000_000 {
        text.push_str(&filler);
    }
    fs::write(project.join("huge.jsonl"), text).expect("a huge session");

    let sessions = listed(&home.adapter(), &folder).await;
    assert_eq!(ids(&sessions), ["huge"]);
    assert_eq!(sessions[0].title.as_deref(), Some("First question"));
}

#[tokio::test]
async fn damaged_lines_are_skipped_and_the_rest_is_kept() {
    let home = Home::new();
    let folder = home.folder("damaged");
    let project = project_dir(&home.config(), &folder);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"not json at all\n");
    bytes.extend_from_slice(b"{\"type\":\"user\",\"message\":\n");
    bytes.extend_from_slice(&[0xff, 0xfe, 0x00, b'\n']);
    bytes.extend_from_slice(b"[1, 2, 3]\n5\n");
    bytes.extend_from_slice(user_text(&folder, "Second text").to_string().as_bytes());
    bytes.extend_from_slice(b"\n{\"type\":\"user\",\"cwd\":\"");
    fs::write(project.join("damaged.jsonl"), bytes).expect("a damaged session");
    // A file with no folder in it is not listed, however well it parses.
    write_lines(
        &project.join("nofolder.jsonl"),
        &[json!({"type": "summary", "summary": "No folder"})],
    );

    let sessions = listed(&home.adapter(), &folder).await;
    assert_eq!(ids(&sessions), ["damaged"]);
    assert_eq!(sessions[0].title.as_deref(), Some("Second text"));
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_not_followed() {
    let home = Home::new();
    let folder = home.folder("linked");
    let project = project_dir(&home.config(), &folder);
    let outside = home.dir.path().join("outside.jsonl");
    write_lines(&outside, &[user_text(&folder, "Outside text")]);
    std::os::unix::fs::symlink(&outside, project.join("link.jsonl")).expect("a link");
    write_lines(&project.join("real.jsonl"), &[user_text(&folder, "Real text")]);

    let sessions = listed(&home.adapter(), &folder).await;
    assert_eq!(ids(&sessions), ["real"]);

    // A whole project folder that is a link gives nothing.
    let other = home.folder("linked-folder");
    let elsewhere = home.dir.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("a folder");
    write_lines(&elsewhere.join("s.jsonl"), &[user_text(&other, "Behind a link")]);
    std::os::unix::fs::symlink(&elsewhere, home.config().join("projects").join(encode(&other)))
        .expect("a link to a folder");
    assert!(listed(&home.adapter(), &other).await.is_empty());
}

#[tokio::test]
async fn folders_with_the_same_encoded_name_do_not_mix() {
    let home = Home::new();
    // "a-b" and "a/b" encode to the same name.
    let first = home.folder("a-b");
    let second = home.folder("a/b");
    assert_eq!(encode(&first), encode(&second));
    let project = project_dir(&home.config(), &first);
    write_lines(&project.join("one.jsonl"), &[user_text(&first, "First folder")]);
    write_lines(&project.join("two.jsonl"), &[user_text(&second, "Second folder")]);

    assert_eq!(ids(&listed(&home.adapter(), &first).await), ["one"]);
    assert_eq!(ids(&listed(&home.adapter(), &second).await), ["two"]);
}

#[tokio::test]
async fn only_the_newest_fifty_files_are_listed() {
    let home = Home::new();
    let folder = home.folder("many");
    let project = project_dir(&home.config(), &folder);
    for n in 0..55u64 {
        let path = project.join(format!("s{n:02}.jsonl"));
        write_lines(&path, &[user_text(&folder, &format!("Question {n}"))]);
        age(&path, 100 + n * 10);
    }

    let sessions = listed(&home.adapter(), &folder).await;
    assert_eq!(sessions.len(), 50);
    assert_eq!(sessions[0].id, "s00");
    assert_eq!(sessions[49].id, "s49");
}

#[tokio::test]
async fn secrets_in_a_title_are_masked_and_titles_are_short() {
    let home = Home::new();
    let folder = home.folder("secret");
    let project = project_dir(&home.config(), &folder);
    write_lines(
        &project.join("masked.jsonl"),
        &[
            summary("Deploy with sk-TESTSECRET123456 and password=hunter2"),
            user_text(&folder, "Hello"),
        ],
    );
    let long = format!("Tab\there\u{7}{}", "w".repeat(200));
    write_lines(&project.join("long.jsonl"), &[user_text(&folder, &long)]);

    let sessions = listed(&home.adapter(), &folder).await;
    let masked = sessions.iter().find(|session| session.id == "masked").expect("the session");
    let title = masked.title.as_deref().expect("a title");
    assert!(title.contains("[redacted]"));
    assert!(!title.contains("TESTSECRET123456"));
    assert!(!title.contains("hunter2"));

    let long = sessions.iter().find(|session| session.id == "long").expect("the session");
    let title = long.title.as_deref().expect("a title");
    assert!(title.chars().count() <= 80);
    assert!(title.starts_with("Tab here"));
    assert!(!title.chars().any(char::is_control));
}

/// A transcript for the fake claude: the start handshake, then wait until stdin closes.
fn handshake_transcript() -> String {
    format!(
        "> {{\"type\":\"control_request\",\"request_id\":\"{INIT_ID}\",\"request\":{{\"subtype\":\"initialize\"}}}}\n\
         < {{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"{INIT_ID}\",\"response\":{{\"models\":[]}}}}}}\n\
         !wait\n"
    )
}

fn argv_of(folder: &Path) -> Vec<String> {
    fs::read_to_string(folder.join("argv.txt"))
        .expect("the arguments the fake claude received")
        .lines()
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn a_listed_session_is_resumed_with_its_id_and_forked_only_when_it_may_be_in_use() {
    let home = Home::new();
    let folder = home.folder("resume");
    fs::write(folder.join("transcript.jsonl"), handshake_transcript()).expect("the transcript");
    let project = project_dir(&home.config(), &folder);
    let session_file = project.join("3f2a9c1e-0000-4000-8000-000000000001.jsonl");
    write_lines(&session_file, &[user_text(&folder, "Earlier question")]);
    age(&session_file, 3600);
    let id = "3f2a9c1e-0000-4000-8000-000000000001";
    let adapter = home.adapter();

    let sessions = listed(&adapter, &folder).await;
    assert_eq!(ids(&sessions), [id]);
    let spec = |resume: Option<String>| SessionSpec {
        isolation: Default::default(),
        resume_as: Default::default(),
        cwd: folder.clone(),
        model: None,
        effort: None,
        policy: Policy::default(),
        output_schema: None,
        resume,
        instructions: None,
        job_tools: None,
    };

    // Not changed for an hour: the resume is a plain resume of that id.
    let (sender, _events) = tokio::sync::mpsc::channel(256);
    let session = adapter.open(spec(Some(id.to_string())), sender).await.expect("opens");
    session.close(Duration::from_secs(5)).await.expect("closes");
    let argv = argv_of(&folder);
    assert!(argv.contains(&format!("--resume={id}")), "{argv:?}");
    assert!(!argv.contains(&"--fork-session".to_string()), "{argv:?}");

    // Changed just now: it may be running in the user's Claude Code, so the resume is a fork.
    age(&session_file, 0);
    let (sender, _events) = tokio::sync::mpsc::channel(256);
    let session = adapter.open(spec(Some(id.to_string())), sender).await.expect("opens");
    session.close(Duration::from_secs(5)).await.expect("closes");
    let argv = argv_of(&folder);
    assert!(argv.contains(&format!("--resume={id}")), "{argv:?}");
    assert!(argv.contains(&"--fork-session".to_string()), "{argv:?}");
}

#[tokio::test]
async fn a_session_changed_in_the_last_minute_is_marked_possibly_in_use() {
    let home = Home::new();
    let folder = home.folder("marked");
    let project = project_dir(&home.config(), &folder);
    write_lines(&project.join("busy.jsonl"), &[user_text(&folder, "Now")]);
    write_lines(&project.join("idle.jsonl"), &[user_text(&folder, "Before")]);
    age(&project.join("idle.jsonl"), 3600);

    let sessions = listed(&home.adapter(), &folder).await;
    let mark = |id: &str| {
        sessions.iter().find(|session| session.id == id).expect("listed").possibly_in_use
    };
    assert!(mark("busy"));
    assert!(!mark("idle"));
}

fn spec_for(folder: &Path, resume: Option<String>, resume_as: ResumeAs) -> SessionSpec {
    SessionSpec {
        isolation: Default::default(),
        cwd: folder.to_path_buf(),
        model: None,
        effort: None,
        policy: Policy::default(),
        output_schema: None,
        resume,
        resume_as,
        instructions: None,
        job_tools: None,
    }
}

#[tokio::test]
async fn resume_as_decides_when_the_session_is_forked() {
    let home = Home::new();
    let folder = home.folder("modes");
    fs::write(folder.join("transcript.jsonl"), handshake_transcript()).expect("the transcript");
    let project = project_dir(&home.config(), &folder);
    let id = "7b1e0c2a-0000-4000-8000-000000000002";
    let file = project.join(format!("{id}.jsonl"));
    write_lines(&file, &[user_text(&folder, "Question")]);
    let adapter = home.adapter();

    // (seconds since the last change, how it resumes, whether it must fork)
    let cases = [
        (3600, ResumeAs::Plain, false),
        (0, ResumeAs::Plain, true),
        (0, ResumeAs::TakeOver, false),
        (3600, ResumeAs::Fork, true),
    ];
    for (seconds, mode, fork) in cases {
        age(&file, seconds);
        let (sender, _events) = tokio::sync::mpsc::channel(256);
        let spec = spec_for(&folder, Some(id.to_string()), mode);
        let session = adapter.open(spec, sender).await.expect("opens");
        session.close(Duration::from_secs(5)).await.expect("closes");
        let argv = argv_of(&folder);
        assert!(argv.contains(&format!("--resume={id}")), "{mode:?}: {argv:?}");
        let forked = argv.contains(&"--fork-session".to_string());
        assert_eq!(forked, fork, "{mode:?} after {seconds} s: {argv:?}");
    }
}

#[tokio::test]
async fn the_service_network_is_refused_without_the_outer_sandbox() {
    let home = Home::new();
    let folder = home.folder("network");
    // Claude Code has no network limit of its own, so `service` needs the sandbox around it.
    let adapter = ClaudeAdapter::new(
        Arc::new(UnsandboxedSpawner),
        PathBuf::from(FAKE),
        home.dir.path().join("scratch"),
    )
    .with_config_dir(home.config());
    let (sender, _events) = tokio::sync::mpsc::channel(256);
    let error = adapter
        .open(spec_for(&folder, None, ResumeAs::Plain), sender)
        .await
        .err()
        .expect("the session is refused");
    assert!(
        matches!(error, AgentError::Unsupported(text) if text.contains("sandbox")),
        "{error:?}"
    );
    // Nothing was started: the fake claude writes its arguments when it runs.
    assert!(!folder.join("argv.txt").exists());

    // With the sandbox around the program, the same policy opens.
    let sandboxed = ClaudeAdapter::new(
        Arc::new(PlainSpawner),
        PathBuf::from(FAKE),
        home.dir.path().join("scratch"),
    )
    .with_config_dir(home.config());
    fs::write(folder.join("transcript.jsonl"), handshake_transcript()).expect("the transcript");
    let (sender, _events) = tokio::sync::mpsc::channel(256);
    let session = sandboxed
        .open(spec_for(&folder, None, ResumeAs::Plain), sender)
        .await
        .expect("opens with the sandbox");
    session.close(Duration::from_secs(5)).await.expect("closes");
}
