//! The file store through its public API, including what a crash or a second backend leaves.

use std::{fs, path::Path};

use serde_json::json;
use yukioshi_agent_protocol::{Event, EventBody, JobRecord, Retention, Store, StoreError};
use yukioshi_agent_store::FileStore;

const DAY: u64 = 24 * 60 * 60 * 1000;

fn record(id: &str, state: &str, updated: u64, last_seq: u64) -> JobRecord {
    serde_json::from_value(json!({
        "info": {
            "id": id, "client_id": null, "title": null, "agent": "claude", "model": null,
            "state": state, "cwd": "/work", "worktree": null, "parent": null,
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

fn retention(finished_jobs: usize, finished_days: u32, log_bytes_per_job: u64) -> Retention {
    Retention { finished_jobs, finished_days, log_bytes_per_job }
}

fn job_dir(root: &Path, id: &str) -> std::path::PathBuf {
    root.join("jobs").join(id)
}

fn seqs(events: &[Event]) -> Vec<u64> {
    events.iter().map(|event| event.seq).collect()
}

fn ids(records: &[JobRecord]) -> Vec<String> {
    let mut ids: Vec<String> = records.iter().map(|record| record.info.id.clone()).collect();
    ids.sort();
    ids
}

#[test]
fn records_and_events_come_back_after_a_restart() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", "done", 100, 2)).expect("save a");
        store.save(&record("job-b", "working", 200, 0)).expect("save b");
        store.append(&event("job-a", 1)).expect("append 1");
        store.append(&event("job-a", 2)).expect("append 2");
    }

    let store = FileStore::open(&root).expect("reopen");
    let (records, highest) = store.load().expect("load");

    assert_eq!(ids(&records), vec!["job-a", "job-b"]);
    assert_eq!(highest, 2);
    assert_eq!(seqs(&store.events("job-a", 0, 10).expect("events")), vec![1, 2]);
}

#[test]
fn events_after_a_number_respect_the_limit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = FileStore::open(&dir.path().join("store")).expect("open");
    store.save(&record("job-a", "working", 1, 10)).expect("save");
    for seq in 1..=10 {
        store.append(&event("job-a", seq)).expect("append");
    }

    assert_eq!(seqs(&store.events("job-a", 4, 3).expect("events")), vec![5, 6, 7]);
    assert!(store.events("job-a", 0, 0).expect("events").is_empty());
    assert!(store.events("job-a", 10, 5).expect("events").is_empty());
}

#[test]
fn reading_or_appending_to_an_unknown_job_is_not_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = FileStore::open(&dir.path().join("store")).expect("open");

    assert!(matches!(store.events("ghost", 0, 5), Err(StoreError::NotFound(_))));
    assert!(matches!(store.append(&event("ghost", 1)), Err(StoreError::NotFound(_))));
    assert!(!dir.path().join("store/jobs/ghost").exists());
}

#[test]
fn an_event_number_must_rise_within_its_job() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = FileStore::open(&dir.path().join("store")).expect("open");
    store.save(&record("job-a", "working", 1, 0)).expect("save");
    store.append(&event("job-a", 5)).expect("append 5");

    assert!(store.append(&event("job-a", 5)).is_err());
    assert!(store.append(&event("job-a", 4)).is_err());
    store.append(&event("job-a", 6)).expect("append 6");
}

#[test]
fn ids_that_could_leave_the_folder_are_refused_everywhere() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    let bad = ["", ".", "..", "../escape", "a/b", "a\\b", "a\0b", "CON", "nul", "Job1", "a b"];
    let too_long = "x".repeat(97);

    for id in bad.iter().copied().chain(std::iter::once(too_long.as_str())) {
        let save = store.save(&record(id, "done", 1, 0));
        assert!(save.is_err(), "save accepted {id:?}");
        assert!(store.events(id, 0, 1).is_err(), "events accepted {id:?}");
        assert!(store.append(&event(id, 1)).is_err(), "append accepted {id:?}");
    }
    assert!(!dir.path().join("escape").exists());
    assert_eq!(fs::read_dir(root.join("jobs")).expect("jobs").count(), 0);
}

#[test]
fn a_second_store_on_the_same_folder_is_refused_until_the_first_is_dropped() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let first = FileStore::open(&root).expect("first");

    let refused = FileStore::open(&root).err().expect("second store must be refused");
    let message = refused.to_string();
    assert!(message.contains("in use by another backend"), "{message}");
    assert!(message.contains(&root.display().to_string()), "{message}");

    drop(first);
    FileStore::open(&root).expect("open after the first is dropped");
}

