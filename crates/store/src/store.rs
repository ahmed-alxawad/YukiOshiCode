//! The file store: one folder per job, with a record and an event log.
//!
//! Layout inside the store folder:
//! - `store.lock`: held by the open store, never deleted
//! - `last_seq`: the highest event number ever written, kept for sweeps that delete jobs
//! - `usage-notices.json`: the usage notices already sent, so that a restart sends none again
//! - `jobs/<id>/record.json` and `jobs/<id>/events.jsonl`
//! - `trash/`: deleted jobs on their way out, emptied at every start

use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use tracing::warn;
use yukioshi_agent_protocol::{
    Event, JobCost, JobId, JobRecord, Millis, PageQuery, Retention, SessionMemory, Store,
    StoreError, SweepMark,
};

use crate::{atomic, ids, log, sys};

const JOBS_DIR: &str = "jobs";
const TRASH_DIR: &str = "trash";
const LOCK_FILE: &str = "store.lock";
const SEQ_FILE: &str = "last_seq";
const SESSIONS_FILE: &str = "sessions.json";
const QUEUE_FILE: &str = "queue.json";
const SWEEP_FILE: &str = "sweep.json";
/// The usage notices already sent, so that a restart sends none of them again.
const NOTICES_FILE: &str = "usage-notices.json";
const COSTS_FILE: &str = "usage-costs.json";
/// The most sessions kept in the file, the same as the engine's `memory::MAX_SESSIONS`.
const SESSIONS_LIMIT: usize = 2000;
const RECORD_FILE: &str = "record.json";
const LOG_FILE: &str = "events.jsonl";
const DAY_MS: Millis = 24 * 60 * 60 * 1000;
/// Most events one call returns, so that a read cannot fill memory.
const MAX_EVENTS_PER_READ: usize = 5_000;
/// New events are synced in groups: when the oldest has waited this long, or this many are waiting.
/// One sync per event would make a busy job wait on the disk for every line it writes. A thread
/// syncs the group in time when no further event comes, so a quiet store loses nothing either.
const SYNC_EVERY: Duration = Duration::from_millis(200);
const SYNC_BATCH: usize = 64;

pub struct FileStore {
    root: PathBuf,
    /// Keeps the lock on the folder. Closing the file releases it.
    _lock: File,
    shared: Arc<Shared>,
    syncer: Option<JoinHandle<()>>,
    /// The size at which a log is shortened while its job writes it.
    live_log_limit: u64,
}

/// State that the sync thread shares with the store.
struct Shared {
    inner: Mutex<Inner>,
    /// Wakes the sync thread: a first pending event, or the store closing.
    changed: Condvar,
    /// Wakes whoever waits for the pending events to reach the disk.
    synced: Condvar,
}

#[derive(Default)]
struct Inner {
    watermark: u64,
    /// Last event number of each job's log. Filled on first append, then kept up to date.
    last_seq: HashMap<JobId, u64>,
    /// When each job was created, which never changes. Filled by `page`, so that a page reads only
    /// the records it may hold and not every stored one.
    created: HashMap<JobId, Millis>,
    /// Logs with appended events that are not synced yet.
    unsynced: BTreeSet<PathBuf>,
    unsynced_events: usize,
    oldest_unsynced: Option<Instant>,
    closing: bool,
}

/// A job folder found on disk, with its record when that could be read.
struct Found {
    id: JobId,
    dir: PathBuf,
    record: Result<JobRecord, io::Error>,
}

/// Restricts each job folder and removes its interrupted-write leftovers. A folder that cannot
/// be restricted (for example one owned by another user) is skipped with a warning, so that it
/// does not stop the other jobs from opening.
fn tidy_job_folders(
    folders: &[Found],
    restrict: impl Fn(&Path) -> io::Result<()>,
) -> io::Result<()> {
    for found in folders {
        if let Err(err) = restrict(&found.dir) {
            warn!(job = %found.id, error = %err, "skipped a job folder that could not be restricted");
            continue;
        }
        remove_temp(&atomic::temp_path(&found.dir.join(RECORD_FILE)));
        remove_temp(&atomic::temp_path(&found.dir.join(LOG_FILE)));
    }
    Ok(())
}

