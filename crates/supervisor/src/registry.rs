//! The groups or jobs of the children that are still running, for the membership check.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use yukioshi_agent_protocol::{Membership, ProcessId};

use crate::platform::{self, Handle};

/// The groups of one supervisor. Only weak references are kept, so an entry ends with its group.
pub(crate) type Live = Vec<Weak<Handle>>;

#[derive(Default)]
pub(crate) struct Registry {
    live: Mutex<Live>,
}

impl Registry {
    /// Holds the registry until the caller is done. A child started under this lock is in the
    /// registry before any check can run.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Membership for Registry {
    fn contains(&self, process: ProcessId) -> io::Result<bool> {
        let groups: Vec<Arc<Handle>> = self.lock().iter().filter_map(Weak::upgrade).collect();
        platform::any_member(&groups, process)
    }
}

/// Records a new group, and forgets the groups that have ended.
pub(crate) fn enroll(live: &mut Live, group: &Arc<Handle>) {
    live.retain(|weak| weak.strong_count() > 0);
    live.push(Arc::downgrade(group));
}
