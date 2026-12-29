//! Golden test of the engine: the TypeScript engine (tests/golden/engine-make.ts) and this one run the same
//! scenario on 10 made-up projects, against a local embeddings server and a local Qdrant stand-in.
//! The stored entries must match as a set, and the answers must match in order. Results with the same score may
//! come in either order, since files are indexed on several workers.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use common::Sandbox;
use common::fake_http::{FakeHttp, Recorded};
use common::fake_qdrant::FakeQdrant;
use serde::Deserialize;
use serde_json::{Value, json};
use yukioshi_search::embed::{EmbedderConfig, EmbedderOptions, create_embedder};
use yukioshi_search::engine::{CodeSearch, CodeSearchOptions};
use yukioshi_search::store::VectorStore;
use yukioshi_search::store::local::{LocalOptions, open_local_store};
use yukioshi_search::store::qdrant::{QdrantOptions, open_qdrant_store};
use yukioshi_search::types::ProviderName;

const GOLDEN: &str = include_str!("golden/engine.json");
/// The same ten projects, recorded with the LanceDB store of the TypeScript package.
const GOLDEN_LANCE: &str = include_str!("golden/engine-lance.json");
/// The Qdrant fake scores in 64-bit floats, as the TypeScript fake does.
const SCORE_TOLERANCE: f64 = 1e-9;
/// LanceDB and the local store score in 32-bit floats, so their scores differ in the 8th digit.
const FLOAT32_SCORE_TOLERANCE: f64 = 1e-5;

#[derive(Debug, Deserialize)]
struct Golden {
    dimension: usize,
    limit: usize,
    projects: Vec<Project>,
}

#[derive(Debug, Deserialize)]
struct Project {
    name: String,
    extensions: Vec<String>,
    files: BTreeMap<String, String>,
    queries: Vec<String>,
    operations: Vec<Operation>,
    runs: Vec<Run>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
enum Operation {
    Write { path: String, text: String },
    Remove { path: String },
    Rename { from: String, to: String },
}

#[derive(Debug, Deserialize)]
struct Run {
    state: String,
    entries: Vec<Value>,
    /// The hash of every stored file. Only the LanceDB golden records it.
    #[serde(default)]
    hashes: Option<BTreeMap<String, String>>,
    answers: Vec<Answer>,
}

#[derive(Debug, Deserialize)]
struct Answer {
    query: String,
    hits: Vec<Value>,
}

/// The same deterministic vector as the TypeScript fake: integer features of the text.
fn vector_of(text: &str) -> Vec<f64> {
    let count = |ch: char| text.matches(ch).count() as f64;
    vec![
        (text.encode_utf16().count() % 97) as f64,
        count('a'),
        count('e'),
        count('o'),
        count('\n'),
        count('{'),
        count('('),
        1.0,
    ]
}

/// Answers `POST /v1/embeddings` with one vector per input text.
fn embeddings_server() -> FakeHttp {
    FakeHttp::start_with(Arc::new(|request: &Recorded| {
        let inputs =
            request.body.get("input").and_then(Value::as_array).cloned().unwrap_or_default();
        let data: Vec<Value> = inputs
            .iter()
            .enumerate()
            .map(|(index, text)| json!({ "index": index, "embedding": vector_of(text.as_str().unwrap_or("")) }))
            .collect();
        (200, json!({ "data": data }).to_string())
    }))
}

fn write_tree(root: &Path, files: &BTreeMap<String, String>) {
    for (relative, text) in files {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, text).expect("write");
    }
}

fn apply(root: &Path, operations: &[Operation]) {
    for operation in operations {
        match operation {
            Operation::Write { path, text } => {
                write_tree(root, &BTreeMap::from([(path.clone(), text.clone())]))
            }
            Operation::Remove { path } => fs::remove_file(root.join(path)).expect("remove"),
            Operation::Rename { from, to } => {
                fs::rename(root.join(from), root.join(to)).expect("rename")
            }
        }
    }
}

/// The stored entries of the collection, in a fixed order that does not depend on the point ids.
fn entries_of(qdrant: &FakeQdrant, collection: &str) -> Vec<Value> {
    let state = qdrant.state.lock().expect("state");
    let mut entries: Vec<Value> = state
        .collections
        .get(collection)
        .map(|c| c.points.iter().map(|point| point["payload"].clone()).collect())
        .unwrap_or_default();
    entries.sort_by_key(sort_key);
    entries
}

