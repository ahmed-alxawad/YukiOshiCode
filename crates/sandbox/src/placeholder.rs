//! Placeholders: the empty folders and files that a job needs where a protected name is missing,
//! so that the sandbox has something to mount over (bubblewrap cannot mount on a missing name
//! without making the mount point on the real disk). YukiOshi makes a placeholder only when it is
//! missing, counts the live jobs that use it, and removes it when the last of them has ended and it
//! is still empty. A removal is never recursive: anything that is in a placeholder stays.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The placeholders one resolve uses, and the ones among them that it created.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placed {
    pub used: Vec<PathBuf>,
    pub created: Vec<PathBuf>,
}

/// The live users of each placeholder. One ledger per sandbox, shared by its clones.
#[derive(Debug, Default)]
pub(crate) struct Ledger {
    users: Mutex<HashMap<PathBuf, usize>>,
}

impl Ledger {
    pub(crate) fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, usize>> {
        self.users.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a lease keeps alive: the relay on systems that have one, nothing elsewhere.
#[cfg(unix)]
type Kept = crate::relay::Relay;
#[cfg(not(unix))]
type Kept = ();

/// The placeholders that one job holds. Dropping the lease releases them: the last job out removes
/// the ones that are still empty. The supervisor drops it when the job's program has ended.
#[derive(Debug, Default)]
pub struct Lease {
    ledger: Option<Arc<Ledger>>,
    paths: Vec<PathBuf>,
    /// The relay of the `service` level. It lives as long as the lease, so the program's forwarder
    /// and its socket go when the program's lease is dropped.
    #[cfg_attr(not(unix), allow(dead_code))]
    relay: Option<Kept>,
    /// The job's own temporary folder (macOS), removed with the lease.
    #[cfg(target_os = "macos")]
    temp: Option<crate::jobtemp::JobTemp>,
}

impl Lease {
    /// Keeps the relay alive for as long as the program runs.
    #[cfg(unix)]
    pub(crate) fn keep(&mut self, relay: crate::relay::Relay) {
        self.relay = Some(relay);
    }

    /// Keeps the job's temporary folder for as long as the program runs.
    #[cfg(target_os = "macos")]
    pub(crate) fn keep_temp(&mut self, temp: crate::jobtemp::JobTemp) {
        self.temp = Some(temp);
    }

    /// A lease that holds nothing, for a program that runs without the sandbox.
    pub(crate) fn none() -> Lease {
        Lease::default()
    }

    /// Holds the placeholders of `placed`: those it created, and those that other live jobs hold.
    /// Missing names that nothing holds yet are counted from zero. Called under the ledger's lock.
    pub(crate) fn claim(
        ledger: &Arc<Ledger>,
        users: &mut HashMap<PathBuf, usize>,
        placed: &Placed,
    ) -> Lease {
        let mut paths: Vec<PathBuf> = Vec::new();
        for path in &placed.used {
            if paths.contains(path) {
                continue;
            }
            if placed.created.contains(path) && !users.contains_key(path) {
                users.insert(path.clone(), 0);
            }
            if let Some(count) = users.get_mut(path) {
                *count += 1;
                paths.push(path.clone());
            }
        }
        Lease {
            ledger: Some(ledger.clone()),
            paths,
            relay: None,
            #[cfg(target_os = "macos")]
            temp: None,
        }
    }

    /// The placeholders this lease holds. The supervisor writes them down before the job starts,
    /// so that a backend that dies leaves a list to clean up from.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(ledger) = &self.ledger else { return };
        let mut users = ledger.lock();
        for path in &self.paths {
            let Some(count) = users.get_mut(path) else { continue };
            *count = count.saturating_sub(1);
            if *count == 0 {
                users.remove(path);
            }
        }
        // Deepest first, so that a folder is empty by the time its parent is tried.
        let mut gone: Vec<&PathBuf> =
            self.paths.iter().filter(|path| !users.contains_key(*path)).collect();
        gone.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for path in gone {
            remove_placeholder(path);
        }
    }
}

/// Removes a placeholder when it is still empty: an empty folder, or an empty file. A folder with
/// anything in it, a file with content and a link are left alone. Never recursive. Returns whether
/// the path is gone afterwards.
pub fn remove_placeholder(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return true };
    let removed = if meta.is_dir() {
        fs::remove_dir(path)
    } else if meta.is_file() && meta.len() == 0 {
        fs::remove_file(path)
    } else {
        return false;
    };
    removed.is_ok()
}