#[test]
fn a_damaged_record_does_not_stop_the_other_jobs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", "done", 1, 1)).expect("save a");
        store.save(&record("job-b", "working", 1, 2)).expect("save b");
        store.append(&event("job-b", 2)).expect("append");
    }
    fs::write(job_dir(&root, "job-a").join("record.json"), b"{\"info\": {").expect("damage");
    let other = record("job-c", "done", 1, 0);
    fs::write(job_dir(&root, "job-b").join("record.json"), serde_json::to_vec(&other).unwrap())
        .expect("wrong id");

    let store = FileStore::open(&root).expect("open");
    let (records, highest) = store.load().expect("load");

    assert!(records.is_empty(), "damaged and mismatched records are skipped");
    assert_eq!(highest, 2, "the event numbers of damaged jobs still count");
    assert_eq!(seqs(&store.events("job-b", 0, 10).expect("events")), vec![2]);
}

#[test]
fn a_log_cut_at_any_byte_keeps_its_complete_events() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", "working", 1, 3)).expect("save");
        for seq in 1..=3 {
            store.append(&event("job-a", seq)).expect("append");
        }
    }
    let log = job_dir(&root, "job-a").join("events.jsonl");
    let full = fs::read(&log).expect("log");
    let last_line_start = full[..full.len() - 1].iter().rposition(|&b| b == b'\n').unwrap() + 1;

    for cut in last_line_start..full.len() {
        fs::write(&log, &full[..cut]).expect("cut log");
        let store = FileStore::open(&root).expect("open");
        assert_eq!(seqs(&store.events("job-a", 0, 10).unwrap()), vec![1, 2], "cut at {cut}");

        store.append(&event("job-a", 3)).expect("append after the cut");
        assert_eq!(seqs(&store.events("job-a", 0, 10).unwrap()), vec![1, 2, 3], "cut at {cut}");
        drop(store);
        fs::write(&log, &full[..last_line_start]).expect("reset log");
    }
}

#[test]
fn an_interrupted_rewrite_keeps_the_old_record() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", "working", 1, 0)).expect("save");
    }
    let new_bytes = serde_json::to_vec(&record("job-a", "done", 2, 0)).unwrap();
    let job = job_dir(&root, "job-a");
    fs::write(job.join("record.json.tmp"), &new_bytes[..new_bytes.len() / 2]).expect("half");
    fs::write(job.join("events.jsonl.tmp"), b"{\"seq\":1,").expect("half log");

    let store = FileStore::open(&root).expect("open");
    let (records, _) = store.load().expect("load");

    assert_eq!(records.len(), 1);
    assert_eq!(records[0].info.state, yukioshi_agent_protocol::JobState::Working);
    assert!(!job.join("record.json.tmp").exists());
    assert!(!job.join("events.jsonl.tmp").exists());
}

#[test]
fn a_half_deleted_job_in_the_trash_is_cleared_at_start() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    FileStore::open(&root).expect("open");
    let stale = root.join("trash/job-old");
    fs::create_dir_all(&stale).expect("stale");
    fs::write(stale.join("events.jsonl"), b"{\"seq\":1").expect("stale log");

    FileStore::open(&root).expect("reopen");

    assert!(!root.join("trash").exists());
}

#[test]
fn sweep_deletes_only_the_finished_jobs_beyond_the_count_limit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = FileStore::open(&dir.path().join("store")).expect("open");
    let now = 500 * DAY;
    let base = now - DAY;
    store.save(&record("job-1", "done", base, 0)).expect("1");
    store.save(&record("job-2", "stopped", base + 100, 0)).expect("2");
    store.save(&record("job-3", "failed", base + 200, 0)).expect("3");
    store.save(&record("job-4", "working", 10, 0)).expect("4");
    store.save(&record("job-5", "done", base + 400, 0)).expect("5");

    let mut deleted = store.sweep(&retention(2, 365, u64::MAX), now).expect("sweep");

    deleted.sort();
    assert_eq!(deleted, vec!["job-1", "job-2"]);
    let (records, _) = store.load().expect("load");
    assert_eq!(ids(&records), vec!["job-3", "job-4", "job-5"]);
}

#[test]
fn sweep_deletes_finished_jobs_older_than_the_day_limit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = FileStore::open(&dir.path().join("store")).expect("open");
    store.save(&record("old", "done", 0, 0)).expect("old");
    store.save(&record("recent", "done", 9 * DAY, 0)).expect("recent");

    let deleted = store.sweep(&retention(100, 1, u64::MAX), 10 * DAY).expect("sweep");

    assert_eq!(deleted, vec!["old"]);
}