impl FileStore {
    /// Opens the store in `root`, creating it when missing. Fails with a clear message while
    /// another backend has the same folder open.
    pub fn open(root: &Path) -> Result<Self, StoreError> {
        create_root(root)?;
        let lock = lock_folder(root)?;
        let jobs = root.join(JOBS_DIR);
        sys::create_private_dir(&jobs)?;
        sys::restrict_dir(&jobs)?;
        // Deleted jobs may still sit in the trash, so their numbers count before it is emptied.
        let saved = read_watermark(root);
        let trashed = trashed_highest(&root.join(TRASH_DIR));
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner { watermark: saved, ..Inner::default() }),
            changed: Condvar::new(),
            synced: Condvar::new(),
        });
        let syncer = {
            let shared = shared.clone();
            thread::Builder::new().name("store-sync".into()).spawn(move || sync_loop(&shared))?
        };
        let store = Self {
            root: root.to_path_buf(),
            _lock: lock,
            shared,
            syncer: Some(syncer),
            live_log_limit: Retention::default().log_bytes_per_job,
        };
        store.remove_leftovers()?;
        if trashed > saved {
            let mut inner = store.lock_inner();
            store.raise_watermark(&mut inner, trashed)?;
        }
        Ok(store)
    }

    /// Stores a higher highest number, so that it survives the job that holds it being deleted.
    fn raise_watermark(&self, inner: &mut Inner, highest: u64) -> io::Result<()> {
        if highest == inner.watermark {
            return Ok(());
        }
        atomic::replace(&self.root.join(SEQ_FILE), format!("{highest}\n").as_bytes())?;
        inner.watermark = highest;
        Ok(())
    }

    fn lock_inner(&self) -> MutexGuard<'_, Inner> {
        self.shared.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Syncs the waiting events now. A state change that must survive a crash calls this first,
    /// so that a record never names an event that is not on the disk.
    fn flush(&self, inner: &mut Inner) -> io::Result<()> {
        if inner.unsynced.is_empty() {
            return Ok(());
        }
        sync_pending(inner)?;
        self.shared.synced.notify_all();
        Ok(())
    }

    fn job_dir(&self, id: &str) -> PathBuf {
        self.root.join(JOBS_DIR).join(id)
    }

    /// Removes files that an interrupted write left behind, and empties the trash.
    fn remove_leftovers(&self) -> io::Result<()> {
        remove_temp(&atomic::temp_path(&self.root.join(SEQ_FILE)));
        remove_temp(&atomic::temp_path(&self.root.join(SESSIONS_FILE)));
        let trash = self.root.join(TRASH_DIR);
        if let Err(err) = ignore_missing(fs::remove_dir_all(&trash)) {
            warn!(path = %trash.display(), error = %err, "could not empty the trash");
        }
        tidy_job_folders(&self.job_folders()?, sys::restrict_dir)
    }

    /// Every job folder with a valid name. A folder whose record cannot be read is listed with
    /// the error, so that the other jobs still load.
    fn job_folders(&self) -> io::Result<Vec<Found>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(self.root.join(JOBS_DIR))? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                warn!(path = %entry.path().display(), "skipped a folder with a name that is not text");
                continue;
            };
            if ids::check(&name).is_err() {
                warn!(name = %name, "skipped a folder in the jobs folder that is not a job");
                continue;
            }
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let dir = entry.path();
            let record = read_record(&dir, &name);
            found.push(Found { id: name, dir, record });
        }
        Ok(found)
    }
}

