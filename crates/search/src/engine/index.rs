//! The indexing steps of the engine: scan, remove what is gone, embed what changed, and watch for more.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use sha2::{Digest, Sha256};

use super::{Inner, State, Status, StoredHashes, limits_of, lock, note_skip, plan_batches};
use crate::chunk::chunk_file;
use crate::embed::EmbedPurpose;
use crate::embed::retry::with_retries;
use crate::error::{Error, Result};
use crate::limits::truncate_for_embedding;
use crate::scan::{create_file_filter_with_env, list_files, read_indexable};
use crate::store::StoredChunk;
use crate::types::Chunk;
use crate::watch::{WatchOptions, WorkspaceWatch, watch_workspace};

/// The SHA-256 of the text, in lower-case hex: the hash the store keeps for each file.
pub fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

impl Inner {
    /// Scans the folder and indexes what changed. The watcher starts after the first full run.
    pub(super) fn index_all(self: &Arc<Self>, watch_after: bool) -> Result<()> {
        self.set_status(Status::indexing("Scanning files", 0, 0));
        lock(&self.skipped).clear();
        let filter = create_file_filter_with_env(
            &self.root,
            self.extensions().as_deref(),
            &self.options.git_env,
            self.skip_sink(),
        )?;
        *lock(&self.filter) = Some(filter);
        let paths = self.list_project_files()?;
        let stored = self.store.file_hashes()?;
        self.remove_deleted(&stored, &paths)?;

        self.set_status(Status::indexing("Indexing files", 0, paths.len()));
        self.index_paths(&paths, &stored)?;
        // Disposing should not have to wait for a large project to finish embedding.
        if self.is_disposed() {
            return Ok(());
        }
        let total = paths.len();
        self.set_status(Status {
            state: State::Indexed,
            message: self.skipped_note(),
            processed_files: total,
            total_files: total,
        });

        if watch_after && !self.is_disposed() && self.options.watch && lock(&self.watcher).is_none()
        {
            let watch = self.start_watching()?;
            *lock(&self.watcher) = Some(watch);
        }
        Ok(())
    }

    fn extensions(&self) -> Option<Vec<&str>> {
        self.options.extensions.as_ref().map(|list| list.iter().map(String::as_str).collect())
    }

    fn list_project_files(&self) -> Result<Vec<String>> {
        let filter = lock(&self.filter);
        let Some(filter) = filter.as_ref() else {
            return Ok(Vec::new());
        };
        list_files(&self.root, filter, &|rel: &str| note_skip(&self.skipped, rel))
    }

