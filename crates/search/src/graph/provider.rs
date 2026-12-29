//! The provider interface and the providers that do not read Graphify files: null, local and the fallback between them.
//! Every answer is a retrieval signal; callers must read the files again before they edit.

use serde::{Deserialize, Serialize};

use super::store::GraphStore;
use super::{ImportantFile, Neighbor, Relation, Symbol, SymbolKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderName {
    Graphify,
    Local,
    None,
}

impl ProviderName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Graphify => "graphify",
            Self::Local => "local",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub provider: ProviderName,
    pub available: bool,
    pub fresh: bool,
    /// Build time as text; a Graphify graph gives its file time in ISO 8601 UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub built_at: Option<String>,
    pub node_count: usize,
    pub edge_count: usize,
    pub message: String,
    pub degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_installed: Option<bool>,
}

impl Status {
    /// The status of a provider that has nothing: used by the null provider and as the empty answer.
    pub fn empty(provider: ProviderName, message: &str) -> Self {
        Self {
            provider,
            available: false,
            fresh: false,
            built_at: None,
            node_count: 0,
            edge_count: 0,
            message: message.to_string(),
            degraded: false,
            not_installed: None,
        }
    }
}

/// The queries every provider answers. Each one returns empty results when there is no graph.
pub trait CodeGraphProvider {
    fn name(&self) -> ProviderName;
    fn status(&mut self) -> Status;
    fn refresh(&mut self) -> Status;
    fn find_symbols(&mut self, text: &str, limit: usize) -> Vec<Symbol>;
    fn neighbors(&mut self, path: &str, depth: usize, limit: usize) -> Vec<Neighbor>;
    fn path(&mut self, from: &str, to: &str) -> Option<Vec<String>>;
    fn important_files(&mut self, limit: usize) -> Vec<ImportantFile>;
}

pub const DEFAULT_DISABLED_REASON: &str = "Code graph is disabled; using text search only.";

/// The provider used when the graph is switched off: it answers nothing and says so.
pub struct NullProvider {
    reason: String,
}

impl Default for NullProvider {
    fn default() -> Self {
        Self { reason: DEFAULT_DISABLED_REASON.to_string() }
    }
}

impl CodeGraphProvider for NullProvider {
    fn name(&self) -> ProviderName {
        ProviderName::None
    }
    fn status(&mut self) -> Status {
        Status::empty(ProviderName::None, &self.reason)
    }
    fn refresh(&mut self) -> Status {
        self.status()
    }
    fn find_symbols(&mut self, _text: &str, _limit: usize) -> Vec<Symbol> {
        Vec::new()
    }
    fn neighbors(&mut self, _path: &str, _depth: usize, _limit: usize) -> Vec<Neighbor> {
        Vec::new()
    }
    fn path(&mut self, _from: &str, _to: &str) -> Option<Vec<String>> {
        None
    }
    fn important_files(&mut self, _limit: usize) -> Vec<ImportantFile> {
        Vec::new()
    }
}

/// One file of a source: what it imports, the symbols it defines and the files it tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalGraphFile {
    pub path: String,
    pub imports: Vec<String>,
    pub symbols: Vec<LocalSymbol>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSymbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: usize,
    pub exported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalGraphSource {
    pub files: Vec<LocalGraphFile>,
    pub built_at: String,
}

/// Builds the graph from files that were read already. Nothing is read from disk here.
pub struct LocalSymbolGraphProvider {
    store: GraphStore,
    built_at: Option<String>,
    stale: bool,
    loader: Option<Box<dyn FnMut() -> Result<LocalGraphSource, String>>>,
}

impl Default for LocalSymbolGraphProvider {
    fn default() -> Self {
        Self { store: GraphStore::new(), built_at: None, stale: false, loader: None }
    }
}

impl LocalSymbolGraphProvider {
    /// A provider whose `refresh` calls `loader` to get a new source.
    pub fn with_loader(loader: impl FnMut() -> Result<LocalGraphSource, String> + 'static) -> Self {
        Self { loader: Some(Box::new(loader)), ..Self::default() }
    }

    /// Replaces the graph with one built from `source`. The symbols keep the file they came from.
    pub fn load(&mut self, source: &LocalGraphSource) {
        let mut store = GraphStore::new();
        for file in &source.files {
            store.add_file(&file.path);
            for target in &file.imports {
                store.add_edge(&file.path, target, Relation::Imports);
            }
            for target in file.tests.iter().flatten() {
                store.add_edge(&file.path, target, Relation::Tests);
            }
            for symbol in &file.symbols {
                store.add_symbol(Symbol {
                    name: symbol.name.clone(),
                    kind: symbol.kind,
                    path: file.path.clone(),
                    line: Some(symbol.line),
                    exported: Some(symbol.exported),
                });
            }
        }
        self.store = store;
        self.built_at = Some(source.built_at.clone());
        self.stale = false;
    }

    /// Marks the graph as older than the workspace; the next status reports it as not fresh.
    pub fn mark_stale(&mut self) {
        self.stale = true;
    }

    pub fn store(&self) -> &GraphStore {
        &self.store
    }
}

impl CodeGraphProvider for LocalSymbolGraphProvider {
    fn name(&self) -> ProviderName {
        ProviderName::Local
    }

    fn status(&mut self) -> Status {
        let available = self.built_at.is_some();
        let message = if available {
            format!(
                "Local symbol graph: {} files, {} links.",
                self.store.node_count(),
                self.store.edge_count()
            )
        } else {
            "Local symbol graph has not been built yet.".to_string()
        };
        Status {
            provider: ProviderName::Local,
            available,
            fresh: available && !self.stale,
            built_at: self.built_at.clone(),
            node_count: self.store.node_count(),
            edge_count: self.store.edge_count(),
            message,
            degraded: false,
            not_installed: None,
        }
    }

    fn refresh(&mut self) -> Status {
        // A loader that fails keeps the graph that was loaded before; the TypeScript version throws instead.
        if let Some(Ok(source)) = self.loader.as_mut().map(|loader| loader()) {
            self.load(&source);
        }
        self.status()
    }

    fn find_symbols(&mut self, text: &str, limit: usize) -> Vec<Symbol> {
        self.store.find_symbols(text, limit)
    }

    fn neighbors(&mut self, path: &str, depth: usize, limit: usize) -> Vec<Neighbor> {
        self.store.neighbors(path, depth, limit)
    }

    fn path(&mut self, from: &str, to: &str) -> Option<Vec<String>> {
        self.store.shortest_path(from, to, 8)
    }

    fn important_files(&mut self, limit: usize) -> Vec<ImportantFile> {
        self.store.important_files(limit)
    }
}
