//! Behaviour tests for the database file: rights, PRAGMAs, refusals, rollback, the lock and the kv table. Every test
//! works in its own temporary folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::json;
use yukioshi_database::migrate::{self, Body, Step};
use yukioshi_database::{Database, DatabaseError, Layout, kv, lock};

struct Folders {
    _root: tempfile::TempDir,
    data: PathBuf,
    state: PathBuf,
    database: PathBuf,
}

fn folders() -> Folders {
    let root = tempfile::tempdir().expect("temp folder");
    let data = root.path().join("data");
    let state = root.path().join("state");
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(&state).expect("state");
    let database = root.path().join("yukioshi.db");
    Folders { _root: root, data, state, database }
}

fn layout(folders: &Folders) -> Layout {
    Layout::new(&folders.data, &folders.state)
}

fn open_fresh(folders: &Folders) -> Database {
    Database::open(&folders.database, &layout(folders)).expect("open")
}

fn file_bytes(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read database file")
}

fn migration_count(conn: &Connection, id: &str) -> i64 {
    conn.query_row("SELECT count(*) FROM migration WHERE id = ?1", [id], |row| row.get(0))
        .expect("count")
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn new_database_and_sidecars_are_owner_only() {
    let folders = folders();
    let database = open_fresh(&folders);
    assert_eq!(mode(&folders.database), 0o600);
    for suffix in ["-wal", "-shm"] {
        assert_eq!(
            mode(&PathBuf::from(format!("{}{suffix}", folders.database.display()))),
            0o600,
            "{suffix}"
        );
    }
    drop(database);
}

#[cfg(unix)]
#[test]
fn existing_database_and_sidecars_are_tightened() {
    let folders = folders();
    for suffix in ["", "-wal", "-shm"] {
        let path = PathBuf::from(format!("{}{suffix}", folders.database.display()));
        fs::write(&path, b"").expect("create");
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            .expect("chmod");
    }
    drop(open_fresh(&folders));
    assert_eq!(mode(&folders.database), 0o600);
}

#[test]
fn pragmas_match_the_typescript_database() {
    let folders = folders();
    let database = open_fresh(&folders);
    let conn = database.connection();
    let journal: String =
        conn.query_row("PRAGMA journal_mode", [], |row| row.get(0)).expect("journal");
    let synchronous: i64 =
        conn.query_row("PRAGMA synchronous", [], |row| row.get(0)).expect("synchronous");
    let cache: i64 = conn.query_row("PRAGMA cache_size", [], |row| row.get(0)).expect("cache");
    let foreign_keys: i64 =
        conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0)).expect("foreign keys");
    let busy: i64 =
        conn.query_row("PRAGMA busy_timeout", [], |row| row.get(0)).expect("busy timeout");
    assert_eq!(journal, "wal");
    assert_eq!(synchronous, 1, "NORMAL");
    assert_eq!(cache, -64000);
    assert_eq!(foreign_keys, 1);
    assert_eq!(busy, 5000);
}

#[test]
fn reopening_an_up_to_date_database_changes_nothing() {
    let folders = folders();
    drop(open_fresh(&folders));
    let before = file_bytes(&folders.database);
    drop(open_fresh(&folders));
    assert_eq!(file_bytes(&folders.database), before);
}

#[test]
fn unknown_migration_ids_are_refused_and_the_file_is_unchanged() {
    let folders = folders();
    drop(open_fresh(&folders));
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute("INSERT INTO migration (id, time_completed) VALUES ('20991231000000_made_up_future', 1)", [])
            .expect("insert");
    }
    let before = file_bytes(&folders.database);
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(
        matches!(&error, DatabaseError::UnknownMigrations(ids) if ids == &["20991231000000_made_up_future"])
    );
    assert_eq!(file_bytes(&folders.database), before);
}

