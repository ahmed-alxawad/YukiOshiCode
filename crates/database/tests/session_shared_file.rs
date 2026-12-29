//! The TypeScript program and this crate use one database file at the same time. Both sides rename their own session
//! and list the directory in a loop for the same time, on one WAL file. Neither may fail, the file must pass
//! `integrity_check` afterwards, and each side's last write must be the value that is stored.
//!
//! The TypeScript side runs under bun, which must start through the wrapper that gives an empty home. The test
//! therefore needs the path of that wrapper in `YUKIOSHI_GEN_SH`, and it is ignored unless run on purpose:
//!   YUKIOSHI_GEN_SH=/path/to/gen.sh cargo test -p yukioshi-database --test session_shared_file -- --ignored

mod session_common;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yukioshi_database::session::{
    self, NewSession, Scope, SessionQuery, create_session, rename_session,
};
use yukioshi_database::{Database, Layout};

const RUN_MILLIS: u64 = 4_000;
const TS_SESSION: &str = "ses_shared_ts";
const RS_SESSION: &str = "ses_shared_rs";
const DIRECTORY: &str = "/shared/project";

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis() as i64
}

fn new_session(id: &str) -> NewSession {
    NewSession {
        id: id.to_owned(),
        project_id: "global".to_owned(),
        workspace_id: None,
        parent_id: None,
        slug: id.to_owned(),
        directory: DIRECTORY.to_owned(),
        path: None,
        title: Some("start".to_owned()),
        agent: None,
        model: None,
        metadata: None,
        permission: None,
        version: "shared".to_owned(),
        time: now_millis(),
    }
}

fn wrapper() -> Option<PathBuf> {
    std::env::var_os("YUKIOSHI_GEN_SH").map(PathBuf::from)
}

#[test]
#[ignore = "runs bun through the wrapper; set YUKIOSHI_GEN_SH and run with --ignored"]
fn typescript_and_rust_share_one_database_file() {
    let gen_sh = wrapper().expect("YUKIOSHI_GEN_SH names the wrapper");
    let root = tempfile::tempdir().expect("folder");
    let data = root.path().join("data");
    let state = root.path().join("state");
    std::fs::create_dir_all(&data).expect("data");
    std::fs::create_dir_all(&state).expect("state");
    let file = root.path().join("shared.db");
    let mut database = Database::open(&file, &Layout::new(&data, &state)).expect("open");
    database
        .connection()
        .execute(
            "INSERT INTO project (id, worktree, sandboxes, time_created, time_updated) VALUES ('global', ?1, '[]', 1, 1)",
            [DIRECTORY],
        )
        .expect("project");
    create_session(database.connection_mut(), &new_session(TS_SESSION)).expect("ts session");
    create_session(database.connection_mut(), &new_session(RS_SESSION)).expect("rs session");

    let script = PathBuf::from("crates/database/tests/golden/session/shared.ts");
    let wt_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let child = Command::new("bash")
        .arg(&gen_sh)
        .arg(&script)
        .args([file.to_string_lossy().as_ref(), &RUN_MILLIS.to_string(), TS_SESSION])
        .current_dir(&wt_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start bun through the wrapper");

    let deadline = Instant::now() + Duration::from_millis(RUN_MILLIS);
    let (mut renamed, mut listed, mut last_title) = (0_u64, 0_usize, String::new());
    while Instant::now() < deadline {
        last_title = format!("rs title {renamed}");
        rename_session(database.connection(), RS_SESSION, &last_title, now_millis())
            .expect("rust rename under shared use");
        renamed += 1;
        if renamed % 5 == 0 {
            let query =
                SessionQuery { scope: Scope::Directory(DIRECTORY), ..SessionQuery::default() };
            listed += session::list_sessions(database.connection(), &query)
                .expect("rust list under shared use")
                .len();
        }
    }
    let output = child.wait_with_output().expect("bun finishes");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "bun failed: {stderr}");
    let line =
        String::from_utf8_lossy(&output.stdout).lines().last().unwrap_or_default().to_owned();
    let ts: Value = serde_json::from_str(&line)
        .unwrap_or_else(|error| panic!("bun printed no summary ({error}): {line}"));

    assert!(ts["renamed"].as_u64().unwrap_or(0) > 0, "bun renamed sessions while Rust worked");
    assert!(renamed > 0 && listed > 0);
    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("check");
    assert_eq!(integrity, "ok");
    let stored_ts: String = database
        .connection()
        .query_row("SELECT title FROM session_v2 WHERE id = ?1", [TS_SESSION], |row| row.get(0))
        .expect("ts title");
    assert_eq!(
        Some(stored_ts.as_str()),
        ts["title"].as_str(),
        "the last TypeScript title is the stored one"
    );
    let stored_rs: String = database
        .connection()
        .query_row("SELECT title FROM session_v2 WHERE id = ?1", [RS_SESSION], |row| row.get(0))
        .expect("rs title");
    assert_eq!(stored_rs, last_title);
    eprintln!(
        "shared file: bun renamed {} and listed {} times; Rust renamed {renamed} and listed {listed} times",
        ts["renamed"], ts["listed"]
    );
}
