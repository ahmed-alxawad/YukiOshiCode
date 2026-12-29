//! A process killed in the middle of a migration or of a write. The parent test starts this same test binary as a
//! child (the `child_*` tests below run only when the child environment variable is set), waits until the child is
//! inside the work, kills it with the platform's hard kill, and then opens the file again. The next open must
//! succeed, the file must pass `integrity_check`, and no write may be half done.

mod session_common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde_json::Value;
use yukioshi_database::{Database, Layout, migrate};

const CHILD_ENV: &str = "YUKIOSHI_CRASH_CHILD";
const DIR_ENV: &str = "YUKIOSHI_CRASH_DIR";

/// The child's work runs only when the parent set the environment variable, so a normal test run skips it.
fn child_mode(name: &str) -> Option<PathBuf> {
    let mode = std::env::var(CHILD_ENV).ok()?;
    (mode == name).then(|| PathBuf::from(std::env::var(DIR_ENV).expect("child folder")))
}

fn layout(folder: &Path) -> Layout {
    Layout::new(folder.join("data"), folder.join("state"))
}

/// Starts this test binary again, running one `child_*` test, and returns the process.
fn spawn_child(mode: &str, folder: &Path) -> Child {
    let exe = std::env::current_exe().expect("test binary");
    Command::new(exe)
        .args(["--exact", &format!("child_{mode}"), "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, mode)
        .env(DIR_ENV, folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start child")
}

/// Waits until `ready` exists, so the kill lands inside the work and not before it.
fn wait_for(ready: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "child never reached its work");
        thread::sleep(Duration::from_millis(5));
    }
}

fn integrity(conn: &Connection) -> String {
    conn.query_row("PRAGMA integrity_check", [], |row| row.get(0)).expect("integrity check")
}

/// How many migrations the file records, read without migrating it. A missing table counts as none.
fn recorded_steps(file: &Path) -> usize {
    let Ok(conn) = Connection::open(file) else { return 0 };
    conn.query_row("SELECT COUNT(*) FROM migration", [], |row| row.get::<_, i64>(0))
        .map_or(0, |count| count as usize)
}

/// The migrations recorded so far must be a prefix of the catalogue: a step is either fully recorded or not at all.
fn assert_migrations_are_a_prefix(conn: &Connection) {
    let mut applied: Vec<String> = conn
        .prepare("SELECT id FROM migration")
        .expect("migration table")
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("ids");
    applied.sort();
    let known: Vec<String> = migrate::step_ids().map(str::to_owned).collect();
    assert!(applied.len() <= known.len());
    assert_eq!(
        applied,
        known[..applied.len()],
        "recorded migrations are a prefix of the catalogue"
    );
}

#[test]
fn a_process_killed_during_migration_leaves_a_file_the_next_open_finishes() {
    let mut stopped_half_way = 0;
    for round in 0..12 {
        let root = tempfile::tempdir().expect("folder");
        let file = root.path().join("yukioshi.db");
        let step: Value = serde_json::from_str(
            &fs::read_to_string(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/step-10.json"),
            )
            .expect("step golden"),
        )
        .expect("step JSON");
        let conn = Connection::open(&file).expect("create");
        conn.execute_batch("PRAGMA foreign_keys = OFF").expect("fk");
        for statement in step["input"]["sql"].as_array().expect("sql") {
            conn.execute_batch(statement.as_str().expect("statement")).expect("statement runs");
        }
        drop(conn);
        let mut child = spawn_child("migrate", root.path());
        thread::sleep(Duration::from_millis(3 + (round * 7) % 40));
        let _ = child.try_wait().expect("poll");
        let _ = child.kill();
        let _ = child.wait();
        if recorded_steps(&file) < migrate::step_ids().count() {
            stopped_half_way += 1;
        }
        // The next open must finish the work the child left, whatever step it stopped at.
        let database = Database::open(&file, &layout(root.path())).expect("next open succeeds");
        assert_eq!(integrity(database.connection()), "ok");
        assert_migrations_are_a_prefix(database.connection());
        let count: i64 = database
            .connection()
            .query_row("SELECT COUNT(*) FROM migration", [], |row| row.get(0))
            .expect("count");
        assert_eq!(
            count as usize,
            migrate::step_ids().count(),
            "every step is recorded after the next open"
        );
    }
    assert!(
        stopped_half_way > 0,
        "at least one kill left the migration half done, so the next open had work to finish"
    );
}

#[test]
fn a_process_killed_during_a_write_leaves_no_part_of_the_transaction() {
    let root = tempfile::tempdir().expect("folder");
    let file = root.path().join("yukioshi.db");
    let database = Database::open(&file, &layout(root.path())).expect("open");
    database
        .connection()
        .execute(
            "INSERT INTO project (id, worktree, sandboxes, time_created, time_updated) \
             VALUES ('prj_crash', '/crash/project', '[]', 1, 1)",
            [],
        )
        .expect("project");
    database
        .connection()
        .execute(
            "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) \
             VALUES ('ses_crash', 'prj_crash', 'crash', '/crash/project', 'v', 1, 1)",
            [],
        )
        .expect("session");
    drop(database);

    let ready = root.path().join("ready");
    let mut child = spawn_child("write", root.path());
    wait_for(&ready);
    child.kill().expect("kill");
    child.wait().expect("reap");

    let database = Database::open(&file, &layout(root.path())).expect("next open succeeds");
    assert_eq!(integrity(database.connection()), "ok");
    let messages: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM session_message WHERE session_id = 'ses_crash'",
            [],
            |row| row.get(0),
        )
        .expect("count messages");
    let parts: i64 = database
        .connection()
        .query_row("SELECT COUNT(*) FROM session_part WHERE session_id = 'ses_crash'", [], |row| {
            row.get(0)
        })
        .expect("count parts");
    assert_eq!((messages, parts), (0, 0), "the killed transaction left no rows behind");
}

#[test]
fn child_migrate() {
    let Some(folder) = child_mode("migrate") else { return };
    // Opens the step-10 database, which still has about seventy steps to run, and the parent kills it meanwhile.
    let file = folder.join("yukioshi.db");
    let _ = Database::open(&file, &layout(&folder));
}

#[test]
fn child_write() {
    let Some(folder) = child_mode("write") else { return };
    let file = folder.join("yukioshi.db");
    let mut database = Database::open(&file, &layout(&folder)).expect("child open");
    let tx = database.connection_mut().transaction().expect("begin");
    for ordinal in 0..5000 {
        tx.execute(
            "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
             VALUES (?1, 'ses_crash', 'user', ?2, 1, 1, '{}')",
            (format!("msg_crash_{ordinal:06}"), ordinal),
        )
        .expect("message");
        if ordinal == 50 {
            fs::write(folder.join("ready"), b"ready").expect("ready file");
        }
    }
    // Never committed: the parent kills the process while this transaction is open.
    thread::sleep(Duration::from_secs(60));
    tx.commit().expect("commit");
}