#[test]
fn a_non_empty_database_without_a_session_table_is_refused_unchanged() {
    let folders = folders();
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute_batch(
            "CREATE TABLE unrelated (id TEXT PRIMARY KEY); INSERT INTO unrelated VALUES ('x');",
        )
        .expect("setup");
    }
    let before = file_bytes(&folders.database);
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(matches!(error, DatabaseError::NotEmpty));
    assert_eq!(file_bytes(&folders.database), before);
}

#[test]
fn underscore_tables_of_an_embedder_are_left_alone() {
    let folders = folders();
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute_batch("CREATE TABLE _embedder_state (id TEXT PRIMARY KEY);").expect("setup");
    }
    let database = open_fresh(&folders);
    let count: i64 = database
        .connection()
        .query_row("SELECT count(*) FROM sqlite_master WHERE name = '_embedder_state'", [], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(count, 1);
}

#[test]
fn legacy_credentials_file_stops_a_fresh_database_and_leaves_it_empty() {
    let folders = folders();
    fs::write(folders.data.join("auth.json"), br#"{"openai":{"type":"api","key":"made-up"}}"#)
        .expect("auth");
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(matches!(error, DatabaseError::LegacyCredentials(_)));
    let conn = Connection::open(&folders.database).expect("open");
    let tables: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |row| row.get(0))
        .expect("tables");
    assert_eq!(tables, 0);
}

#[test]
fn legacy_credentials_file_stops_a_pending_step_and_nothing_is_recorded() {
    let folders = folders();
    drop(open_fresh(&folders));
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute(
            "DELETE FROM migration WHERE id = '20260805200742_import_legacy_credentials'",
            [],
        )
        .expect("forget");
    }
    fs::write(folders.data.join("auth.json"), b"{}").expect("auth");
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(matches!(error, DatabaseError::LegacyCredentials(_)));
    let conn = Connection::open(&folders.database).expect("open");
    assert_eq!(migration_count(&conn, "20260805200742_import_legacy_credentials"), 0);
}

#[test]
fn a_failing_step_rolls_back_its_statements_and_its_record() {
    let folders = folders();
    drop(open_fresh(&folders));
    let mut conn = Connection::open(&folders.database).expect("open");
    let broken = Step {
        id: "20991231000001_made_up_broken",
        foreign_keys: true,
        body: Body::Sql("CREATE TABLE half_done (id TEXT); CREATE TABLE half_done (id TEXT);"),
    };
    let error =
        migrate::apply_only(&mut conn, &layout(&folders), &[broken]).expect_err("step fails");
    assert!(matches!(error, DatabaseError::Sqlite(_)));
    let tables: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'half_done'", [], |row| {
            row.get(0)
        })
        .expect("tables");
    assert_eq!(tables, 0, "the first statement is rolled back too");
    assert_eq!(migration_count(&conn, "20991231000001_made_up_broken"), 0);
}

#[test]
fn a_failing_rust_step_rolls_back_too() {
    fn fails(tx: &rusqlite::Transaction<'_>, _layout: &Layout) -> Result<(), DatabaseError> {
        tx.execute_batch("CREATE TABLE rust_half (id TEXT);")?;
        Err(DatabaseError::NotEmpty)
    }
    let folders = folders();
    drop(open_fresh(&folders));
    let mut conn = Connection::open(&folders.database).expect("open");
    let step =
        Step { id: "20991231000002_made_up_rust", foreign_keys: true, body: Body::Rust(fails) };
    assert!(migrate::apply_only(&mut conn, &layout(&folders), &[step]).is_err());
    let tables: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'rust_half'", [], |row| {
            row.get(0)
        })
        .expect("tables");
    assert_eq!(tables, 0);
}

