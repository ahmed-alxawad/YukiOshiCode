//! Code search: which files of a project are read, and how they are cut into pieces.
//!
//! This crate is the Rust port of the TypeScript code search package: scanning, chunking,
//! the graph, the vector stores (Qdrant and the local SQLite store) and the embedding providers.
//! The LanceDB store is replaced by the local store, which needs no native library.
#![forbid(unsafe_code)]

pub mod child_env;
pub mod chunk;
pub mod config;
pub mod embed;
pub mod engine;
pub mod error;
pub mod git_excludes;
pub mod grammars;
pub mod graph;
pub mod ignore_rules;
pub mod languages;
pub mod legacy;
pub mod limits;
pub mod net;
pub mod parallel;
pub mod paths;
pub mod scan;
pub mod store;
pub mod types;
pub mod watch;

pub use error::{Error, Result};