    /// Runs a fixed number of workers over the list. On the first failure no new file is started, files already in
    /// progress finish, and the first error is returned.
    fn index_paths(&self, paths: &[String], stored: &StoredHashes) -> Result<()> {
        let next = AtomicUsize::new(0);
        let failure: Mutex<Option<Error>> = Mutex::new(None);
        let workers = self.options.file_concurrency.min(paths.len());
        thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| self.index_worker(paths, stored, &next, &failure));
            }
        });
        match failure.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner()) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    fn index_worker(
        &self,
        paths: &[String],
        stored: &StoredHashes,
        next: &AtomicUsize,
        failure: &Mutex<Option<Error>>,
    ) {
        loop {
            if lock(failure).is_some() || self.is_disposed() {
                return;
            }
            let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else {
                return;
            };
            if let Err(error) = self.index_file(path, stored.get(path).map(String::as_str)) {
                let mut slot = lock(failure);
                if slot.is_none() {
                    *slot = Some(error);
                }
                return;
            }
            self.update_status(|status| status.processed_files += 1);
        }
    }

    fn remove_deleted(&self, stored: &StoredHashes, present: &[String]) -> Result<()> {
        let listed: HashSet<&str> = present.iter().map(String::as_str).collect();
        for path in stored.keys() {
            if !listed.contains(path.as_str()) {
                self.store.remove_file(path)?;
            }
        }
        Ok(())
    }

    /// Applies the changes a watch batch reports. The rules are checked again: they may have changed in the same batch.
    pub(super) fn apply_changes(&self, paths: &[String]) -> Result<()> {
        let stored = self.store.file_hashes()?;
        for path in paths {
            if self.allows_file(path) {
                self.index_file(path, stored.get(path).map(String::as_str))?;
            } else if stored.contains_key(path) {
                self.store.remove_file(path)?;
            }
        }
        if lock(&self.status).state == State::Indexed {
            let note = self.skipped_note();
            self.update_status(|status| status.message = note);
        }
        Ok(())
    }

    fn index_file(&self, path: &str, stored_hash: Option<&str>) -> Result<()> {
        lock(&self.skipped).remove(path);
        let text = read_indexable(&self.root, path, &|rel: &str| note_skip(&self.skipped, rel))?;
        let Some(text) = text else {
            if stored_hash.is_some() {
                self.store.remove_file(path)?;
            }
            return Ok(());
        };
        let hash = sha256_hex(&text);
        if stored_hash == Some(hash.as_str()) {
            return Ok(());
        }
        let chunks = chunk_file(path, &text)?;
        let stored = self.embed_chunks(&chunks)?;
        self.store.replace_file(path, &hash, &stored)
    }

    fn embed_chunks(&self, chunks: &[Chunk]) -> Result<Vec<StoredChunk>> {
        let limits = limits_of(&self.options);
        let mut stored = Vec::with_capacity(chunks.len());
        for batch in plan_batches(chunks, self.options.batch_size, limits) {
            let texts: Vec<String> = batch
                .iter()
                .map(|chunk| {
                    truncate_for_embedding(&chunk.text, limits.max_tokens_per_item).to_string()
                })
                .collect();
            let vectors = with_retries(
                || self.embedder.embed(&texts, EmbedPurpose::Document),
                self.options.retries,
                self.options.retry_delay,
            )?;
            if vectors.len() != batch.len() {
                return Err(Error::Engine(format!(
                    "Embedder returned {} vectors for {} texts",
                    vectors.len(),
                    batch.len()
                )));
            }
            for (chunk, vector) in batch.iter().zip(vectors) {
                stored.push(StoredChunk { chunk: chunk.clone(), vector });
            }
        }
        Ok(stored)
    }

    /// Watch callbacks hold the engine weakly, so a watch never keeps a disposed engine alive.
    fn start_watching(self: &Arc<Self>) -> Result<WorkspaceWatch> {
        let accepts = weak_test(self, |inner, rel| inner.allows_file(rel));
        let accepts_directory = weak_test(self, |inner, rel| inner.allows_directory(rel));
        let on_change_weak = Arc::downgrade(self);
        let on_rescan_weak = Arc::downgrade(self);
        let on_error_weak = Arc::downgrade(self);
        watch_workspace(WatchOptions {
            root: self.root.clone(),
            accepts,
            accepts_directory,
            on_change: Box::new(move |paths| {
                if let Some(inner) = on_change_weak.upgrade() {
                    inner.background(move |engine| engine.apply_changes(&paths));
                }
            }),
            on_rescan: Box::new(move || {
                if let Some(inner) = on_rescan_weak.upgrade() {
                    inner.background(|engine| engine.index_all(false));
                }
            }),
            on_error: Box::new(move |error| {
                if let Some(inner) = on_error_weak.upgrade() {
                    inner.background(move |_| Err(error));
                }
            }),
        })
    }
}

/// A path test for the watcher that answers false once the engine is gone, and reads the engine's rules otherwise.
fn weak_test(
    engine: &Arc<Inner>,
    test: fn(&Inner, &str) -> bool,
) -> Box<dyn Fn(&str) -> bool + Send + Sync> {
    let weak = Arc::downgrade(engine);
    Box::new(move |rel: &str| weak.upgrade().is_some_and(|inner| test(&inner, rel)))
}