fn sort_key(entry: &Value) -> (String, u64, String) {
    (
        entry["path"].as_str().unwrap_or("").to_string(),
        entry["startLine"].as_u64().unwrap_or(0),
        entry["text"].as_str().unwrap_or("").to_string(),
    )
}

/// Where the engine keeps its vectors: the fake Qdrant server, or one local SQLite file per project.
#[derive(Clone, Copy)]
enum Backend<'a> {
    Qdrant(&'a FakeQdrant),
    Local,
}

struct Engine {
    engine: CodeSearch,
    store: Arc<dyn VectorStore + Send + Sync>,
}

fn start_engine(
    http: &FakeHttp,
    backend: Backend<'_>,
    sandbox: &Sandbox,
    project: &Project,
    dimension: usize,
    limit: usize,
) -> Engine {
    let config = EmbedderConfig {
        provider: ProviderName::OpenaiCompatible,
        model: Some("fake-model".to_string()),
        api_key: None,
        base_url: Some(format!("{}/v1", http.url)),
        specific_provider: None,
        region: None,
        profile: None,
    };
    let embedder: Arc<dyn yukioshi_search::embed::Embedder + Send + Sync> =
        Arc::from(create_embedder(&config, &EmbedderOptions::default()).expect("embedder"));
    let store: Arc<dyn VectorStore + Send + Sync> = match backend {
        Backend::Qdrant(qdrant) => Arc::new(
            open_qdrant_store(&QdrantOptions {
                url: qdrant.url.clone(),
                api_key: None,
                collection: project.name.clone(),
                dimension,
            })
            .expect("store"),
        ),
        Backend::Local => {
            let file = sandbox.home.join(format!("{}.sqlite", project.name));
            Arc::new(
                open_local_store(&LocalOptions::new(file, "fake-model", dimension))
                    .expect("local store"),
            )
        }
    };
    let options = CodeSearchOptions {
        extensions: Some(project.extensions.clone()),
        watch: Some(false),
        retry_delay: Some(std::time::Duration::ZERO),
        min_score: Some(0.0),
        max_results: Some(limit),
        git_env: Some(sandbox.env()),
        ..Default::default()
    };
    let engine = CodeSearch::new(sandbox.root.clone(), embedder, Arc::clone(&store), options)
        .expect("engine");
    Engine { engine, store }
}

/// Runs one full indexing and asks every query. Returns the state and the answers.
fn run_once(engine: &Engine, project: &Project, limit: usize) -> (String, Vec<Answer>) {
    engine.engine.start().expect("start");
    let answers = project
        .queries
        .iter()
        .map(|query| {
            let hits = engine.engine.search(query, limit).expect("search");
            Answer {
                query: query.clone(),
                hits: hits
                    .into_iter()
                    .map(|hit| json!({ "path": hit.chunk.path, "startLine": hit.chunk.start_line, "endLine": hit.chunk.end_line, "text": hit.chunk.text, "score": hit.score }))
                    .collect(),
            }
        })
        .collect();
    let state = format!("{:?}", engine.engine.status().state).to_lowercase();
    (state, answers)
}

/// Compares two hit lists in order, except that neighbours with the same score may be swapped.
fn same_hits(expected: &[Value], actual: &[Value], tolerance: f64) -> bool {
    if expected.len() != actual.len() {
        return false;
    }
    let mut start = 0;
    while start < expected.len() {
        let score = expected[start]["score"].as_f64().unwrap_or(f64::NAN);
        let mut end = start + 1;
        while end < expected.len()
            && (expected[end]["score"].as_f64().unwrap_or(f64::NAN) - score).abs() <= tolerance
        {
            end += 1;
        }
        if !same_group(&expected[start..end], &actual[start..end], tolerance) {
            return false;
        }
        start = end;
    }
    true
}

