//! In-memory embedder and store for the engine tests. Each keeps what it was asked, so the tests can check it.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use yukioshi_search::embed::{EmbedPurpose, Embedder};
use yukioshi_search::error::{Error, Result};
use yukioshi_search::store::{SearchHit, SearchOptions, StoredChunk, VectorStore};

/// One call to `embed`: the texts and the purpose.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbedCall {
    pub texts: Vec<String>,
    pub purpose: EmbedPurpose,
}

/// Returns `[length, 1]` for each text. Set `failure` to make every call fail with that message.
#[derive(Default)]
pub struct FakeEmbedder {
    pub calls: Mutex<Vec<EmbedCall>>,
    pub failure: Mutex<Option<String>>,
}

impl Embedder for FakeEmbedder {
    fn model(&self) -> &str {
        "fake-model"
    }

    fn embed(&self, texts: &[String], purpose: EmbedPurpose) -> Result<Vec<Vec<f64>>> {
        self.calls.lock().expect("calls").push(EmbedCall { texts: texts.to_vec(), purpose });
        if let Some(message) = self.failure.lock().expect("failure").clone() {
            return Err(Error::Engine(message));
        }
        Ok(texts.iter().map(|text| vec![text.chars().count() as f64, 1.0]).collect())
    }
}

#[derive(Default)]
pub struct MemoryStore {
    pub files: Mutex<BTreeMap<String, (String, Vec<StoredChunk>)>>,
    pub last_search: Mutex<Option<SearchOptions>>,
    pub closed: AtomicBool,
}

impl VectorStore for MemoryStore {
    fn file_hashes(&self) -> Result<BTreeMap<String, String>> {
        Ok(self
            .files
            .lock()
            .expect("files")
            .iter()
            .map(|(path, (hash, _))| (path.clone(), hash.clone()))
            .collect())
    }

    fn replace_file(&self, path: &str, hash: &str, chunks: &[StoredChunk]) -> Result<()> {
        self.files
            .lock()
            .expect("files")
            .insert(path.to_string(), (hash.to_string(), chunks.to_vec()));
        Ok(())
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        self.files.lock().expect("files").remove(path);
        Ok(())
    }

    fn search(&self, _vector: &[f64], options: SearchOptions) -> Result<Vec<SearchHit>> {
        *self.last_search.lock().expect("search") = Some(options);
        let files = self.files.lock().expect("files");
        Ok(files
            .values()
            .flat_map(|(_, chunks)| chunks.iter())
            .take(options.limit)
            .map(|stored| SearchHit { chunk: stored.chunk.clone(), score: 1.0 })
            .collect())
    }

    fn clear(&self) -> Result<()> {
        self.files.lock().expect("files").clear();
        Ok(())
    }

    fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }
}
