//! Golden test of the export: tests/golden/export/index.sqlite was written by the TypeScript store (LanceDB data
//! moved by exportLanceToLocal), and answers.json holds the LanceDB answers to fixed queries. The Rust local store
//! must read the same file and give the same hits, in the same order, with the same scores.
//! Hits whose scores are equal within a tie group may come in either order, since LanceDB orders ties arbitrarily.

use std::collections::BTreeMap;
use std::fs;

use serde::Deserialize;
use yukioshi_search::store::local::{LocalOptions, open_local_store};
use yukioshi_search::store::{SearchOptions, VectorStore};

const ANSWERS: &str = include_str!("golden/export/answers.json");
const INDEX: &[u8] = include_bytes!("golden/export/index.sqlite");
const SCORE_TOLERANCE: f64 = 1e-5;

#[derive(Debug, Deserialize)]
struct Golden {
    model: String,
    dimension: usize,
    files: BTreeMap<String, GoldenFile>,
    answers: Vec<Answer>,
}

#[derive(Debug, Deserialize)]
struct GoldenFile {
    hash: String,
}

#[derive(Debug, Deserialize)]
struct Answer {
    name: String,
    vector: Vec<f64>,
    limit: usize,
    #[serde(rename = "minScore")]
    min_score: f64,
    hits: Vec<GoldenHit>,
}

#[derive(Debug, Deserialize)]
struct GoldenHit {
    path: String,
    #[serde(rename = "startLine")]
    start_line: usize,
    #[serde(rename = "endLine")]
    end_line: usize,
    text: String,
    score: f64,
}

/// Opens a copy of the golden file, so the committed bytes are never changed.
fn open_copy(golden: &Golden) -> (tempfile::TempDir, yukioshi_search::store::local::LocalStore) {
    let dir = tempfile::tempdir().expect("temporary folder");
    let target = dir.path().join("index.sqlite");
    fs::write(&target, INDEX).expect("copy of the golden file");
    let store =
        open_local_store(&LocalOptions::new(&target, golden.model.clone(), golden.dimension))
            .expect("open");
    (dir, store)
}

#[test]
fn file_hashes_match_the_typescript_index() {
    let golden: Golden = serde_json::from_str(ANSWERS).expect("answers.json");
    let (_dir, store) = open_copy(&golden);

    let hashes = store.file_hashes().expect("hashes");

    let expected: BTreeMap<String, String> =
        golden.files.into_iter().map(|(path, file)| (path, file.hash)).collect();
    assert_eq!(hashes, expected);
}

#[test]
fn hits_match_the_typescript_answers() {
    let golden: Golden = serde_json::from_str(ANSWERS).expect("answers.json");
    let (_dir, store) = open_copy(&golden);
    let mut checked = 0;

    for answer in &golden.answers {
        let hits = store
            .search(
                &answer.vector,
                SearchOptions { limit: answer.limit, min_score: answer.min_score },
            )
            .expect("search");

        assert_eq!(hits.len(), answer.hits.len(), "{}: number of hits", answer.name);
        assert_same_groups(&answer.name, &hits, &answer.hits);
        checked += hits.len();
    }
    assert_eq!(checked, 5 + 5 + 1 + 25 + 4);
}

/// Scores must agree one by one. Within a run of equal scores, the same hits must be present in any order.
fn assert_same_groups(
    name: &str,
    hits: &[yukioshi_search::store::SearchHit],
    expected: &[GoldenHit],
) {
    let mut start = 0;
    while start < expected.len() {
        let mut end = start + 1;
        while end < expected.len()
            && (expected[end].score - expected[start].score).abs() <= SCORE_TOLERANCE
        {
            end += 1;
        }
        let mut got: Vec<(String, usize)> = Vec::new();
        let mut want: Vec<(String, usize)> = Vec::new();
        for index in start..end {
            let hit = &hits[index];
            let golden = &expected[index];
            assert!(
                (hit.score - golden.score).abs() <= SCORE_TOLERANCE,
                "{name}: score at {index} is {} but LanceDB gave {}",
                hit.score,
                golden.score
            );
            assert_eq!(hit.chunk.end_line, golden.end_line, "{name}: end line at {index}");
            assert_eq!(hit.chunk.text, golden.text, "{name}: text at {index}");
            got.push((hit.chunk.path.clone(), hit.chunk.start_line));
            want.push((golden.path.clone(), golden.start_line));
        }
        got.sort();
        want.sort();
        assert_eq!(
            got,
            want,
            "{name}: hits with scores {}..{}",
            expected[start].score,
            expected[end - 1].score
        );
        start = end;
    }
}