fn same_group(expected: &[Value], actual: &[Value], tolerance: f64) -> bool {
    let mut left: Vec<String> = expected.iter().map(|hit| hit.to_string()).collect();
    let mut right: Vec<String> = actual.iter().map(|hit| hit.to_string()).collect();
    left.sort();
    right.sort();
    left == right
        || expected.iter().zip(actual).all(|(e, a)| {
            (e["score"].as_f64().unwrap_or(f64::NAN) - a["score"].as_f64().unwrap_or(f64::NAN))
                .abs()
                <= tolerance
                && e["path"] == a["path"]
                && e["startLine"] == a["startLine"]
                && e["endLine"] == a["endLine"]
                && e["text"] == a["text"]
        })
}

/// What one run produced: the state, the stored entries, the answers and the file hashes.
struct Observed<'a> {
    state: &'a str,
    entries: &'a [Value],
    answers: &'a [Answer],
    hashes: &'a BTreeMap<String, String>,
}

fn check_run(
    project: &Project,
    label: &str,
    expected: &Run,
    observed: Observed<'_>,
    tolerance: f64,
) {
    let Observed { state, entries, answers, hashes } = observed;
    assert_eq!(state, expected.state, "{}: state of {label}", project.name);
    let mut want = expected.entries.clone();
    want.sort_by_key(sort_key);
    assert_eq!(entries.len(), want.len(), "{}: stored entries of {label}", project.name);
    for (actual, wanted) in entries.iter().zip(&want) {
        assert_eq!(actual, wanted, "{}: stored entry of {label}", project.name);
    }
    if let Some(wanted) = &expected.hashes {
        assert_eq!(hashes, wanted, "{}: file hashes of {label}", project.name);
    }
    assert_eq!(answers.len(), expected.answers.len(), "{}: answers of {label}", project.name);
    for (actual, wanted) in answers.iter().zip(&expected.answers) {
        assert_eq!(actual.query, wanted.query);
        assert!(
            same_hits(&wanted.hits, &actual.hits, tolerance),
            "{}: answers to {:?} in {label}\nexpected {:?}\nactual {:?}",
            project.name,
            wanted.query,
            wanted.hits,
            actual.hits
        );
    }
}

/// Runs the golden scenario of every project on one backend: first a full index, then after the file changes.
fn check_golden(golden: &Golden, backend: Backend<'_>, http: &FakeHttp, tolerance: f64) {
    assert_eq!(golden.projects.len(), 10);
    for project in &golden.projects {
        let sandbox = Sandbox::new();
        write_tree(&sandbox.root, &project.files);
        let first = start_engine(http, backend, &sandbox, project, golden.dimension, golden.limit);
        let (state, answers) = run_once(&first, project, golden.limit);
        let hashes = first.store.file_hashes().expect("hashes");
        let observed = Observed {
            state: &state,
            entries: &stored_entries(backend, project),
            answers: &answers,
            hashes: &hashes,
        };
        check_run(project, "first run", &project.runs[0], observed, tolerance);
        apply(&sandbox.root, &project.operations);
        let second = start_engine(http, backend, &sandbox, project, golden.dimension, golden.limit);
        let (state, answers) = run_once(&second, project, golden.limit);
        let hashes = second.store.file_hashes().expect("hashes");
        let observed = Observed {
            state: &state,
            entries: &stored_entries(backend, project),
            answers: &answers,
            hashes: &hashes,
        };
        check_run(project, "second run", &project.runs[1], observed, tolerance);
    }
}

/// The Qdrant entries are checked point by point; the local store is checked through its hashes and answers.
fn stored_entries(backend: Backend<'_>, project: &Project) -> Vec<Value> {
    match backend {
        Backend::Qdrant(qdrant) => entries_of(qdrant, &project.name),
        Backend::Local => Vec::new(),
    }
}

#[test]
fn engine_matches_the_typescript_golden_runs_on_ten_projects() {
    let golden: Golden = serde_json::from_str(GOLDEN).expect("golden file");
    let http = embeddings_server();
    let qdrant = FakeQdrant::start();
    check_golden(&golden, Backend::Qdrant(&qdrant), &http, SCORE_TOLERANCE);
}

#[test]
fn local_store_matches_the_lancedb_golden_runs_on_ten_projects() {
    let golden: Golden = serde_json::from_str(GOLDEN_LANCE).expect("golden file");
    let http = embeddings_server();
    check_golden(&golden, Backend::Local, &http, FLOAT32_SCORE_TOLERANCE);
}
