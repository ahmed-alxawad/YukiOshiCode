//! Port of packages/code-graph/test/code-graph.test.ts.

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use yukioshi_search::graph::fallback::FallbackProvider;
use yukioshi_search::graph::graphify::{GraphifyConfig, GraphifyProvider};
use yukioshi_search::graph::provider::{
    CodeGraphProvider, LocalGraphFile, LocalGraphSource, LocalSymbol, LocalSymbolGraphProvider,
    NullProvider, ProviderName,
};
use yukioshi_search::graph::{Relation, SymbolKind};

fn symbol(name: &str, kind: SymbolKind, line: usize, exported: bool) -> LocalSymbol {
    LocalSymbol { name: name.to_string(), kind, line, exported }
}

fn files() -> Vec<LocalGraphFile> {
    vec![
        LocalGraphFile {
            path: "src/auth/login.ts".into(),
            imports: vec!["src/users/repository.ts".into()],
            symbols: vec![symbol("login", SymbolKind::Function, 3, true)],
            tests: None,
        },
        LocalGraphFile {
            path: "src/users/repository.ts".into(),
            imports: vec!["src/db/client.ts".into()],
            symbols: vec![symbol("UserRepository", SymbolKind::Class, 1, true)],
            tests: None,
        },
        LocalGraphFile {
            path: "src/db/client.ts".into(),
            imports: vec![],
            symbols: vec![symbol("connect", SymbolKind::Function, 1, true)],
            tests: None,
        },
        LocalGraphFile {
            path: "test/login.test.ts".into(),
            imports: vec!["src/auth/login.ts".into()],
            symbols: vec![],
            tests: Some(vec!["src/auth/login.ts".into()]),
        },
    ]
}

fn local_provider() -> LocalSymbolGraphProvider {
    let mut provider = LocalSymbolGraphProvider::default();
    provider.load(&LocalGraphSource { files: files(), built_at: "now".into() });
    provider
}

#[test]
fn local_provider_exposes_structural_retrieval_signals() {
    let mut provider = local_provider();
    assert!(provider.status().available);
    assert_eq!(provider.find_symbols("login", 20)[0].path, "src/auth/login.ts");
    let neighbors = provider.neighbors("src/auth/login.ts", 2, 20);
    assert!(neighbors.iter().any(|n| n.path == "src/db/client.ts" && n.distance == 2));
    assert_eq!(
        provider.path("test/login.test.ts", "src/db/client.ts"),
        Some(vec![
            "test/login.test.ts".to_string(),
            "src/auth/login.ts".to_string(),
            "src/users/repository.ts".to_string(),
            "src/db/client.ts".to_string(),
        ])
    );
    assert_eq!(provider.important_files(1)[0].path, "src/auth/login.ts");
    assert_eq!(provider.neighbors("test/login.test.ts", 1, 20)[0].relation, Relation::Imports);
}

#[test]
fn graphify_loads_node_link_json_and_rejects_traversal_paths() {
    let root = tempfile::tempdir().expect("temporary folder");
    fs::create_dir_all(root.path().join("graphify-out")).expect("folder");
    let document = json!({
        "nodes": [
            { "id": "a", "label": "a.ts", "type": "module", "source_file": "src/a.ts" },
            { "id": "b", "label": "b", "type": "function", "source_file": "src/b.ts", "line": 2 },
            { "id": "evil", "label": "secret", "source_file": "../../etc/passwd" }
        ],
        "links": [
            { "source": "a", "target": "b", "relation": "imports" },
            { "source": "a", "target": "evil", "relation": "imports" }
        ]
    });
    fs::write(root.path().join("graphify-out").join("graph.json"), document.to_string())
        .expect("graph file");
    let mut provider = GraphifyProvider::new(GraphifyConfig {
        workspace_root: root.path().into(),
        ..Default::default()
    });
    assert!(provider.status().available);
    assert!(provider.find_symbols("secret", 20).is_empty());
    assert_eq!(provider.neighbors("src/a.ts", 1, 20)[0].path, "src/b.ts");
    let now_ms =
        SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_secs_f64() * 1000.0;
    provider.note_workspace_change(now_ms + 1000.0);
    assert!(!provider.status().fresh);
}

#[test]
fn fallback_reports_explicit_degradation_while_preserving_local_answers() {
    let missing = GraphifyProvider::new(GraphifyConfig {
        workspace_root: "/nonexistent-code-graph-root".into(),
        ..Default::default()
    });
    let mut provider = FallbackProvider::new(Box::new(missing), Box::new(local_provider()), true);
    assert_eq!(provider.find_symbols("login", 20)[0].name, "login");
    let status = provider.status();
    assert_eq!(status.provider, ProviderName::Local);
    assert!(status.degraded);
}

#[test]
fn null_provider_is_safe_when_graph_retrieval_is_disabled() {
    let mut provider = NullProvider::default();
    assert!(!provider.status().available);
    assert!(provider.find_symbols("anything", 20).is_empty());
    assert_eq!(provider.path("a", "b"), None);
}