#[cfg(unix)]
#[test]
fn an_unreadable_log_of_a_finished_job_does_not_stop_the_sweep() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    store.save(&record("stuck", "done", 100, 1)).expect("stuck");
    store.append(&event("stuck", 1)).expect("append");
    store.save(&record("plain", "done", 200, 0)).expect("plain");
    let log = job_dir(&root, "stuck").join("events.jsonl");
    fs::set_permissions(&log, fs::Permissions::from_mode(0o000)).expect("make unreadable");

    let deleted = store.sweep(&retention(0, 365, u64::MAX), 10 * DAY).expect("sweep");

    assert_eq!(deleted, vec!["plain"]);
    assert!(job_dir(&root, "stuck").exists(), "a job whose log cannot be read is kept");
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).expect("restore");
}

#[test]
fn sweep_never_deletes_unfinished_or_damaged_jobs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    store.save(&record("working", "working", 0, 0)).expect("working");
    store.save(&record("held", "held", 0, 0)).expect("held");
    store.save(&record("damaged", "done", 0, 0)).expect("damaged");
    store.save(&record("idle", "idle", 0, 0)).expect("idle");
    fs::write(job_dir(&root, "damaged").join("record.json"), b"not json").expect("damage");

    let deleted = store.sweep(&retention(0, 0, u64::MAX), 1000 * DAY).expect("sweep");

    assert!(deleted.is_empty());
    assert!(job_dir(&root, "working").exists());
    assert!(job_dir(&root, "held").exists());
    assert!(job_dir(&root, "damaged").exists());
    assert!(job_dir(&root, "idle").exists());
}

#[test]
fn the_highest_number_survives_deleting_the_job_that_holds_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    {
        let store = FileStore::open(&root).expect("open");
        store.save(&record("job-a", "done", 1, 5)).expect("a");
        store.save(&record("job-b", "working", 1, 4)).expect("b");
        for seq in [1, 3, 5] {
            store.append(&event("job-a", seq)).expect("a events");
        }
        for seq in [2, 4] {
            store.append(&event("job-b", seq)).expect("b events");
        }
        let deleted = store.sweep(&retention(0, 365, u64::MAX), 2 * DAY).expect("sweep");
        assert_eq!(deleted, vec!["job-a"]);
    }

    let store = FileStore::open(&root).expect("reopen");
    let (records, highest) = store.load().expect("load");

    assert_eq!(ids(&records), vec!["job-b"]);
    assert_eq!(highest, 5, "numbers are never handed out twice");
}

#[test]
fn sweep_shortens_a_long_log_from_the_front_and_keeps_its_last_event() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    store.save(&record("job-a", "working", 1, 200)).expect("save");
    for seq in 1..=200 {
        store.append(&event("job-a", seq)).expect("append");
    }
    let log = job_dir(&root, "job-a").join("events.jsonl");
    assert!(fs::metadata(&log).unwrap().len() > 2000);

    let deleted = store.sweep(&retention(10, 30, 2000), 1).expect("sweep");

    assert!(deleted.is_empty(), "a working job is shortened, not deleted");
    assert!(fs::metadata(&log).unwrap().len() <= 2000);
    let kept = store.events("job-a", 0, 5000).expect("events");
    assert_eq!(kept.last().map(|event| event.seq), Some(200));
    let first = kept[0].seq;
    assert_eq!(seqs(&kept), (first..=200).collect::<Vec<_>>());

    store.append(&event("job-a", 201)).expect("append after shortening");
    assert_eq!(store.events("job-a", 200, 5).expect("events").len(), 1);
}

#[cfg(unix)]
#[test]
fn files_belong_to_the_user_only() {
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("store");
    let store = FileStore::open(&root).expect("open");
    store.save(&record("job-a", "working", 1, 1)).expect("save");
    store.append(&event("job-a", 1)).expect("append");

    let job = job_dir(&root, "job-a");
    assert_eq!(mode(&root), 0o700);
    assert_eq!(mode(&root.join("jobs")), 0o700);
    assert_eq!(mode(&job), 0o700);
    assert_eq!(mode(&job.join("record.json")), 0o600);
    assert_eq!(mode(&job.join("events.jsonl")), 0o600);
    assert_eq!(mode(&root.join("store.lock")), 0o600);
}
