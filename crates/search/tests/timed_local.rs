//! Timed run of the local store: 100,000 vectors of 1,536 numbers, searched with 4 threads.
//! It is ignored in normal runs. Run with:
//! cargo test -p yukioshi-search --release --test timed_local -- --ignored --nocapture
//! The memory numbers come from /proc on Linux; elsewhere they are not printed.

use std::time::Instant;

use yukioshi_search::store::local::{FileWrite, LocalOptions, open_local_store};
use yukioshi_search::store::{SearchOptions, StoredChunk, VectorStore};
use yukioshi_search::types::Chunk;

const ROWS: usize = 100_000;
const DIMENSION: usize = 1_536;
const CHUNKS_PER_FILE: usize = 10;
const FILES_PER_TRANSACTION: usize = 100;
const QUERIES: usize = 20;

/// A fixed generator of made-up vectors, so every run searches the same data.
fn vector(seed: u64) -> Vec<f64> {
    let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..DIMENSION)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((state >> 33) as f64 / (1u64 << 31) as f64) - 0.5
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn resident_mebibytes(field: &str) -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with(field))?;
    let kibibytes: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kibibytes / 1024.0)
}

#[cfg(not(target_os = "linux"))]
fn resident_mebibytes(_field: &str) -> Option<f64> {
    None
}

fn report_memory(label: &str) {
    if let (Some(current), Some(peak)) =
        (resident_mebibytes("VmRSS:"), resident_mebibytes("VmHWM:"))
    {
        println!("{label}: resident {current:.0} MiB, peak {peak:.0} MiB");
    }
}

#[test]
#[ignore = "timed run, about a minute in release"]
fn local_store_searches_100k_vectors_of_1536_numbers() {
    let dir = tempfile::tempdir().expect("temporary folder");
    let target = dir.path().join("index.sqlite");
    let store =
        open_local_store(&LocalOptions::new(&target, "bench-model", DIMENSION)).expect("open");

    let build = Instant::now();
    let files = ROWS / CHUNKS_PER_FILE;
    for first_file in (0..files).step_by(FILES_PER_TRANSACTION) {
        let batch: Vec<(String, Vec<StoredChunk>)> = (first_file
            ..(first_file + FILES_PER_TRANSACTION).min(files))
            .map(|file| {
                let path = format!("src/module_{file}.ts");
                let chunks = (0..CHUNKS_PER_FILE)
                    .map(|slot| {
                        let row = file * CHUNKS_PER_FILE + slot;
                        StoredChunk {
                            chunk: Chunk {
                                path: path.clone(),
                                start_line: slot * 10 + 1,
                                end_line: slot * 10 + 10,
                                text: format!("chunk {row}"),
                            },
                            vector: vector(row as u64),
                        }
                    })
                    .collect();
                (path, chunks)
            })
            .collect();
        let hashes: Vec<String> = batch.iter().map(|(path, _)| format!("hash-{path}")).collect();
        let writes: Vec<FileWrite<'_>> = batch
            .iter()
            .zip(&hashes)
            .map(|((path, chunks), hash)| FileWrite { path, hash, chunks })
            .collect();
        store.write_files(&writes, &[]).expect("write batch");
    }
    let build_seconds = build.elapsed().as_secs_f64();
    let file_bytes = std::fs::metadata(&target).expect("file").len();
    println!(
        "built {ROWS} rows in {build_seconds:.1} s, file {:.1} MiB",
        file_bytes as f64 / (1024.0 * 1024.0)
    );

    let query = vector(999_999_999);
    let options = SearchOptions { limit: 10, min_score: 0.0 };
    let first = Instant::now();
    let first_hits = store.search(&query, options).expect("first search");
    println!("first search (loads the vectors): {:.1} ms", first.elapsed().as_secs_f64() * 1e3);
    report_memory("after first search");

    let mut timings = Vec::with_capacity(QUERIES);
    for seed in 0..QUERIES as u64 {
        let query = vector(1_000_000_000 + seed);
        let started = Instant::now();
        let hits = store.search(&query, options).expect("search");
        timings.push(started.elapsed().as_secs_f64() * 1e3);
        assert_eq!(hits.len(), 10);
    }
    timings.sort_by(f64::total_cmp);
    println!(
        "search over {ROWS} x {DIMENSION} floats, limit 10, 4 threads: median {:.1} ms, worst {:.1} ms",
        timings[QUERIES / 2],
        timings[QUERIES - 1]
    );
    assert_eq!(first_hits.len(), 10);
    report_memory("after searches");
}
