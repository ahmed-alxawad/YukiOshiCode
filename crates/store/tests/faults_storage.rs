//! Storage faults through the public API: a full disk, and damaged files that are left as they are.
//!
//! The full-disk test fills the temp folder until a write fails. Run it with `TMPDIR` on a small
//! tmpfs so that the disk really fills: `unshare -rm` with a mount of `tmpfs` of a few MB. With
//! a large temp folder the test fills up to 64 MB, removes the filler and skips.

use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

use serde_json::json;
use yukioshi_agent_protocol::{
    AgentKind, Event, EventBody, JobRecord, SessionMemory, Store, StoreError,
};
use yukioshi_agent_store::FileStore;

const FILL_CAP_CHUNKS: usize = 1024;

fn record(id: &str, updated: u64, last_seq: u64) -> JobRecord {
    serde_json::from_value(json!({
        "info": {
            "id": id, "client_id": null, "title": null, "agent": "claude", "model": null,
            "state": "done", "cwd": "/work", "worktree": null, "parent": null,
            "native_session_id": null, "created": 1, "updated": updated, "last_seq": last_seq,
            "turns": 0, "restarts": 0, "held_until": null, "error": null
        },
        "spec": { "prompt": "hello", "cwd": "/work" }
    }))
    .expect("record json")
}

fn event(job: &str, seq: u64) -> Event {
    Event {
        seq,
        job: job.to_owned(),
        time: 0,
        parent_tool: None,
        body: EventBody::Text { delta: "some text".to_owned() },
    }
}

/// An event too big for the room left in the log's last page, so that its write needs new space.
fn large_event(job: &str, seq: u64) -> Event {
    Event { body: EventBody::Text { delta: "x".repeat(64 * 1024) }, ..event(job, seq) }
}

fn remembered() -> SessionMemory {
    SessionMemory {
        agent: AgentKind::Claude,
        folder: "/work/a".into(),
        session: "native-1".into(),
        job: "job-a".into(),
        created: 100,
    }
}

fn seqs(events: &[Event]) -> Vec<u64> {
    events.iter().map(|event| event.seq).collect()
}

fn job_dir(root: &Path, id: &str) -> PathBuf {
    root.join("jobs").join(id)
}

/// Writes a filler file in `dir` until a write fails. `None` when the folder does not fill.
fn fill_disk(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("filler");
    let mut file = File::create(&path).expect("filler file");
    let chunk = vec![0u8; 64 * 1024];
    let full = (0..FILL_CAP_CHUNKS).any(|_| file.write_all(&chunk).is_err());
    if !full {
        drop(file);
        fs::remove_file(&path).expect("remove filler");
        return None;
    }
    // The last page of the filler may still have room for a few bytes, which a small event would
    // use. Fill that room byte by byte, so that the disk is really full.
    for _ in 0..FILL_CAP_CHUNKS * 64 {
        if file.write_all(&[0u8]).is_err() {
            break;
        }
    }
    Some(path)
}

#[test]
fn a_full_disk_refuses_new_writes_and_keeps_the_old_data() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    store.save(&record("job-a", 1, 3)).expect("save");
    for seq in 1..=3 {
        store.append(&event("job-a", seq)).expect("append");
    }
    store.save_sessions(&[remembered()]).expect("sessions");
    store.save_queue_paused(true).expect("queue");

    let Some(filler) = fill_disk(dir.path()) else {
        eprintln!("skipped: the temp folder did not fill; run with TMPDIR on a small tmpfs");
        return;
    };

    assert!(store.append(&large_event("job-a", 4)).is_err(), "an event on a full disk must fail");
    assert!(store.save(&record("job-a", 2, 4)).is_err(), "a record on a full disk must fail");
    assert!(store.save_sessions(&[]).is_err(), "sessions on a full disk must fail");
    assert!(store.save_queue_paused(false).is_err(), "queue state on a full disk must fail");

    assert_eq!(seqs(&store.events("job-a", 0, 10).expect("events")), vec![1, 2, 3]);
    assert_eq!(store.record("job-a").expect("record").expect("job").info.updated, 1);
    assert_eq!(store.sessions().expect("sessions"), vec![remembered()]);
    assert!(store.queue_paused().expect("queue"), "the failed pause change is not applied");

    fs::remove_file(&filler).expect("free the disk");
    store
        .append(&large_event("job-a", 4))
        .expect("the same event number is accepted after recovery");
    store.save(&record("job-a", 2, 4)).expect("save after recovery");
    drop(store);

    let reopened = FileStore::open(&root).expect("reopen");
    assert_eq!(seqs(&reopened.events("job-a", 0, 10).expect("events")), vec![1, 2, 3, 4]);
    assert_eq!(reopened.record("job-a").expect("record").expect("job").info.updated, 2);
}

