//! The file store: one folder per job, with a record and an event log.
//!
//! Layout inside the store folder:
//! - `store.lock`: held by the open store, never deleted
//! - `last_seq`: the highest event number ever written, kept for sweeps that delete jobs
//! - `jobs/<id>/record.json` and `jobs/<id>/events.jsonl`
//! - `trash/`: deleted jobs on their way out, emptied at every start

use std::{
    collections::HashMap,
    fs::{self, File, TryLockError},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
};

use tracing::warn;
use yukioshi_agent_protocol::{Event, JobId, JobRecord, Millis, Retention, Store, StoreError};

use crate::{atomic, ids, log, sys};

const JOBS_DIR: &str = "jobs";
const TRASH_DIR: &str = "trash";
const LOCK_FILE: &str = "store.lock";
const SEQ_FILE: &str = "last_seq";
const RECORD_FILE: &str = "record.json";
const LOG_FILE: &str = "events.jsonl";
const DAY_MS: Millis = 24 * 60 * 60 * 1000;
/// Most events one call returns, so that a read cannot fill memory.
const MAX_EVENTS_PER_READ: usize = 5_000;

pub struct FileStore {
    root: PathBuf,
    /// Keeps the lock on the folder. Closing the file releases it.
    _lock: File,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    watermark: u64,
    /// Last event number of each job's log. Filled on first append, then kept up to date.
    last_seq: HashMap<JobId, u64>,
}

/// A job folder found on disk, with its record when that could be read.
struct Found {
    id: JobId,
    dir: PathBuf,
    record: Result<JobRecord, io::Error>,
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
        let store = Self {
            root: root.to_path_buf(),
            _lock: lock,
            inner: Mutex::new(Inner { watermark: read_watermark(root), last_seq: HashMap::new() }),
        };
        store.remove_leftovers()?;
        Ok(store)
    }

    fn lock_inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn job_dir(&self, id: &str) -> PathBuf {
        self.root.join(JOBS_DIR).join(id)
    }

    /// Removes files that an interrupted write left behind, and empties the trash.
    fn remove_leftovers(&self) -> io::Result<()> {
        remove_if_exists(&atomic::temp_path(&self.root.join(SEQ_FILE)))?;
        let trash = self.root.join(TRASH_DIR);
        if let Err(err) = ignore_missing(fs::remove_dir_all(&trash)) {
            warn!(path = %trash.display(), error = %err, "could not empty the trash");
        }
        for found in self.job_folders()? {
            sys::restrict_dir(&found.dir)?;
            remove_if_exists(&atomic::temp_path(&found.dir.join(RECORD_FILE)))?;
            remove_if_exists(&atomic::temp_path(&found.dir.join(LOG_FILE)))?;
        }
        Ok(())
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
        inner.watermark = highest;
        Ok((records, highest))
    }

    fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        let id = record.info.id.as_str();
        ids::check(id)?;
        let _inner = self.lock_inner();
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
        Ok(())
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
        if highest != inner.watermark {
            atomic::replace(&self.root.join(SEQ_FILE), format!("{highest}\n").as_bytes())?;
            inner.watermark = highest;
        }

        let mut deleted = Vec::new();
        for found in deletable {
            match remove_job(&self.root, &found.dir, &found.id) {
                Ok(()) => {
                    inner.last_seq.remove(&found.id);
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

fn remove_if_exists(path: &Path) -> io::Result<()> {
    ignore_missing(fs::remove_file(path))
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
