//! Where the database's neighbours live: the data folder (blob files and the legacy credentials file) and the state
//! folder (where the migration lock is kept).

use std::path::PathBuf;
use std::time::Duration;

/// How long a process waits for another one's first-start migration before giving up.
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct Layout {
    pub data_dir: PathBuf,
    pub state_dir: PathBuf,
    pub lock_timeout: Duration,
}

impl Layout {
    pub fn new(data_dir: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            state_dir: state_dir.into(),
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
        }
    }
}
