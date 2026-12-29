//! Compares the code graph with golden/graph.json, made by golden/graph-make.ts from the TypeScript packages/code-graph.
//! Symbols, edges, neighbour order, paths and rankings must be equal for 20 made-up projects, half of them with a
//! Graphify document as well.

use serde_json::{Value, json};
use yukioshi_search::graph::graphify::map_graphify_graph;
use yukioshi_search::graph::provider::{
    CodeGraphProvider, LocalGraphFile, LocalGraphSource, LocalSymbolGraphProvider,
};
use yukioshi_search::graph::store::GraphStore;

/// The same queries, in the same order and with the same limits, as the TypeScript generator.
fn snapshot(store: &GraphStore, queries: &Value) -> Value {
    let find: Vec<Value> = queries["texts"]
        .as_array()
        .expect("texts")
        .iter()
        .map(|text| json!({ "text": text, "out": store.find_symbols(text.as_str().expect("text"), 20) }))
        .collect();
    let neighbors: Vec<Value> = queries["neighbors"]
        .as_array()
        .expect("neighbors")
        .iter()
        .map(|q| {
            let path = q["path"].as_str().expect("path");
            let depth = q["depth"].as_u64().expect("depth") as usize;
            let limit = q["limit"].as_u64().expect("limit") as usize;
            json!({ "path": path, "depth": depth, "limit": limit, "out": store.neighbors(path, depth, limit) })
        })
        .collect();
    let paths: Vec<Value> = queries["paths"]
        .as_array()
        .expect("paths")
        .iter()
        .map(|pair| {
            let from = pair[0].as_str().expect("from");
            let to = pair[1].as_str().expect("to");
            json!({ "from": from, "to": to, "out": store.shortest_path(from, to, 8) })
        })
        .collect();
    let important = queries["important"].as_u64().expect("important") as usize;
    json!({
        "nodeCount": store.node_count(),
        "edgeCount": store.edge_count(),
        "findSymbols": find,
        "neighbors": neighbors,
        "paths": paths,
        "importantFiles": store.important_files(important),
    })
}

fn local_source(project: &Value) -> LocalGraphSource {
    let files: Vec<LocalGraphFile> =
        serde_json::from_value(project["files"].clone()).expect("files");
    LocalGraphSource { files, built_at: project["builtAt"].as_str().expect("builtAt").to_string() }
}

#[test]
fn golden_projects_match_the_typescript_code_graph() {
    let golden: Value =
        serde_json::from_str(include_str!("golden/graph.json")).expect("golden file");
    let projects = golden["projects"].as_array().expect("projects");
    assert!(projects.len() >= 20, "the golden set must hold at least 20 projects");
    let files: usize = projects.iter().map(|p| p["files"].as_array().map_or(0, Vec::len)).sum();
    assert!(files >= 60, "the golden set must hold at least 60 source files, has {files}");

    let mut failures = Vec::new();
    for project in projects {
        let id = project["id"].as_u64().expect("id");
        let mut local = LocalSymbolGraphProvider::default();
        local.load(&local_source(project));
        let status = local.status();
        let expected_status = &project["status"];
        if status.available != expected_status["available"].as_bool().expect("available")
            || status.fresh != expected_status["fresh"].as_bool().expect("fresh")
            || status.node_count
                != expected_status["nodeCount"].as_u64().expect("nodeCount") as usize
            || status.edge_count
                != expected_status["edgeCount"].as_u64().expect("edgeCount") as usize
            || status.message != expected_status["message"].as_str().expect("message")
        {
            failures.push(format!("project {id}: status differs"));
        }
        let got_local = snapshot(local.store(), &project["queries"]);
        if got_local != project["local"] {
            failures.push(format!("project {id}: local graph differs"));
        }
        if let Some(graphify) = project["graphify"].as_object() {
            let store = map_graphify_graph(&graphify["document"], "/work/root");
            let got = snapshot(&store, &project["queries"]);
            // The golden object also stores the input document; only the answers are compared.
            let mut want = project["graphify"].clone();
            want.as_object_mut().expect("object").remove("document");
            if got != want {
                let field = [
                    "nodeCount",
                    "edgeCount",
                    "findSymbols",
                    "neighbors",
                    "paths",
                    "importantFiles",
                ]
                .into_iter()
                .find(|key| got[*key] != want[*key])
                .unwrap_or("unknown");
                failures.push(format!("project {id}: Graphify graph differs in {field}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
