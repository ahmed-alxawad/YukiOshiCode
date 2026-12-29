//! The code search engine: keeps the vector store in step with the project folder.
//!
//! Indexing scans the folder, embeds the files whose content changed, removes the files that are gone, and then
//! watches the folder for changes. Work runs in the order it was asked for, one job at a time (see `queue`).

mod index;
mod queue;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::embed::{EmbedPurpose, Embedder};
use crate::error::{Error, Result};
use crate::git_excludes::GitEnv;
use crate::limits::{
    ProviderLimits, clamp_batch_size, clamp_retries, default_min_score, estimate_tokens, limits_for,
};
use crate::scan::FileFilter;
use crate::store::{SearchHit, SearchOptions, VectorStore};
use crate::types::{Chunk, ProviderName};
use crate::watch::WorkspaceWatch;
use queue::Queue;

pub use index::sha256_hex;

const DEFAULT_BATCH_SIZE: i64 = 60;
const DEFAULT_RETRIES: i64 = 3;
const DEFAULT_MAX_RESULTS: usize = 50;
const DEFAULT_FILE_CONCURRENCY: usize = 10;
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis(500);
/// How many times a failed start is tried again in one start() call.
const START_ATTEMPTS: u32 = 3;
/// A status line names a few skipped entries; the rest are counted.
const SKIPPED_NAMED: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Disabled,
    Standby,
    Indexing,
    Indexed,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    pub message: String,
    pub processed_files: usize,
    pub total_files: usize,
}

impl Status {
    fn indexing(message: &str, processed: usize, total: usize) -> Self {
        Self {
            state: State::Indexing,
            message: message.to_string(),
            processed_files: processed,
            total_files: total,
        }
    }
}

type Listener = Box<dyn Fn(&Status) + Send + Sync>;

/// The settings of an engine, as the person gives them. Unset values take the defaults.
#[derive(Debug, Clone, Default)]
pub struct CodeSearchOptions {
    pub provider: Option<ProviderName>,
    pub extensions: Option<Vec<String>>,
    pub batch_size: Option<i64>,
    pub retries: Option<i64>,
    pub min_score: Option<f64>,
    pub max_results: Option<usize>,
    pub watch: Option<bool>,
    /// Files indexed at the same time; each file is still handled by one worker only.
    pub file_concurrency: Option<usize>,
    /// Delay before the first retry; doubles on each retry. Settable so tests need not wait.
    pub retry_delay: Option<Duration>,
    /// The home folder and git settings that decide which files are read. The real ones when unset.
    pub git_env: Option<GitEnv>,
}

#[derive(Debug, Clone)]
struct ResolvedOptions {
    provider: Option<ProviderName>,
    extensions: Option<Vec<String>>,
    batch_size: usize,
    retries: u32,
    min_score: f64,
    max_results: usize,
    watch: bool,
    file_concurrency: usize,
    retry_delay: Duration,
    git_env: GitEnv,
}

impl ResolvedOptions {
    fn new(options: CodeSearchOptions, model: &str) -> Self {
        Self {
            provider: options.provider,
            extensions: options.extensions,
            batch_size: clamp_batch_size(options.batch_size.unwrap_or(DEFAULT_BATCH_SIZE)) as usize,
            retries: clamp_retries(options.retries.unwrap_or(DEFAULT_RETRIES)) as u32,
            min_score: options.min_score.unwrap_or_else(|| default_min_score(model)),
            max_results: options.max_results.unwrap_or(DEFAULT_MAX_RESULTS),
            watch: options.watch.unwrap_or(true),
            file_concurrency: options.file_concurrency.unwrap_or(DEFAULT_FILE_CONCURRENCY).max(1),
            retry_delay: options.retry_delay.unwrap_or(DEFAULT_RETRY_DELAY),
            git_env: options.git_env.unwrap_or_else(GitEnv::from_process),
        }
    }
}

/// The filter of the last scan. Its skip reports go to the engine's skipped set.
pub(crate) type Filter = FileFilter<Box<dyn Fn(&str) + Send + Sync>>;

/// Whether a start is running, and how the last one ended.
#[derive(Default)]
struct Lifecycle {
    started: bool,
    starting: bool,
    last_error: Option<String>,
}

/// Everything the engine shares with its queued jobs and watch callbacks.
pub(crate) struct Inner {
    root: PathBuf,
    embedder: Arc<dyn Embedder + Send + Sync>,
    store: Arc<dyn VectorStore + Send + Sync>,
    options: ResolvedOptions,
    queue: Queue,
    status: Mutex<Status>,
    listeners: Mutex<Vec<(u64, Listener)>>,
    next_listener: AtomicU64,
    /// Files and folders left out because they cannot be read; shown in the status.
    skipped: Arc<Mutex<std::collections::BTreeSet<String>>>,
    filter: Mutex<Option<Filter>>,
    watcher: Mutex<Option<WorkspaceWatch>>,
    lifecycle: Mutex<Lifecycle>,
    lifecycle_changed: Condvar,
    disposed: AtomicBool,
}

