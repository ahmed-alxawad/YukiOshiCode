//! Timed run on a generated project; it does nothing unless BENCH_ROOT names a folder.
//! Run with: BENCH_ROOT=<folder> cargo test -p yukioshi-search --release --test timed_scan -- --ignored --nocapture

use std::path::Path;
use std::time::Instant;

use yukioshi_search::chunk::chunk_file;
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
    let mut chunks = 0usize;
    let mut chars = 0usize;
    for rel in &files {
        let Some(text) = read_indexable(root, rel, &read_skip).expect("read") else {
            continue;
        };
        chars += text.chars().count();
        chunks += chunk_file(rel, &text).expect("chunk").len();
    }
    let done = Instant::now();
    println!(
        "{{\"engine\":\"rust\",\"files\":{},\"chunks\":{chunks},\"chars\":{chars},\"scanMs\":{},\"chunkMs\":{},\"totalMs\":{}}}",
        files.len(),
        (scanned - started).as_millis(),
        (done - scanned).as_millis(),
        (done - started).as_millis()
    );
}
