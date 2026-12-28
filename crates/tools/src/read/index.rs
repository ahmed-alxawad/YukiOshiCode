//! Remembers where lines start in files read recently, so that a later page of the same file skips straight
//! to its line instead of counting the lines above it again. A record is used only while the file's size and
//! [`Stamp`] are the same as when it was made; any other change starts a new record.

use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::SystemTime;

/// Bytes between two recorded line starts. A page seeks to the nearest one before its line.
pub const SPACING: u64 = 256 * 1024;
/// Files remembered at once; the oldest entries are dropped when the table is full.
const MAX_FILES: usize = 32;

/// What changes when a file is written or replaced. On Unix the change time and inode also catch a write that
/// puts the old modification time back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<SystemTime>,
    changed: (i64, i64, u64),
}

impl Stamp {
    pub fn of(meta: &Metadata) -> Self {
        #[cfg(unix)]
        let changed = {
            use std::os::unix::fs::MetadataExt;
            (meta.ctime(), meta.ctime_nsec(), meta.ino())
        };
        #[cfg(not(unix))]
        let changed = (0, 0, 0);
        Self { modified: meta.modified().ok(), changed }
    }
}

/// What is known about one file: where some of its lines start, and what the bytes read so far contain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub size: u64,
    pub stamp: Stamp,
    /// (line number, byte offset) of recorded line starts, in order. Line 1 always starts at byte 0.
    pub marks: Vec<(u64, u64)>,
    /// Bytes from the top of the file that have been examined.
    pub scanned: u64,
    /// The first NUL byte among the examined bytes.
    pub first_nul: Option<u64>,
    /// The number of lines, once the whole file has been read.
    pub total: Option<u64>,
}

impl Record {
    pub fn new(size: u64, stamp: Stamp) -> Self {
        Self { size, stamp, marks: vec![(1, 0)], scanned: 0, first_nul: None, total: None }
    }

    /// The last recorded line start that is at or before `line`, as (line, byte).
    pub fn mark_before(&self, line: u64) -> (u64, u64) {
        let index = self.marks.partition_point(|&(number, _)| number <= line);
        self.marks.get(index.saturating_sub(1)).copied().unwrap_or((1, 0))
    }
}

static RECORDS: OnceLock<Mutex<HashMap<PathBuf, Record>>> = OnceLock::new();

fn table() -> MutexGuard<'static, HashMap<PathBuf, Record>> {
    RECORDS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The record of a file, when it was made for the same size and stamp.
pub fn lookup(path: &Path, size: u64, stamp: Stamp) -> Option<Record> {
    let table = table();
    table.get(path).filter(|record| record.size == size && record.stamp == stamp).cloned()
}

/// Keeps a record for later pages. A table that is full drops an arbitrary entry first.
pub fn store(path: &Path, record: Record) {
    let mut table = table();
    if !table.contains_key(path)
        && table.len() >= MAX_FILES
        && let Some(evicted) = table.keys().next().cloned()
    {
        table.remove(&evicted);
    }
    table.insert(path.to_path_buf(), record);
}