impl Store for FileStore {
    fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
        let mut inner = self.lock_inner();
        let mut records = Vec::new();
        let mut highest = inner.watermark;
        for found in self.job_folders()? {
            highest = highest.max(tail_seq_or_warn(&found.dir.join(LOG_FILE)));
            match found.record {
                Ok(record) => {
                    highest = highest.max(record.info.last_seq);
                    records.push(record);
                }
                Err(err) => {
                    warn!(job = %found.id, error = %err, "skipped a job whose record is damaged");
                }
            }
        }
        self.raise_watermark(&mut inner, highest)?;
        Ok((records, highest))
    }

    fn page(&self, query: &PageQuery) -> Result<Vec<JobRecord>, StoreError> {
        let mut inner = self.lock_inner();
        let jobs = self.root.join(JOBS_DIR);
        let mut known = HashMap::new();
        for entry in fs::read_dir(&jobs)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else { continue };
            if ids::check(&name).is_err() || !entry.file_type()?.is_dir() {
                continue;
            }
            let created = match inner.created.get(&name) {
                Some(&created) => created,
                // `load` has already warned about damaged records.
                None => match read_record(&entry.path(), &name) {
                    Ok(record) => record.info.created,
                    Err(_) => continue,
                },
            };
            known.insert(name, created);
        }
        let mut order: Vec<(Millis, &str)> = known
            .iter()
            .map(|(id, &created)| (created, id.as_str()))
            .filter(|&key| query.is_after(key))
            .collect();
        order.sort_by(|&a, &b| query.order.compare(a, b));
        let mut page: Vec<JobRecord> = Vec::new();
        for (_, id) in order {
            if page.len() >= query.limit {
                break;
            }
            if query.skip.contains(id) {
                continue;
            }
            let Ok(record) = read_record(&jobs.join(id), id) else { continue };
            if query.matches(&record.info.id, record.info.state) {
                page.push(record);
            }
        }
        // Jobs that are gone drop out of the map with the old one.
        inner.created = known;
        Ok(page)
    }

    fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        let id = record.info.id.as_str();
        ids::check(id)?;
        let mut inner = self.lock_inner();
        self.flush(&mut inner)?;
        let jobs = self.root.join(JOBS_DIR);
        let dir = jobs.join(id);
        let is_new = !dir.exists();
        if is_new {
            sys::create_private_dir(&dir)?;
        }
        atomic::replace(&dir.join(RECORD_FILE), &to_json(record)?)?;
        if is_new {
            sys::sync_dir(&jobs)?;
        }
        Ok(())
    }

    fn append(&self, event: &Event) -> Result<(), StoreError> {
        let id = event.job.as_str();
        ids::check(id)?;
        let mut inner = self.lock_inner();
        let dir = self.existing_job_dir(id)?;
        let path = dir.join(LOG_FILE);
        let last = match inner.last_seq.get(id) {
            Some(&seq) => Some(seq),
            None => log::tail_seq_at(&path)?,
        };
        if let Some(last) = last.filter(|&last| event.seq <= last) {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!("event {} of job {id} is not above its last event {last}", event.seq),
            )
            .into());
        }
        let mut line = to_json(event)?;
        line.push(b'\n');
        log::append_line(&path, &line)?;
        inner.last_seq.insert(event.job.clone(), event.seq);
        // The sweep shortens only finished jobs, so a job that loops would fill the disk. The line
        // is written already, so a failure here must not fail the append.
        if let Err(err) = trim_log(&path, self.live_log_limit) {
            warn!(job = %event.job, error = %err, "could not shorten the event log");
        }
        let was_waiting = !inner.unsynced.is_empty();
        // The line is written and counted, so the append itself has happened. A failed group sync
        // must not fail it: the logs stay waiting and the sync loop tries again.
        if let Err(err) = track_unsynced(&mut inner, path, Instant::now()) {
            warn!(error = %err, "could not sync the last events; trying again");
        }
        if inner.unsynced.is_empty() {
            self.shared.synced.notify_all();
        } else if !was_waiting {
            self.shared.changed.notify_all();
        }
        Ok(())
    }

    fn record(&self, job: &str) -> Result<Option<JobRecord>, StoreError> {
        ids::check(job)?;
        let _inner = self.lock_inner();
        match read_record(&self.root.join(JOBS_DIR).join(job), job) {
            Ok(record) => Ok(Some(record)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
        ids::check(job)?;
        let _inner = self.lock_inner();
        let dir = self.existing_job_dir(job)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        Ok(log::read_events_at(&dir.join(LOG_FILE), after, limit.min(MAX_EVENTS_PER_READ))?)
    }

    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError> {
        let mut inner = self.lock_inner();
        let (doomed, mut kept) = self.choose_for_deletion(keep, now)?;

        // A job whose log cannot be read is kept: its last number is unknown, and one damaged
        // folder must not stop the other finished jobs from being deleted.
        let mut highest = inner.watermark;
        let mut deletable = Vec::new();
        for found in doomed {
            match log::tail_seq_at(&found.dir.join(LOG_FILE)) {
                Ok(tail) => {
                    let record_seq = found.record.as_ref().map_or(0, |record| record.info.last_seq);
                    highest = highest.max(record_seq).max(tail.unwrap_or(0));
                    deletable.push(found);
                }
                Err(err) => {
                    warn!(job = %found.id, error = %err, "kept a finished job: its log is unreadable");
                    kept.push(found);
                }
            }
        }
        self.raise_watermark(&mut inner, highest)?;

        let mut deleted = Vec::new();
        for found in deletable {
            match remove_job(&self.root, &found.dir, &found.id) {
                Ok(()) => {
                    inner.last_seq.remove(&found.id);
                    inner.unsynced.remove(&found.dir.join(LOG_FILE));
                    deleted.push(found.id);
                }
                Err(err) => warn!(job = %found.id, error = %err, "could not delete a finished job"),
            }
        }
        for found in kept {
            let path = found.dir.join(LOG_FILE);
            if let Err(err) = trim_log(&path, keep.log_bytes_per_job) {
                warn!(job = %found.id, error = %err, "could not shorten the event log");
            }
        }
        Ok(deleted)
    }

    fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
        let path = self.root.join(SESSIONS_FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(keep_newest_sessions)
                .map_err(|error| StoreError::Damaged { path, reason: error.to_string() }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn save_sessions(&self, sessions: &[SessionMemory]) -> Result<(), StoreError> {
        let mut inner = self.lock_inner();
        self.flush(&mut inner)?;
        let kept = keep_newest_sessions(sessions.to_vec());
        let bytes = to_json(&kept)?;
        let path = self.root.join(SESSIONS_FILE);
        if let Err(StoreError::Damaged { .. }) = self.sessions() {
            keep_damaged_aside(&path)?;
        }
        atomic::replace(&path, &bytes)?;
        Ok(())
    }

    fn queue_paused(&self) -> Result<bool, StoreError> {
        let path = self.root.join(QUEUE_FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<QueueState>(&bytes)
                .map(|state| state.paused)
                .map_err(|error| StoreError::Damaged { path, reason: error.to_string() }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn save_queue_paused(&self, paused: bool) -> Result<(), StoreError> {
        let bytes = to_json(&QueueState { paused })?;
        let path = self.root.join(QUEUE_FILE);
        if let Err(StoreError::Damaged { .. }) = self.queue_paused() {
            keep_damaged_aside(&path)?;
        }
        atomic::replace(&path, &bytes)?;
        Ok(())
    }

    fn usage_notices(&self) -> Result<Vec<String>, StoreError> {
        let path = self.root.join(NOTICES_FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| StoreError::Damaged { path, reason: error.to_string() }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn save_usage_notices(&self, keys: &[String]) -> Result<(), StoreError> {
        let path = self.root.join(NOTICES_FILE);
        if let Err(StoreError::Damaged { .. }) = self.usage_notices() {
            keep_damaged_aside(&path)?;
        }
        atomic::replace(&path, &to_json(&keys)?)?;
        Ok(())
    }

    fn usage_costs(&self) -> Result<Vec<JobCost>, StoreError> {
        let path = self.root.join(COSTS_FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| StoreError::Damaged { path, reason: error.to_string() }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn save_usage_costs(&self, costs: &[JobCost]) -> Result<(), StoreError> {
        let path = self.root.join(COSTS_FILE);
        if let Err(StoreError::Damaged { .. }) = self.usage_costs() {
            keep_damaged_aside(&path)?;
        }
        atomic::replace(&path, &to_json(&costs)?)?;
        Ok(())
    }

    fn sweep_mark(&self) -> Result<Option<SweepMark>, StoreError> {
        let path = self.root.join(SWEEP_FILE);
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| StoreError::Damaged { path, reason: error.to_string() }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn save_sweep_mark(&self, mark: SweepMark) -> Result<(), StoreError> {
        atomic::replace(&self.root.join(SWEEP_FILE), &to_json(&mark)?)?;
        Ok(())
    }
}

/// The saved state of the job queue: `queue.json`.
#[derive(serde::Serialize, serde::Deserialize)]
struct QueueState {
    paused: bool,
}

/// Renames a damaged state file to `<name>.damaged`, or `<name>.damaged.<n>` when that name is
/// taken by an earlier kept file, so that no kept file is overwritten. The next save then writes
/// a new file in its place.
fn keep_damaged_aside(path: &Path) -> io::Result<()> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let mut target = path.with_file_name(format!("{name}.damaged"));
    let mut number = 1u32;
    while target.exists() {
        target = path.with_file_name(format!("{name}.damaged.{number}"));
        number += 1;
    }
    warn!(path = %path.display(), kept = %target.display(), "kept a damaged state file aside before saving");
    atomic::rename(path, &target)?;
    if let Some(dir) = path.parent() {
        sys::sync_dir(dir)?;
    }
    Ok(())
}

/// At most `SESSIONS_LIMIT` sessions, the newest by `created`. The store cannot tell which jobs
/// are running, so only the engine can protect those.
fn keep_newest_sessions(mut sessions: Vec<SessionMemory>) -> Vec<SessionMemory> {
    if sessions.len() > SESSIONS_LIMIT {
        sessions.sort_by_key(|session| std::cmp::Reverse(session.created));
        sessions.truncate(SESSIONS_LIMIT);
    }
    sessions
}

impl Drop for FileStore {
    fn drop(&mut self) {
        {
            let mut inner = self.lock_inner();
            inner.closing = true;
            if let Err(err) = sync_pending(&mut inner) {
                warn!(root = %self.root.display(), error = %err, "could not sync the last events");
            }
        }
        self.shared.changed.notify_all();
        if let Some(syncer) = self.syncer.take()
            && syncer.join().is_err()
        {
            warn!(root = %self.root.display(), "the sync thread ended with a panic");
        }
    }
}

/// Syncs the waiting events once the oldest has waited `SYNC_EVERY`. Sleeps while nothing waits,
/// and returns when the store closes.
fn sync_loop(shared: &Shared) {
    let mut inner = shared.inner.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if inner.closing {
            return;
        }
        let Some(oldest) = inner.oldest_unsynced else {
            inner = shared.changed.wait(inner).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let waited = Instant::now().duration_since(oldest);
        if waited < SYNC_EVERY {
            let (guard, _) = shared
                .changed
                .wait_timeout(inner, SYNC_EVERY - waited)
                .unwrap_or_else(PoisonError::into_inner);
            inner = guard;
            continue;
        }
        match sync_pending(&mut inner) {
            Ok(()) => shared.synced.notify_all(),
            Err(err) => {
                // Tried again after another full wait, not in a loop.
                warn!(error = %err, "could not sync the last events; trying again");
                inner.oldest_unsynced = Some(Instant::now());
            }
        }
    }
}

/// Notes a log with a new event, and syncs all waiting logs once the group is full or old enough.
fn track_unsynced(inner: &mut Inner, path: PathBuf, now: Instant) -> io::Result<()> {
    let oldest = *inner.oldest_unsynced.get_or_insert(now);
    inner.unsynced.insert(path);
    inner.unsynced_events += 1;
    if inner.unsynced_events >= SYNC_BATCH || now.duration_since(oldest) >= SYNC_EVERY {
        return sync_pending(inner);
    }
    Ok(())
}

/// Syncs every waiting log. A failed sync keeps the logs waiting, so the next call tries again.
fn sync_pending(inner: &mut Inner) -> io::Result<()> {
    for path in &inner.unsynced {
        log::sync_at(path)?;
    }
    inner.unsynced.clear();
    inner.unsynced_events = 0;
    inner.oldest_unsynced = None;
    Ok(())
}

impl FileStore {
    fn existing_job_dir(&self, id: &str) -> Result<PathBuf, StoreError> {
        let dir = self.job_dir(id);
        if dir.is_dir() { Ok(dir) } else { Err(StoreError::NotFound(id.to_owned())) }
    }

    /// Splits the folders into those to delete and those to keep. Only finished jobs are ever
    /// deleted. Folders without a record are leftovers of an interrupted delete. Damaged records
    /// are kept, because their state is unknown.
    fn choose_for_deletion(
        &self,
        keep: &Retention,
        now: Millis,
    ) -> io::Result<(Vec<Found>, Vec<Found>)> {
        let cutoff = now.saturating_sub(u64::from(keep.finished_days) * DAY_MS);
        let mut finished = Vec::new();
        let mut doomed = Vec::new();
        let mut kept = Vec::new();
        for found in self.job_folders()? {
            match &found.record {
                Ok(record) if record.info.state.is_final() => finished.push(found),
                Ok(_) => kept.push(found),
                Err(_) if !found.dir.join(RECORD_FILE).exists() => doomed.push(found),
                Err(_) => kept.push(found),
            }
        }
        finished.sort_by_key(|found| found.record.as_ref().map_or(0, |r| r.info.updated));
        finished.reverse();
        for (index, found) in finished.into_iter().enumerate() {
            let updated = found.record.as_ref().map_or(0, |record| record.info.updated);
            if index >= keep.finished_jobs || updated < cutoff {
                doomed.push(found);
            } else {
                kept.push(found);
            }
        }
        Ok((doomed, kept))
    }
}

fn create_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    sys::create_private_dir(root)?;
    sys::restrict_dir(root)
}

fn lock_folder(root: &Path) -> Result<File, StoreError> {
    let path = root.join(LOCK_FILE);
    let file = sys::private_options()
        .read(true)
        .write(true)
        .create(true)
        .open(&path)
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(
            ErrorKind::WouldBlock,
            format!(
                "the agent store at {} is in use by another backend; stop that backend or use another folder",
                root.display()
            ),
        )
        .into()),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

fn read_watermark(root: &Path) -> u64 {
    let path = root.join(SEQ_FILE);
    match fs::read_to_string(&path) {
        Ok(text) => text.trim().parse().unwrap_or_else(|_| {
            warn!(path = %path.display(), "the last event number is damaged; using 0 for it");
            0
        }),
        Err(err) if err.kind() == ErrorKind::NotFound => 0,
        Err(err) => {
            warn!(path = %path.display(), error = %err, "could not read the last event number");
            0
        }
    }
}

/// The highest event number in the folder's logs, skipping any that cannot be read.
fn trashed_highest(trash: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(trash) else { return 0 };
    entries
        .filter_map(Result::ok)
        .map(|entry| tail_seq_or_warn(&entry.path().join(LOG_FILE)))
        .max()
        .unwrap_or(0)
}

/// Removes a leftover of an interrupted write. A leftover that cannot be removed is only logged,
/// so that it cannot stop the store from opening.
fn remove_temp(path: &Path) {
    let removed = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(err) => Err(err),
    };
    if let Err(err) = ignore_missing(removed) {
        warn!(path = %path.display(), error = %err, "could not remove a leftover of an interrupted write");
    }
}

fn read_record(dir: &Path, id: &str) -> io::Result<JobRecord> {
    let bytes = fs::read(dir.join(RECORD_FILE))?;
    let record: JobRecord = serde_json::from_slice(&bytes).map_err(invalid_data)?;
    if record.info.id != id {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("the record says job {:?}, not {id:?}", record.info.id),
        ));
    }
    Ok(record)
}

fn tail_seq_or_warn(path: &Path) -> u64 {
    match log::tail_seq_at(path) {
        Ok(seq) => seq.unwrap_or(0),
        Err(err) => {
            warn!(path = %path.display(), error = %err, "could not read the end of an event log");
            0
        }
    }
}

/// Moves the job out of the jobs folder first, so that a crash cannot leave half a job behind.
fn remove_job(root: &Path, dir: &Path, id: &str) -> io::Result<()> {
    let trash = root.join(TRASH_DIR);
    sys::create_private_dir(&trash)?;
    let gone = trash.join(id);
    fs::rename(dir, &gone)?;
    if let Err(err) = fs::remove_dir_all(&gone) {
        warn!(path = %gone.display(), error = %err, "could not finish deleting; the next start does");
    }
    Ok(())
}

/// Shortens a log to about half of `limit` bytes when it is longer than `limit`, cutting at a line
/// boundary. Half leaves room to grow, so that a busy log is not rewritten on every sweep.
fn trim_log(path: &Path, limit: u64) -> io::Result<()> {
    let len = match fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    if len <= limit {
        return Ok(());
    }
    let mut source = File::open(path)?;
    let Some(cut) = log::front_cut(&mut source, len, limit / 2)? else {
        return Ok(());
    };
    atomic::replace_with(path, |out| log::copy_from(&mut source, cut, out))
}

/// Treats "already gone" as success, and every other error as an error.
fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> io::Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(invalid_data)
}

fn invalid_data(err: serde_json::Error) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, err)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use yukioshi_agent_protocol::EventBody;

    use super::*;

    fn event(seq: u64) -> Event {
        Event {
            seq,
            job: "job-a".into(),
            time: 0,
            parent_tool: None,
            body: EventBody::Text { delta: "text".into() },
        }
    }

    fn waiting(store: &FileStore) -> usize {
        store.lock_inner().unsynced.len()
    }

    #[test]
    fn a_failed_group_sync_does_not_fail_later_appends() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("store");
        let store = FileStore::open(&root).expect("open");
        fs::create_dir_all(root.join("jobs/job-a")).expect("job folder");
        log::FAIL_SYNC.with(|flag| flag.set(true));
        for seq in 1..=70 {
            store.append(&event(seq)).expect("append while syncs fail");
        }
        log::FAIL_SYNC.with(|flag| flag.set(false));
        let mut inner = store.lock_inner();
        store.flush(&mut inner).expect("sync once it works again");
        assert!(inner.unsynced.is_empty());
    }

    #[test]
    fn the_log_of_a_running_job_stays_within_the_limit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("store");
        let mut store = FileStore::open(&root).expect("open");
        store.live_log_limit = 2000;
        fs::create_dir_all(root.join("jobs/job-a")).expect("job folder");
        let log = root.join("jobs/job-a").join(LOG_FILE);
        for seq in 1..=500 {
            store.append(&event(seq)).expect("append");
            let len = fs::metadata(&log).expect("log").len();
            assert!(len <= 2000, "the log is {len} bytes after event {seq}");
        }
        let kept = store.events("job-a", 0, 1000).expect("read");
        assert!(kept.len() > 1, "recent events are kept");
        assert!(kept.windows(2).all(|pair| pair[1].seq == pair[0].seq + 1), "with no gap");
        assert_eq!(kept.last().map(|event| event.seq), Some(500));
    }

    #[test]
    fn a_quiet_store_syncs_its_last_events_without_a_further_append() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("store");
        let store = FileStore::open(&root).expect("open");
        fs::create_dir_all(root.join("jobs/job-a")).expect("job folder");
        store.append(&event(1)).expect("append");
        assert_eq!(waiting(&store), 1);

        let inner = store.lock_inner();
        let (inner, timeout) = store
            .shared
            .synced
            .wait_timeout_while(inner, Duration::from_secs(5), |inner| !inner.unsynced.is_empty())
            .unwrap_or_else(PoisonError::into_inner);

        assert!(!timeout.timed_out(), "the last event was never synced");
        assert!(inner.unsynced.is_empty());
    }

    #[test]
    fn a_saved_session_list_syncs_the_events_before_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path().join("store");
        let store = FileStore::open(&root).expect("open");
        fs::create_dir_all(root.join("jobs/job-a")).expect("job folder");
        store.append(&event(1)).expect("append");

        store.save_sessions(&[]).expect("save");

        assert_eq!(waiting(&store), 0, "the event must be on the disk before the state names it");
    }

    #[test]
    fn a_job_folder_that_cannot_be_restricted_does_not_stop_the_others() {
        let dir = tempfile::tempdir().expect("temp dir");
        let blocked = dir.path().join("job-a");
        let fine = dir.path().join("job-b");
        for folder in [&blocked, &fine] {
            fs::create_dir(folder).expect("job folder");
            let leftover = atomic::temp_path(&folder.join(RECORD_FILE));
            fs::write(&leftover, b"half a write").expect("leftover");
        }
        let folders = [&blocked, &fine].map(|dir| Found {
            id: dir.file_name().expect("a name").to_string_lossy().into_owned(),
            dir: dir.clone(),
            record: Err(io::Error::other("not read")),
        });

        tidy_job_folders(&folders, |path| {
            if path == blocked.as_path() {
                Err(io::Error::other("owned by another user"))
            } else {
                sys::restrict_dir(path)
            }
        })
        .expect("the other folder must still be tidied");

        // The same check the closure made for the open folder, kept for the message: a failure
        // there is what leaves its leftover in place.
        let restricted = sys::restrict_dir(&fine).map_err(|err| err.to_string());
        assert!(
            !atomic::temp_path(&fine.join(RECORD_FILE)).exists(),
            "the open folder is tidied; restrict_dir on it gave {restricted:?}"
        );
        assert!(
            atomic::temp_path(&blocked.join(RECORD_FILE)).exists(),
            "the skipped folder is left"
        );
    }
}