#[test]
fn a_garbage_line_in_the_middle_of_a_log_costs_only_that_line() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", 1, 2)).expect("save");
        store.append(&event("job-a", 1)).expect("append 1");
        store.append(&event("job-a", 2)).expect("append 2");
    }
    let log = job_dir(&root, "job-a").join("events.jsonl");
    let mut damaged = fs::read(&log).expect("log");
    damaged.extend_from_slice(b"\x00\xffnot json at all\n");
    fs::write(&log, &damaged).expect("damage the middle");

    let store = FileStore::open(&root).expect("open after damage");
    store.append(&event("job-a", 4)).expect("append after the damaged line");
    assert_eq!(seqs(&store.events("job-a", 0, 10).expect("events")), vec![1, 2, 4]);

    let after = fs::read(&log).expect("log");
    assert!(after.starts_with(&damaged), "the lines before the append are not rewritten");
}

#[test]
fn damaged_state_files_are_reported_and_left_on_disk() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", 1, 1)).expect("save a");
        store.save(&record("job-b", 1, 2)).expect("save b");
        store.append(&event("job-b", 2)).expect("append");
    }
    let record_a = job_dir(&root, "job-a").join("record.json");
    let full = fs::read(&record_a).expect("record a");
    fs::write(&record_a, &full[..full.len() / 2]).expect("truncate record a");
    fs::write(root.join("queue.json"), b"paused?").expect("garbage queue");
    fs::write(root.join("sessions.json"), b"[{\"agent\":").expect("garbage sessions");
    let damaged = [
        fs::read(&record_a).expect("a"),
        fs::read(root.join("queue.json")).expect("q"),
        fs::read(root.join("sessions.json")).expect("s"),
    ];

    let store = FileStore::open(&root).expect("open");
    let (records, _) = store.load().expect("load");
    assert_eq!(records.iter().map(|r| r.info.id.clone()).collect::<Vec<_>>(), vec!["job-b"]);
    assert!(matches!(store.queue_paused(), Err(StoreError::Damaged { .. })));
    assert!(matches!(store.sessions(), Err(StoreError::Damaged { .. })));
    assert_eq!(seqs(&store.events("job-b", 0, 10).expect("events")), vec![2]);
    drop(store);

    assert_eq!(fs::read(&record_a).expect("a"), damaged[0], "record a is not rewritten");
    assert_eq!(fs::read(root.join("queue.json")).expect("q"), damaged[1]);
    assert_eq!(fs::read(root.join("sessions.json")).expect("s"), damaged[2]);
}

fn damaged_names(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut names: Vec<PathBuf> = fs::read_dir(root)
        .expect("read store folder")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
                name == format!("{prefix}.damaged")
                    || name.starts_with(&format!("{prefix}.damaged."))
            })
        })
        .collect();
    names.sort();
    names
}

#[test]
fn a_damaged_state_file_is_kept_aside_before_the_next_save() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");

    fs::write(root.join("sessions.json"), b"[{\"agent\":").expect("garbage sessions");
    store.save_sessions(&[remembered()]).expect("save after damage");
    assert_eq!(store.sessions().expect("sessions"), vec![remembered()]);
    let kept = damaged_names(&root, "sessions.json");
    assert_eq!(kept.len(), 1, "the damaged sessions file is kept aside: {kept:?}");
    assert_eq!(fs::read(&kept[0]).expect("kept"), b"[{\"agent\":");

    fs::write(root.join("sessions.json"), b"second damage").expect("garbage sessions again");
    store.save_sessions(&[]).expect("second save after damage");
    let kept = damaged_names(&root, "sessions.json");
    assert_eq!(kept.len(), 2, "an earlier kept file is not overwritten: {kept:?}");
    assert_eq!(fs::read(&kept[0]).expect("first kept"), b"[{\"agent\":");
    assert!(kept.iter().any(|path| fs::read(path).expect("kept") == b"second damage"));

    fs::write(root.join("queue.json"), b"paused?").expect("garbage queue");
    store.save_queue_paused(true).expect("queue save after damage");
    assert!(store.queue_paused().expect("queue"));
    let kept = damaged_names(&root, "queue.json");
    assert_eq!(kept.len(), 1, "the damaged queue file is kept aside: {kept:?}");
    assert_eq!(fs::read(&kept[0]).expect("kept"), b"paused?");
}

#[test]
fn the_usage_notices_sent_are_kept_across_a_reopen() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    assert!(FileStore::open(&root).expect("open").usage_notices().expect("notices").is_empty());
    let keys = vec!["Claude|5 hours||1798203600000|20".to_string()];
    FileStore::open(&root).expect("open").save_usage_notices(&keys).expect("save");
    let reopened = FileStore::open(&root).expect("reopen");
    assert_eq!(reopened.usage_notices().expect("notices"), keys);
}
