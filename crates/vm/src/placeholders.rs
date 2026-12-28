//! The empty folders and files that stand in for a protected name missing from a project. The
//! container mounts them read-only, so a job cannot create the name itself. A placeholder lives as
//! long as a job holds it; the last job out removes it when it is still empty. The same rule as the
//! sandbox's placeholders, which this crate shares with it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use yukioshi_agent_sandbox::remove_placeholder;

/// The live holders of each placeholder this crate made. One ledger per spawner.
#[derive(Debug, Default)]
pub(crate) struct Placeholders {
    holders: Mutex<HashMap<PathBuf, usize>>,
}

impl Placeholders {
    /// The ledger, locked. Holding it is what makes a check of a path and its creation one step,
    /// so no other job can remove the path in between.
    pub(crate) fn lock(&self) -> MutexGuard<'_, HashMap<PathBuf, usize>> {
        self.holders.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The placeholders one job holds. Dropping it releases them, and removes those that nothing else
/// holds and that are still empty.
#[derive(Debug, Default)]
pub(crate) struct Hold {
    owner: Option<Arc<Placeholders>>,
    paths: Vec<PathBuf>,
}

impl Hold {
    /// Holds `paths` for one job. The ledger must be locked by the caller, as `users` is, and
    /// only paths the ledger knows are held: a name that is not a placeholder is not kept.
    pub(crate) fn take(
        owner: &Arc<Placeholders>,
        users: &mut HashMap<PathBuf, usize>,
        paths: &[PathBuf],
    ) -> Hold {
        let mut held = Vec::new();
        for path in paths {
            if let Some(count) = users.get_mut(path) {
                *count += 1;
                held.push(path.clone());
            }
        }
        Hold { owner: Some(owner.clone()), paths: held }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let Some(owner) = self.owner.take() else { return };
        let mut users = owner.lock();
        let mut gone = Vec::new();
        for path in &self.paths {
            if let Some(count) = users.get_mut(path) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    users.remove(path);
                    gone.push(path.clone());
                }
            }
        }
        // Removed while the ledger is still locked, so a job starting now sees either the
        // placeholder held or the name gone, never a placeholder about to be removed.
        for path in gone {
            remove_placeholder(&path);
        }
    }
}

/// Records a placeholder this crate has just made: nothing holds it yet.
pub(crate) fn made(users: &mut HashMap<PathBuf, usize>, path: PathBuf) {
    users.entry(path).or_insert(0);
}
