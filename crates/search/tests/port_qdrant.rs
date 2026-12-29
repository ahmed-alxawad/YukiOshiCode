//! Port of the Qdrant store tests in packages/code-search/test/store.test.ts, against a local fake server.

mod common;

use common::fake_qdrant::FakeQdrant;
use yukioshi_search::error::Error;
use yukioshi_search::store::qdrant::{QdrantOptions, encode_uri_component, open_qdrant_store};
use yukioshi_search::store::{SearchOptions, StoredChunk, VectorStore};
use yukioshi_search::types::Chunk;

const DIM: usize = 3;

fn chunk(path: &str, start_line: usize, vector: Vec<f64>) -> StoredChunk {
    StoredChunk {
        chunk: Chunk {
            path: path.to_string(),
            start_line,
            end_line: start_line + 1,
            text: format!("{path}:{start_line}"),
        },
        vector,
    }
}

fn options(url: &str, dimension: usize) -> QdrantOptions {
    QdrantOptions {
        url: url.to_string(),
        api_key: Some("key".to_string()),
        collection: "code".to_string(),
        dimension,
    }
}

fn open(fake: &FakeQdrant, dimension: usize) -> Box<dyn VectorStore> {
    Box::new(open_qdrant_store(&options(&fake.url, dimension)).expect("open"))
}

#[test]
fn creates_the_collection_and_searches_with_a_score_threshold() {
    let fake = FakeQdrant::start();
    let store = open(&fake, DIM);
    store.replace_file("a.ts", "h1", &[chunk("a.ts", 1, vec![1.0, 0.0, 0.0])]).expect("a");
    store.replace_file("b.ts", "h2", &[chunk("b.ts", 1, vec![0.0, 1.0, 0.0])]).expect("b");

    let hits =
        store.search(&[1.0, 0.0, 0.0], SearchOptions { limit: 5, min_score: 0.5 }).expect("search");

    let state = fake.state.lock().expect("state");
    assert_eq!(state.collections.get("code").map(|c| c.size), Some(DIM as u64));
    drop(state);
    let paths: Vec<&str> = hits.iter().map(|hit| hit.chunk.path.as_str()).collect();
    assert_eq!(paths, ["a.ts"]);
    assert!((hits[0].score - 1.0).abs() < 1e-5);
}

#[test]
fn recreates_the_collection_when_the_dimension_differs() {
    let fake = FakeQdrant::start();
    let first = open(&fake, DIM);
    first.replace_file("a.ts", "h1", &[chunk("a.ts", 1, vec![1.0, 0.0, 0.0])]).expect("write");

    let second = open(&fake, 2);

    assert_eq!(fake.state.lock().expect("state").collections.get("code").map(|c| c.size), Some(2));
    assert!(second.file_hashes().expect("hashes").is_empty());
}

#[test]
fn reads_file_hashes_back_and_removes_a_file_by_path() {
    let fake = FakeQdrant::start();
    let store = open(&fake, DIM);
    store
        .replace_file(
            "a.ts",
            "h1",
            &[chunk("a.ts", 1, vec![1.0, 0.0, 0.0]), chunk("a.ts", 3, vec![1.0, 0.0, 0.0])],
        )
        .expect("a");
    store.replace_file("b.ts", "h2", &[chunk("b.ts", 1, vec![0.0, 1.0, 0.0])]).expect("b");
    store.remove_file("a.ts").expect("remove");

    let hashes: Vec<(String, String)> = store.file_hashes().expect("hashes").into_iter().collect();
    assert_eq!(hashes, [("b.ts".to_string(), "h2".to_string())]);
}

#[test]
fn a_file_with_no_chunks_keeps_its_hash_but_never_appears_in_search() {
    let fake = FakeQdrant::start();
    let store = open(&fake, DIM);
    store.replace_file("empty.ts", "h-empty", &[]).expect("write");

    assert_eq!(
        store.file_hashes().expect("hashes").get("empty.ts").map(String::as_str),
        Some("h-empty")
    );
    let hits = store
        .search(&[1.0, 0.0, 0.0], SearchOptions { limit: 5, min_score: -1.0 })
        .expect("search");
    assert!(hits.is_empty());
}

#[test]
fn clear_empties_the_collection() {
    let fake = FakeQdrant::start();
    let store = open(&fake, DIM);
    store.replace_file("a.ts", "h1", &[chunk("a.ts", 1, vec![1.0, 0.0, 0.0])]).expect("write");
    store.clear().expect("clear");

    assert!(store.file_hashes().expect("hashes").is_empty());
}

#[test]
fn reports_a_clear_error_when_the_server_cannot_be_reached() {
    // A port that was just released has nothing listening on it.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", closed.local_addr().expect("address"));
    drop(closed);

    let error = match open_qdrant_store(&options(&url, DIM)) {
        Ok(_) => panic!("opening a closed port must fail"),
        Err(error) => error,
    };

    assert_eq!(error.to_string(), format!("Failed to connect to Qdrant at {url}"));
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn sends_the_api_key_with_every_request() {
    let fake = FakeQdrant::start();
    let _store = open(&fake, DIM);

    let state = fake.state.lock().expect("state");
    assert!(!state.calls.is_empty());
    assert!(state.calls.iter().all(|(_, _, key)| key.as_deref() == Some("key")));
}

#[test]
fn encodes_collection_names_like_encode_uri_component() {
    assert_eq!(encode_uri_component("code"), "code");
    assert_eq!(encode_uri_component("my code/é"), "my%20code%2F%C3%A9");
    assert_eq!(encode_uri_component("a-b_c.d!~*'()"), "a-b_c.d!~*'()");
}

#[test]
fn an_error_text_matches_the_typescript_form() {
    let error = Error::QdrantStatus {
        method: "PUT",
        path: "/collections/code/points?wait=true".to_string(),
        status: 500,
        detail: "boom".to_string(),
    };
    assert_eq!(
        error.to_string(),
        "Qdrant PUT /collections/code/points?wait=true failed with 500: boom"
    );
}