pub struct CodeSearch {
    inner: Arc<Inner>,
}

/// Removes its status listener when dropped.
pub struct StatusSubscription {
    inner: Arc<Inner>,
    id: u64,
}

impl Drop for StatusSubscription {
    fn drop(&mut self) {
        lock(&self.inner.listeners).retain(|(id, _)| *id != self.id);
    }
}

impl CodeSearch {
    pub fn new(
        root: PathBuf,
        embedder: Arc<dyn Embedder + Send + Sync>,
        store: Arc<dyn VectorStore + Send + Sync>,
        options: CodeSearchOptions,
    ) -> Result<Self> {
        let options = ResolvedOptions::new(options, embedder.model());
        let inner = Inner {
            root,
            embedder,
            store,
            options,
            queue: Queue::start()?,
            status: Mutex::new(Status {
                state: State::Standby,
                message: "Not started".to_string(),
                processed_files: 0,
                total_files: 0,
            }),
            listeners: Mutex::new(Vec::new()),
            next_listener: AtomicU64::new(0),
            skipped: Arc::new(Mutex::new(std::collections::BTreeSet::new())),
            filter: Mutex::new(None),
            watcher: Mutex::new(None),
            lifecycle: Mutex::new(Lifecycle::default()),
            lifecycle_changed: Condvar::new(),
            disposed: AtomicBool::new(false),
        };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// Indexes the workspace. A failed start is tried again by the next call, because the failure may be temporary.
    /// A call made while indexing waits for that run and gives its outcome.
    pub fn start(&self) -> Result<()> {
        if !self.inner.begin_start() {
            return self.inner.wait_for_start();
        }
        let inner = Arc::clone(&self.inner);
        let outcome = self.inner.queue.run(move || inner.index_with_recovery())?;
        self.inner.finish_start(&outcome);
        outcome
    }

    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let mut vectors = self.inner.embedder.embed(&[query.to_string()], EmbedPurpose::Query)?;
        if vectors.is_empty() {
            return Err(Error::Engine("Embedder returned no vector for the query".to_string()));
        }
        let vector = vectors.swap_remove(0);
        let options = SearchOptions {
            limit: limit.min(self.inner.options.max_results),
            min_score: self.inner.options.min_score,
        };
        self.inner.store.search(&vector, options)
    }

    #[cfg(test)]
    pub(crate) fn inner_for_tests(&self) -> &Arc<Inner> {
        &self.inner
    }

    pub fn status(&self) -> Status {
        lock(&self.inner.status).clone()
    }

    /// Calls `listener` with each new status until the returned subscription is dropped.
    pub fn on_status(
        &self,
        listener: impl Fn(&Status) + Send + Sync + 'static,
    ) -> StatusSubscription {
        let id = self.inner.next_listener.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.listeners).push((id, Box::new(listener)));
        StatusSubscription { inner: Arc::clone(&self.inner), id }
    }

    /// Stops the watcher, waits for queued work, and closes the store. A second call does nothing.
    pub fn dispose(&self) -> Result<()> {
        if self.inner.disposed.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        self.inner.queue.run(|| ())?;
        let watcher = lock(&self.inner.watcher).take();
        if let Some(watcher) = watcher {
            watcher.close()?;
        }
        self.inner.queue.run(|| ())?;
        lock(&self.inner.listeners).clear();
        self.inner.store.close()
    }
}

