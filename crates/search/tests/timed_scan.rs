//! Timed run on a generated project; it does nothing unless BENCH_ROOT names a folder.
//! Run with: BENCH_ROOT=<folder> cargo test -p yukioshi-search --release --test timed_scan -- --ignored --nocapture

use std::path::Path;
use std::time::Instant;

use yukioshi_search::chunk::chunk_many;
use yukioshi_search::scan::{create_file_filter, list_files, read_indexable};

#[test]
#[ignore = "timed run on a folder named by BENCH_ROOT"]
fn timed_scan_and_chunk() {
    let Some(root) = std::env::var_os("BENCH_ROOT") else {
        return;
    };
    let root = Path::new(&root);
    let started = Instant::now();
    // The filter keeps its listener for its whole life, so the listener is a named value that outlives it.
    let filter_skip = |_: &str| {};
    let filter = create_file_filter(root, None, &filter_skip).expect("filter");
    let list_skip = |_: &str| {};
    let files = list_files(root, &filter, &list_skip).expect("list");
    let read_skip = |_: &str| {};
    let scanned = Instant::now();
    // Reads stay in order on this thread so that skipped files are reported as before; chunking uses several cores.
    let mut texts: Vec<(&str, String)> = Vec::with_capacity(files.len());
    for rel in &files {
        if let Some(text) = read_indexable(root, rel, &read_skip).expect("read") {
            texts.push((rel.as_str(), text));
        }
    }
    let inputs: Vec<(&str, &str)> = texts.iter().map(|(rel, text)| (*rel, text.as_str())).collect();
    let chunked = chunk_many(&inputs).expect("chunk");
    let chunks: usize = chunked.iter().map(Vec::len).sum();
    let chars: usize = texts.iter().map(|(_, text)| text.chars().count()).sum();
    let done = Instant::now();
    println!(
        "{{\"engine\":\"rust\",\"files\":{},\"chunks\":{chunks},\"chars\":{chars},\"scanMs\":{},\"chunkMs\":{},\"totalMs\":{}}}",
        files.len(),
        (scanned - started).as_millis(),
        (done - scanned).as_millis(),
        (done - started).as_millis()
    );
}
