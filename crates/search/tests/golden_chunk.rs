//! Compares the splitter with golden/chunk.json, made by golden/make.ts from the TypeScript splitter.
//! The pieces must match in path, start line, end line and text.

use serde::Deserialize;
use yukioshi_search::chunk::chunk_file;
use yukioshi_search::types::Chunk;

#[derive(Deserialize)]
struct Golden {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    path: String,
    text: String,
    chunks: Vec<Chunk>,
}

#[test]
fn golden_sources_split_like_the_typescript_splitter() {
    let golden: Golden =
        serde_json::from_str(include_str!("golden/chunk.json")).expect("golden file");
    assert!(golden.cases.len() >= 100, "the golden set must hold at least 100 source files");
    let mut failures = Vec::new();
    for case in &golden.cases {
        let got = chunk_file(&case.path, &case.text).expect("chunk");
        if got != case.chunks {
            let first = got.iter().zip(&case.chunks).position(|(a, b)| a != b);
            let detail = match first {
                Some(i) => format!(
                    "first difference at piece {i}: made lines {}-{}, expected lines {}-{}",
                    got[i].start_line,
                    got[i].end_line,
                    case.chunks[i].start_line,
                    case.chunks[i].end_line
                ),
                None => "piece counts differ".to_string(),
            };
            failures.push(format!(
                "{} ({} pieces expected, {} made; {detail})",
                case.path,
                case.chunks.len(),
                got.len()
            ));
        }
    }
    assert!(failures.is_empty(), "files that differ: {failures:#?}");
}
