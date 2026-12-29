//! The code graph: symbols and the links between files, with neighbour, path and ranking queries.
//! This is the Rust port of packages/code-graph. Sources come in as `LocalGraphFile` records or as a Graphify
//! node-link document; the graph is built from them the same way the TypeScript package builds it.

pub mod collate;
pub mod fallback;
pub mod graphify;
pub mod provider;
pub mod store;

use serde::{Deserialize, Serialize};

/// The kinds of symbol. Kept as the TypeScript names, so results can be compared one to one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Function,
    Class,
    Interface,
    Type,
    Variable,
    Method,
    Module,
    Enum,
    Other,
}

/// The relations between two files. Each edge has an inverse, see `store`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Relation {
    Imports,
    ImportedBy,
    Calls,
    CalledBy,
    Tests,
    TestedBy,
    Contains,
    Related,
}

/// A symbol in a file. `line` and `exported` are optional, as in the TypeScript type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported: Option<bool>,
}

/// A file reached from another one. `via` is the file the walk came through, for distances above one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Neighbor {
    pub path: String,
    pub relation: Relation,
    pub distance: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// A file with its number of links. This is a retrieval signal, not a judgement of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportantFile {
    pub path: String,
    pub score: usize,
}
