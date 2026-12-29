//! Watches a project folder and reports changed files in batches.
//!
//! Editors write several events per save, so events are gathered for a short time before they are reported. A
//! change to an ignore file, or a moved folder, cannot be handled path by path: it asks for a full rescan instead.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::error::{Error, Result};
use crate::paths::posix_extname;

/// Editors write several events per save; batching them avoids embedding a half-written file.
const DEBOUNCE: Duration = Duration::from_millis(300);
const IGNORED_DIRECTORIES: [&str; 2] = [".git", "node_modules"];
const IGNORE_FILE_NAMES: [&str; 4] =
    [".gitignore", ".opencodeignore", ".yukioshiignore", ".kilocodeignore"];

pub type PathTest = Box<dyn Fn(&str) -> bool + Send + Sync>;
pub type PathsCallback = Box<dyn Fn(Vec<String>) + Send + Sync>;
pub type RescanCallback = Box<dyn Fn() + Send + Sync>;
pub type ErrorCallback = Box<dyn Fn(Error) + Send + Sync>;

pub struct WatchOptions {
    pub root: PathBuf,
    /// The scan filter: true for paths that belong in the index.
    pub accepts: PathTest,
    pub on_change: PathsCallback,
    /// Ignore rules or a whole directory changed, so single paths are not enough.
    pub on_rescan: RescanCallback,
    /// False for directories the scan never enters.
    pub accepts_directory: PathTest,
    pub on_error: ErrorCallback,
}

/// A running watch. Dropping it, or calling `close`, stops the watcher and drops the events not yet reported.
pub struct WorkspaceWatch {
    watcher: Option<RecommendedWatcher>,
    batcher: Batcher,
}

impl WorkspaceWatch {
    /// Stops the watch. The same happens when the value is dropped.
    pub fn close(self) -> Result<()> {
        Ok(())
    }
}

impl Drop for WorkspaceWatch {
    fn drop(&mut self) {
        self.watcher.take();
        self.batcher.cancel();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeType {
    Create,
    Update,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: String,
    kind: ChangeType,
}

/// Starts watching the root folder, recursively.
pub fn watch_workspace(options: WatchOptions) -> Result<WorkspaceWatch> {
    let root = options.root.clone();
    let batcher = Batcher::new(Callbacks::from(options));
    let handler_batcher = batcher.clone();
    let handler_root = root.clone();
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
            Ok(event) => handler_batcher.add(changes_of(&handler_root, &event)),
            Err(error) => handler_batcher.report_error(Error::Watch(error.to_string())),
        })
        .map_err(|error| Error::Watch(error.to_string()))?;
    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|error| Error::Watch(error.to_string()))?;
    Ok(WorkspaceWatch { watcher: Some(watcher), batcher })
}

struct Callbacks {
    accepts: PathTest,
    accepts_directory: PathTest,
    on_change: PathsCallback,
    on_rescan: RescanCallback,
    on_error: ErrorCallback,
}

impl From<WatchOptions> for Callbacks {
    fn from(options: WatchOptions) -> Self {
        Self {
            accepts: options.accepts,
            accepts_directory: options.accepts_directory,
            on_change: options.on_change,
            on_rescan: options.on_rescan,
            on_error: options.on_error,
        }
    }
}

#[derive(Default)]
struct Pending {
    changed: BTreeSet<String>,
    rescan: bool,
    deadline: Option<Instant>,
    closed: bool,
}

