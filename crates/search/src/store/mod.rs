//! Vector stores: where the chunks and their embeddings are kept, and how they are searched.
//!
//! A store keeps one hash per file, so a file that did not change is not embedded again after a restart.

pub mod local;
pub mod qdrant;
pub mod select;

use std::collections::BTreeMap;

use crate::error::Result;
use crate::types::Chunk;

/// A chunk with its embedding, ready to be stored.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredChunk {
    pub chunk: Chunk,
    pub vector: Vec<f64>,
}

/// A chunk found by a search. Higher scores are closer; the score is a cosine similarity.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub chunk: Chunk,
    pub score: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SearchOptions {
    pub limit: usize,
    pub min_score: f64,
}

/// The operations the engine needs from any store.
pub trait VectorStore {
    /// The hash of every file that has been stored, by path.
    fn file_hashes(&self) -> Result<BTreeMap<String, String>>;
    /// Replaces everything stored for one file. A file without chunks keeps only its hash.
    fn replace_file(&self, path: &str, hash: &str, chunks: &[StoredChunk]) -> Result<()>;
    fn remove_file(&self, path: &str) -> Result<()>;
    fn search(&self, vector: &[f64], options: SearchOptions) -> Result<Vec<SearchHit>>;
    /// Removes everything, including the hashes.
    fn clear(&self) -> Result<()>;
    /// Releases the connection, if the store holds one.
    fn close(&self) -> Result<()> {
        Ok(())
    }
}
