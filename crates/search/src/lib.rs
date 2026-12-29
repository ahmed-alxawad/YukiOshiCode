//! Code search: which files of a project are read, and how they are cut into pieces.
//!
//! This crate is the Rust port of the scanning and chunking half of the TypeScript
//! code search package. The embedding, vector store, engine and file watcher stay in
//! TypeScript for now.
#![forbid(unsafe_code)]

pub mod chunk;
pub mod config;
pub mod error;
pub mod git_excludes;
pub mod grammars;
pub mod graph;
pub mod ignore_rules;
pub mod languages;
pub mod legacy;
pub mod limits;
pub mod paths;
pub mod scan;
pub mod types;

pub use error::{Error, Result};