#[test]
fn a_held_lock_in_the_typescript_format_is_waited_for_and_then_taken() {
    let folders = folders();
    let key = format!("db-migrate:{}", folders.database.display());
    let lock_dir = folders.state.join("locks").join(lock::lock_file_name(&key));
    fs::create_dir_all(&lock_dir).expect("lock dir");
    fs::write(lock_dir.join("heartbeat"), b"").expect("heartbeat");
    let meta = json!({ "token": "made-up", "pid": std::process::id(), "hostname": "made-up-host", "createdAt": "2026-01-01T00:00:00.000Z" });
    fs::write(lock_dir.join("meta.json"), serde_json::to_string_pretty(&meta).expect("json"))
        .expect("meta");
    let mut short = layout(&folders);
    short.lock_timeout = Duration::from_millis(400);
    let error = Database::open(&folders.database, &short).expect_err("waits out the lock");
    assert!(matches!(error, DatabaseError::LockTimeout(_)));
    fs::remove_dir_all(&lock_dir).expect("release");
    drop(Database::open(&folders.database, &short).expect("open after release"));
    assert!(!lock_dir.exists(), "the lock is released after migration");
}

#[test]
fn lock_names_are_the_sha1_of_the_key() {
    assert_eq!(lock::lock_file_name("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d.lock");
}

// Linux answers for a process that is gone by looking in /proc, so the test needs that system.
#[cfg(target_os = "linux")]
#[test]
fn a_lock_whose_owner_process_is_gone_is_taken_at_once() {
    let folders = folders();
    let key = format!("db-migrate:{}", folders.database.display());
    let lock_dir = folders.state.join("locks").join(lock::lock_file_name(&key));
    fs::create_dir_all(&lock_dir).expect("lock dir");
    fs::write(lock_dir.join("heartbeat"), b"").expect("heartbeat");
    let host =
        fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_owned();
    // No process has this id, so the owner is gone although the heartbeat is brand new.
    let meta = json!({ "token": "made-up", "pid": 2_000_000_000_u32, "hostname": host, "createdAt": "2026-01-01T00:00:00.000Z" });
    fs::write(lock_dir.join("meta.json"), serde_json::to_string(&meta).expect("json"))
        .expect("meta");
    let mut short = layout(&folders);
    short.lock_timeout = Duration::from_millis(400);
    drop(Database::open(&folders.database, &short).expect("a dead owner's lock is taken"));
    assert!(!lock_dir.exists());
}

#[test]
fn concurrent_first_starts_migrate_once() {
    let folders = folders();
    let barrier = Arc::new(Barrier::new(6));
    let layout = Arc::new(layout(&folders));
    let database = folders.database.clone();
    let workers: Vec<_> = (0..6)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let layout = Arc::clone(&layout);
            let database = database.clone();
            thread::spawn(move || {
                barrier.wait();
                Database::open(&database, &layout).map(drop)
            })
        })
        .collect();
    for worker in workers {
        worker.join().expect("thread").expect("open");
    }
    let conn = Connection::open(&database).expect("open");
    let recorded: i64 =
        conn.query_row("SELECT count(*) FROM migration", [], |row| row.get(0)).expect("count");
    assert_eq!(recorded as usize, migrate::step_ids().count());
}

#[test]
fn a_writer_holding_the_file_delays_the_open() {
    let folders = folders();
    drop(open_fresh(&folders));
    let path = folders.database.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let holder = thread::spawn(move || {
        let mut conn = Connection::open(&path).expect("open");
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
            .expect("begin");
        started_tx.send(()).expect("signal");
        thread::sleep(Duration::from_millis(800));
        tx.commit().expect("commit");
    });
    started_rx.recv().expect("holder started");
    let database = Database::open(&folders.database, &layout(&folders));
    holder.join().expect("holder");
    assert!(database.is_ok(), "the open waits for the writer instead of failing");
}

#[test]
fn an_in_memory_database_is_migrated_without_files() {
    let folders = folders();
    let database = Database::open_in_memory(&layout(&folders)).expect("in memory");
    let count: i64 = database
        .connection()
        .query_row("SELECT count(*) FROM migration", [], |row| row.get(0))
        .expect("count");
    assert_eq!(count as usize, migrate::step_ids().count());
    assert!(fs::read_dir(&folders.data).expect("data").next().is_none());
}