/// Gathers changes and reports them after the debounce time. One timer thread serves every batch.
#[derive(Clone)]
struct Batcher {
    shared: Arc<(Mutex<Pending>, Condvar)>,
    callbacks: Arc<Callbacks>,
    timer: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl Batcher {
    fn new(callbacks: Callbacks) -> Self {
        let batcher = Self {
            shared: Arc::new((Mutex::new(Pending::default()), Condvar::new())),
            callbacks: Arc::new(callbacks),
            timer: Arc::new(Mutex::new(None)),
        };
        let runner = batcher.clone();
        let handle = thread::spawn(move || runner.run_timer());
        *lock(&batcher.timer) = Some(handle);
        batcher
    }

    fn add(&self, events: Vec<Change>) {
        let (mutex, cvar) = &*self.shared;
        let mut pending = lock(mutex);
        for event in events {
            if is_ignore_file(&event.path) {
                pending.rescan = true;
            } else if (self.callbacks.accepts)(&event.path) {
                pending.changed.insert(event.path.clone());
            } else if self.is_directory_change(&event) {
                pending.rescan = true;
            }
        }
        if pending.rescan || !pending.changed.is_empty() {
            pending.deadline = Some(Instant::now() + DEBOUNCE);
            cvar.notify_all();
        }
    }

    /// A moved or deleted directory is reported as one path, without the files inside it.
    fn is_directory_change(&self, change: &Change) -> bool {
        change.kind != ChangeType::Update
            && posix_extname(&change.path).is_empty()
            && (self.callbacks.accepts_directory)(&change.path)
    }

    fn report_error(&self, error: Error) {
        (self.callbacks.on_error)(error);
    }

    fn cancel(&self) {
        let (mutex, cvar) = &*self.shared;
        let mut pending = lock(mutex);
        *pending = Pending { closed: true, ..Pending::default() };
        cvar.notify_all();
        drop(pending);
        if let Some(handle) = lock(&self.timer).take() {
            let _ = handle.join();
        }
    }

    fn run_timer(&self) {
        let (mutex, cvar) = &*self.shared;
        let mut pending = lock(mutex);
        loop {
            if pending.closed {
                return;
            }
            match pending.deadline {
                None => pending = wait(cvar, pending),
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        let (paths, rescan) = take_batch(&mut pending);
                        drop(pending);
                        self.flush(paths, rescan);
                        pending = lock(mutex);
                    } else {
                        pending = wait_timeout(cvar, pending, deadline - now);
                    }
                }
            }
        }
    }

    /// Rules first: a new ignore file changes which of the batched paths count.
    fn flush(&self, paths: Vec<String>, rescan: bool) {
        if rescan {
            (self.callbacks.on_rescan)();
        }
        if !paths.is_empty() {
            (self.callbacks.on_change)(paths);
        }
    }
}

fn take_batch(pending: &mut Pending) -> (Vec<String>, bool) {
    let paths: Vec<String> = std::mem::take(&mut pending.changed).into_iter().collect();
    let rescan = std::mem::take(&mut pending.rescan);
    pending.deadline = None;
    (paths, rescan)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wait<'a>(
    cvar: &Condvar,
    guard: std::sync::MutexGuard<'a, Pending>,
) -> std::sync::MutexGuard<'a, Pending> {
    cvar.wait(guard).unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn wait_timeout<'a>(
    cvar: &Condvar,
    guard: std::sync::MutexGuard<'a, Pending>,
    timeout: Duration,
) -> std::sync::MutexGuard<'a, Pending> {
    cvar.wait_timeout(guard, timeout)
        .map(|(guard, _)| guard)
        .unwrap_or_else(|poisoned| poisoned.into_inner().0)
}

fn is_ignore_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    IGNORE_FILE_NAMES.contains(&name)
}

/// Turns one notification into changes with forward-slash paths relative to the root.
/// Renames become a delete of the old path and a create of the new one, as the watcher of the TypeScript
/// package reports them.
fn changes_of(root: &Path, event: &notify::Event) -> Vec<Change> {
    let kind_of = |kind: ChangeType, paths: &[PathBuf]| -> Vec<Change> {
        paths
            .iter()
            .filter_map(|path| relative_of(root, path))
            .filter(|path| !is_ignored_directory(path))
            .map(|path| Change { path, kind })
            .collect()
    };
    match &event.kind {
        EventKind::Create(_) => kind_of(ChangeType::Create, &event.paths),
        EventKind::Remove(_) => kind_of(ChangeType::Delete, &event.paths),
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
            kind_of(ChangeType::Delete, &event.paths)
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            kind_of(ChangeType::Create, &event.paths)
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
            let (from, to) = event.paths.split_at(event.paths.len().min(1));
            let mut changes = kind_of(ChangeType::Delete, from);
            changes.extend(kind_of(ChangeType::Create, to));
            changes
        }
        EventKind::Modify(_) | EventKind::Any => kind_of(ChangeType::Update, &event.paths),
        EventKind::Access(_) | EventKind::Other => Vec::new(),
    }
}

fn relative_of(root: &Path, path: &Path) -> Option<String> {
    let rest = path.strip_prefix(root).ok()?;
    let parts: Vec<String> =
        rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

fn is_ignored_directory(path: &str) -> bool {
    path.split('/').any(|segment| IGNORED_DIRECTORIES.contains(&segment))
}