impl Inner {
    fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::SeqCst)
    }

    /// True when this call must run the indexing. A start while indexing, or after a good run, only waits.
    fn begin_start(&self) -> bool {
        let state = lock(&self.status).state;
        let mut lifecycle = lock(&self.lifecycle);
        let retry_after_error = state == State::Error && !lifecycle.starting;
        if lifecycle.started && !retry_after_error {
            return false;
        }
        lifecycle.started = true;
        lifecycle.starting = true;
        drop(lifecycle);
        // Set before the queued scan runs, so a search made right away sees that indexing is under way.
        self.set_status(Status::indexing("Scanning files", 0, 0));
        true
    }

    fn finish_start(&self, outcome: &Result<()>) {
        let mut lifecycle = lock(&self.lifecycle);
        lifecycle.starting = false;
        lifecycle.last_error = outcome.as_ref().err().map(ToString::to_string);
        self.lifecycle_changed.notify_all();
    }

    fn wait_for_start(&self) -> Result<()> {
        let mut lifecycle = lock(&self.lifecycle);
        while lifecycle.starting {
            lifecycle = self
                .lifecycle_changed
                .wait(lifecycle)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        match &lifecycle.last_error {
            Some(message) => Err(Error::Engine(message.clone())),
            None => Ok(()),
        }
    }

    /// Tries the indexing again after a failure, with a doubling pause, as the TypeScript engine does.
    fn index_with_recovery(self: &Arc<Self>) -> Result<()> {
        let mut delay = self.options.retry_delay;
        let mut attempt = 1;
        loop {
            match self.record_errors(|| self.index_all(true)) {
                Ok(()) => return Ok(()),
                Err(error) => {
                    if attempt >= START_ATTEMPTS || self.is_disposed() {
                        return Err(error);
                    }
                    std::thread::sleep(delay);
                    delay = delay.saturating_mul(2);
                    attempt += 1;
                }
            }
        }
    }

    /// Records a failure in the status, so the error state shows, and passes the error on.
    fn record_errors(&self, task: impl FnOnce() -> Result<()>) -> Result<()> {
        task().inspect_err(|error| {
            let message = error.to_string();
            self.update_status(|status| {
                status.state = State::Error;
                status.message = message;
            });
        })
    }

    /// Runs `task` on the queue without waiting; a failure is recorded in the status.
    fn background(self: &Arc<Self>, task: impl FnOnce(&Arc<Self>) -> Result<()> + Send + 'static) {
        let inner = Arc::clone(self);
        self.queue.spawn(move || {
            let _ = inner.record_errors(|| task(&inner));
        });
    }

    fn set_status(&self, next: Status) {
        *lock(&self.status) = next.clone();
        self.notify(&next);
    }

    fn update_status(&self, change: impl FnOnce(&mut Status)) {
        let snapshot = {
            let mut status = lock(&self.status);
            change(&mut status);
            status.clone()
        };
        self.notify(&snapshot);
    }

    fn notify(&self, status: &Status) {
        for (_, listener) in lock(&self.listeners).iter() {
            listener(status);
        }
    }

    fn allows_file(&self, rel: &str) -> bool {
        match lock(&self.filter).as_ref() {
            Some(filter) => filter.allows_file(rel).unwrap_or(false),
            None => false,
        }
    }

    fn allows_directory(&self, rel: &str) -> bool {
        match lock(&self.filter).as_ref() {
            Some(filter) => filter.allows_directory(rel).unwrap_or(false),
            None => false,
        }
    }

    fn skip_sink(&self) -> Box<dyn Fn(&str) + Send + Sync> {
        let skipped = Arc::clone(&self.skipped);
        Box::new(move |rel: &str| note_skip(&skipped, rel))
    }

    fn skipped_note(&self) -> String {
        let names: Vec<String> = {
            let skipped = lock(&self.skipped);
            let mut names: Vec<String> = skipped.iter().cloned().collect();
            crate::paths::sort_utf16(&mut names);
            names
        };
        if names.is_empty() {
            return String::new();
        }
        let named = names.len().min(SKIPPED_NAMED);
        let more = if names.len() > SKIPPED_NAMED {
            format!(" and {} more", names.len() - SKIPPED_NAMED)
        } else {
            String::new()
        };
        format!("Skipped, no permission to read: {}{}", names[..named].join(", "), more)
    }
}

fn note_skip(skipped: &Mutex<std::collections::BTreeSet<String>>, rel: &str) {
    lock(skipped).insert(rel.to_string());
}

/// Groups chunks into requests that respect the item count and the provider's token budget. Each text is estimated
/// after truncation, so the budget is checked against what is actually sent.
pub fn plan_batches(chunks: &[Chunk], batch_size: usize, limits: ProviderLimits) -> Vec<&[Chunk]> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut tokens = 0.0;
    for (index, chunk) in chunks.iter().enumerate() {
        let size = (estimate_tokens(&chunk.text) as f64).min(limits.max_tokens_per_item);
        let full = index - start >= batch_size || tokens + size > limits.max_tokens_per_batch;
        if full && index > start {
            batches.push(&chunks[start..index]);
            start = index;
            tokens = 0.0;
        }
        tokens += size;
    }
    if start < chunks.len() {
        batches.push(&chunks[start..]);
    }
    batches
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Stored hashes by path, as the store returns them.
pub(crate) type StoredHashes = std::collections::BTreeMap<String, String>;

/// The limits that apply to the configured provider.
fn limits_of(options: &ResolvedOptions) -> ProviderLimits {
    limits_for(options.provider)
}