#[test]
fn a_relative_path_is_taken_from_the_data_folder() {
    let folders = folders();
    drop(Database::open(Path::new("relative.db"), &layout(&folders)).expect("open"));
    assert!(folders.data.join("relative.db").exists());
}

#[test]
fn kv_round_trips_and_skips_invalid_json() {
    let folders = folders();
    let database = open_fresh(&folders);
    let conn = database.connection();
    kv::set(conn, "app:a", &json!({ "n": 1 })).expect("set");
    kv::set(conn, "app:a", &json!([1, 2])).expect("overwrite");
    assert_eq!(kv::get(conn, "app:a").expect("get"), Some(json!([1, 2])));
    conn.execute("INSERT INTO kv (key, value, time_created, time_updated) VALUES ('app:bad', 'not json', 1, 1)", [])
        .expect("insert invalid");
    assert_eq!(kv::get(conn, "app:bad").expect("get"), None);
    kv::remove(conn, "app:a").expect("remove");
    assert_eq!(kv::get(conn, "app:a").expect("get"), None);
}

#[test]
fn kv_scan_pages_by_prefix_in_key_order() {
    let folders = folders();
    let database = open_fresh(&folders);
    let conn = database.connection();
    for key in ["app:1", "app:2", "app:3", "apq:1", "zzz"] {
        kv::set(conn, key, &json!(key)).expect("set");
    }
    let first = kv::scan(conn, "app:", None, Some(2)).expect("first page");
    assert_eq!(
        first.entries.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
        ["app:1", "app:2"]
    );
    let second = kv::scan(conn, "app:", first.next.as_deref(), Some(2)).expect("second page");
    assert_eq!(second.entries.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["app:3"]);
    assert_eq!(second.next, None);
    assert_eq!(kv::scan(conn, "", None, None).expect("all").entries.len(), 5);
}

#[test]
fn prefix_end_steps_the_last_character() {
    assert_eq!(kv::prefix_end("app:").as_deref(), Some("app;"));
    assert_eq!(kv::prefix_end("a\u{10ffff}"), Some("b".to_owned()));
    assert_eq!(kv::prefix_end("\u{10ffff}"), None);
    assert_eq!(kv::prefix_end(""), None);
}

#[test]
fn a_legacy_journal_with_an_unknown_timestamp_is_refused_before_writing() {
    let folders = folders();
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY);
             CREATE TABLE __drizzle_migrations (id INTEGER PRIMARY KEY, hash TEXT NOT NULL, created_at NUMERIC);
             INSERT INTO __drizzle_migrations (hash, created_at) VALUES ('h', 1234567890000);",
        )
        .expect("setup");
    }
    let before = file_bytes(&folders.database);
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(matches!(error, DatabaseError::UnknownJournalEntry(1_234_567_890_000)));
    assert_eq!(file_bytes(&folders.database), before);
}

#[test]
fn a_legacy_journal_with_an_unknown_name_is_refused_before_writing() {
    let folders = folders();
    {
        let conn = Connection::open(&folders.database).expect("open");
        conn.execute_batch(
            "CREATE TABLE session (id TEXT PRIMARY KEY);
             CREATE TABLE __drizzle_migrations (id INTEGER PRIMARY KEY, hash TEXT NOT NULL, created_at NUMERIC, name TEXT);
             INSERT INTO __drizzle_migrations (hash, created_at, name) VALUES ('h', 1, 'made_up_name');",
        )
        .expect("setup");
    }
    let before = file_bytes(&folders.database);
    let error = Database::open(&folders.database, &layout(&folders)).expect_err("refused");
    assert!(matches!(error, DatabaseError::UnknownMigrations(_)));
    assert_eq!(file_bytes(&folders.database), before);
}

#[test]
fn a_lock_folder_that_cannot_be_created_is_an_error() {
    let folders = folders();
    fs::write(folders.state.join("locks"), b"not a folder").expect("blocker");
    assert!(Database::open(&folders.database, &layout(&folders)).is_err());
}
