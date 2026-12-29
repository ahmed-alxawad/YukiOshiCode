//! Port of the LanceDB store tests in packages/code-search/test/store.test.ts, plus the safety rules of the
//! local store: damaged files are set aside, foreign files are refused, writes are all-or-nothing, and two
//! connections to one file see each other's writes.

use std::fs;
use std::path::{Path, PathBuf};

use yukioshi_search::store::local::{FileWrite, LocalOptions, open_local_store};
use yukioshi_search::store::{SearchOptions, StoredChunk, VectorStore};
use yukioshi_search::types::Chunk;

const DIM: usize = 3;

fn chunk(path: &str, start_line: usize, vector: [f64; 3], text: Option<&str>) -> StoredChunk {
    StoredChunk {
        chunk: Chunk {
            path: path.to_string(),
            start_line,
            end_line: start_line + 1,
            text: text.map(str::to_string).unwrap_or_else(|| format!("{path}:{start_line}")),
        },
        vector: vector.to_vec(),
    }
}

fn options(directory: &Path, model: &str, dimension: usize) -> LocalOptions {
    LocalOptions::new(directory.join("db").join("index.sqlite"), model, dimension)
}

fn open(directory: &Path) -> yukioshi_search::store::local::LocalStore {
    open_local_store(&options(directory, "m1", DIM)).expect("open")
}

fn all(limit: usize) -> SearchOptions {
    SearchOptions { limit, min_score: 0.0 }
}

#[test]
fn rebuilds_after_a_damaged_file_instead_of_failing_to_open() {
    let dir = tempfile::tempdir().expect("dir");
    let first = open(dir.path());
    first.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");
    let path = first.path().to_path_buf();
    first.close().expect("close");
    fs::write(&path, b"this is not a database, it is damaged").expect("damage");

    let second = open(dir.path());

    assert!(second.file_hashes().expect("hashes").is_empty());
    assert!(second.search(&[1.0, 0.0, 0.0], all(5)).expect("search").is_empty());
    let notice = second.notice().expect("a notice about the set-aside file");
    assert!(notice.contains("damaged") && notice.contains(".damaged-"), "notice was: {notice}");
    let set_aside: Vec<PathBuf> = fs::read_dir(path.parent().expect("folder"))
        .expect("list")
        .map(|entry| entry.expect("entry").path())
        .filter(|candidate| candidate.to_string_lossy().contains(".damaged-"))
        .collect();
    assert_eq!(set_aside.len(), 1, "the damaged file is kept beside the new one");
}

#[test]
fn refuses_a_database_of_another_format_and_leaves_it_alone() {
    let dir = tempfile::tempdir().expect("dir");
    let target = dir.path().join("other.sqlite");
    {
        let connection = rusqlite::Connection::open(&target).expect("open");
        connection.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); INSERT INTO meta VALUES ('format', 'someone-else');").expect("write");
    }
    let before = fs::read(&target).expect("bytes");

    let result = open_local_store(&LocalOptions::new(&target, "m1", DIM));

    assert!(matches!(result, Err(yukioshi_search::Error::NotAnIndex { .. })));
    assert_eq!(fs::read(&target).expect("bytes"), before);
}

#[test]
fn searches_by_cosine_similarity_and_filters_by_minimum_score() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("a");
    store.replace_file("b.ts", "h2", &[chunk("b.ts", 1, [0.0, 1.0, 0.0], None)]).expect("b");

    let hits =
        store.search(&[1.0, 0.0, 0.0], SearchOptions { limit: 5, min_score: 0.5 }).expect("search");

    let paths: Vec<&str> = hits.iter().map(|hit| hit.chunk.path.as_str()).collect();
    assert_eq!(paths, ["a.ts"]);
    assert!((hits[0].score - 1.0).abs() < 1e-5);
}

#[test]
fn keeps_data_and_file_hashes_across_reopen() {
    let dir = tempfile::tempdir().expect("dir");
    let first = open(dir.path());
    first.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");
    first.close().expect("close");

    let second = open(dir.path());

    assert_eq!(second.file_hashes().expect("hashes").get("a.ts").map(String::as_str), Some("h1"));
    assert_eq!(second.search(&[1.0, 0.0, 0.0], all(5)).expect("search").len(), 1);
}

#[test]
fn clears_the_index_when_the_model_or_dimension_changes() {
    let dir = tempfile::tempdir().expect("dir");
    let first = open_local_store(&options(dir.path(), "m1", DIM)).expect("open");
    first.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");
    first.close().expect("close");

    let other_model = open_local_store(&options(dir.path(), "m2", DIM)).expect("open");

    assert!(other_model.file_hashes().expect("hashes").is_empty());
    assert!(other_model.search(&[1.0, 0.0, 0.0], all(5)).expect("search").is_empty());
}

#[test]
fn remembers_the_hash_of_a_file_that_has_no_chunks() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store.replace_file("empty.ts", "h-empty", &[]).expect("write");

    assert_eq!(
        store.file_hashes().expect("hashes").get("empty.ts").map(String::as_str),
        Some("h-empty")
    );
    assert!(store.search(&[1.0, 0.0, 0.0], all(5)).expect("search").is_empty());
}

#[test]
fn replaces_and_removes_a_file_rows_including_quotes_in_paths() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    let path = "it's/a.ts";
    store
        .replace_file(
            path,
            "h1",
            &[chunk(path, 1, [1.0, 0.0, 0.0], None), chunk(path, 5, [1.0, 0.0, 0.0], None)],
        )
        .expect("first");
    store.replace_file(path, "h2", &[chunk(path, 9, [1.0, 0.0, 0.0], None)]).expect("second");

    let hits = store.search(&[1.0, 0.0, 0.0], all(10)).expect("search");
    assert_eq!(hits.iter().map(|hit| hit.chunk.start_line).collect::<Vec<_>>(), [9]);
    assert_eq!(store.file_hashes().expect("hashes").get(path).map(String::as_str), Some("h2"));

    store.remove_file(path).expect("remove");
    assert!(!store.file_hashes().expect("hashes").contains_key(path));
    assert!(store.search(&[1.0, 0.0, 0.0], all(10)).expect("search").is_empty());
}

#[test]
fn clear_removes_every_row_and_hash() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");
    store.clear().expect("clear");

    assert!(store.file_hashes().expect("hashes").is_empty());
}

#[test]
fn limit_is_applied_before_the_minimum_score_as_lancedb_does() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store
        .replace_file("best.ts", "h1", &[chunk("best.ts", 1, [1.0, 0.0, 0.0], None)])
        .expect("best");
    store.replace_file("far.ts", "h2", &[chunk("far.ts", 1, [0.0, 1.0, 0.0], None)]).expect("far");

    let hits =
        store.search(&[1.0, 0.0, 0.0], SearchOptions { limit: 1, min_score: 0.5 }).expect("search");
    assert_eq!(hits.len(), 1);
    let none =
        store.search(&[0.0, 0.0, 1.0], SearchOptions { limit: 1, min_score: 0.5 }).expect("search");
    assert!(none.is_empty());
}

#[test]
fn equal_scores_keep_insertion_order() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    let same = [1.0, 1.0, 0.0];
    store.replace_file("z.ts", "h1", &[chunk("z.ts", 1, same, None)]).expect("z");
    store.replace_file("a.ts", "h2", &[chunk("a.ts", 1, same, None)]).expect("a");

    let hits = store.search(&[1.0, 1.0, 0.0], all(5)).expect("search");
    assert_eq!(
        hits.iter().map(|hit| hit.chunk.path.as_str()).collect::<Vec<_>>(),
        ["z.ts", "a.ts"]
    );
}

#[test]
fn streaming_search_gives_the_same_answers_as_the_cached_one() {
    let dir = tempfile::tempdir().expect("dir");
    let mut cached_options = options(dir.path(), "m1", DIM);
    cached_options.cache_limit_bytes = usize::MAX;
    let cached = open_local_store(&cached_options).expect("open");
    let mut streamed_options = options(&dir.path().join("second"), "m1", DIM);
    streamed_options.cache_limit_bytes = 0;
    let streamed = open_local_store(&streamed_options).expect("open");
    for index in 0..50 {
        let value = index as f64;
        let vector = [value.sin(), value.cos(), 1.0 + value / 10.0];
        let path = format!("f{index}.ts");
        cached.replace_file(&path, "h", &[chunk(&path, 1, vector, None)]).expect("cached write");
        streamed
            .replace_file(&path, "h", &[chunk(&path, 1, vector, None)])
            .expect("streamed write");
    }

    let query = [0.3, 0.7, 1.0];
    let a = cached.search(&query, all(7)).expect("cached search");
    let b = streamed.search(&query, all(7)).expect("streamed search");

    assert_eq!(a.len(), 7);
    assert_eq!(
        a.iter().map(|hit| &hit.chunk.path).collect::<Vec<_>>(),
        b.iter().map(|hit| &hit.chunk.path).collect::<Vec<_>>()
    );
    for (left, right) in a.iter().zip(&b) {
        assert!((left.score - right.score).abs() < 1e-9);
    }
}

#[test]
fn a_batch_with_a_wrong_vector_size_writes_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    let good = [chunk("a.ts", 1, [1.0, 0.0, 0.0], None)];
    let bad = [StoredChunk { vector: vec![1.0, 0.0], ..chunk("b.ts", 1, [0.0; 3], None) }];

    let result = store.write_files(
        &[
            FileWrite { path: "a.ts", hash: "h1", chunks: &good },
            FileWrite { path: "b.ts", hash: "h2", chunks: &bad },
        ],
        &[],
    );

    assert!(matches!(result, Err(yukioshi_search::Error::VectorSize { expected: 3, got: 2 })));
    assert!(store.file_hashes().expect("hashes").is_empty());
}

const KILLED_WRITER_ENV: &str = "YUKIOSHI_LOCAL_TEST_KILLED_WRITER";

/// Runs in a child process only: starts a batch, writes into it and aborts before the commit.
#[test]
fn killed_writer_child() {
    let Ok(target) = std::env::var(KILLED_WRITER_ENV) else {
        return;
    };
    let mut connection = rusqlite::Connection::open(&target).expect("open");
    let tx = connection.transaction().expect("begin");
    tx.execute("INSERT INTO files (path, hash) VALUES ('lost.ts', 'h2')", []).expect("insert");
    tx.execute(
        "INSERT INTO chunks (path, start_line, end_line, text, vector) VALUES ('lost.ts', 1, 2, 'x', X'00000000')",
        [],
    )
    .expect("insert chunk");
    std::process::abort();
}

#[test]
fn a_writer_killed_mid_batch_leaves_a_readable_index() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store
        .replace_file("kept.ts", "h1", &[chunk("kept.ts", 1, [1.0, 0.0, 0.0], None)])
        .expect("write");
    let path = store.path().to_path_buf();
    store.close().expect("close");

    let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["killed_writer_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(KILLED_WRITER_ENV, &path)
        .status()
        .expect("child");
    assert!(!status.success(), "the child must die before it commits");

    let reopened = open(dir.path());
    let hashes = reopened.file_hashes().expect("hashes");
    assert!(hashes.contains_key("kept.ts"));
    assert!(!hashes.contains_key("lost.ts"));
    assert_eq!(reopened.search(&[1.0, 0.0, 0.0], all(5)).expect("search").len(), 1);
}

#[test]
fn writes_by_one_connection_are_seen_by_another_and_the_cache_follows() {
    let dir = tempfile::tempdir().expect("dir");
    let reader = open(dir.path());
    assert!(reader.search(&[1.0, 0.0, 0.0], all(5)).expect("empty search").is_empty());
    let writer = open(dir.path());
    writer.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");

    let hits = reader.search(&[1.0, 0.0, 0.0], all(5)).expect("search");

    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].chunk.path, "a.ts");
}

#[cfg(unix)]
#[test]
fn the_file_is_owner_only_and_so_is_its_folder() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store.replace_file("a.ts", "h1", &[chunk("a.ts", 1, [1.0, 0.0, 0.0], None)]).expect("write");

    let file_mode = fs::metadata(store.path()).expect("file").permissions().mode() & 0o777;
    let folder_mode =
        fs::metadata(store.path().parent().expect("folder")).expect("folder").permissions().mode()
            & 0o777;

    assert_eq!(file_mode, 0o600);
    assert_eq!(folder_mode, 0o700);
}

#[test]
fn a_closed_store_refuses_work() {
    let dir = tempfile::tempdir().expect("dir");
    let store = open(dir.path());
    store.close().expect("close");

    assert!(matches!(store.file_hashes(), Err(yukioshi_search::Error::LocalClosed)));
}

#[test]
fn two_writers_on_one_file_both_land_their_rows() {
    let dir = tempfile::tempdir().expect("dir");
    let first = open(dir.path());
    let second = open(dir.path());
    std::thread::scope(|scope| {
        for (store, prefix) in [(&first, "a"), (&second, "b")] {
            scope.spawn(move || {
                for index in 0..40 {
                    let path = format!("{prefix}/{index}.ts");
                    let vector = [index as f64 + 1.0, 1.0, 0.0];
                    store
                        .replace_file(&path, "h", &[chunk(&path, 1, vector, None)])
                        .expect("write under contention");
                }
            });
        }
    });

    let hashes = first.file_hashes().expect("hashes");
    assert_eq!(hashes.len(), 80);
    assert_eq!(second.search(&[1.0, 0.0, 0.0], all(100)).expect("search").len(), 80);
}

/// Closing the store checkpoints and removes the write-ahead file, so the size measured after it is what is kept.
fn size_after_close(
    store: yukioshi_search::store::local::LocalStore,
    directory: &Path,
) -> (u64, LocalOptions) {
    let options = LocalOptions::new(store.path().to_path_buf(), "m1", 64);
    store.close().expect("close");
    let size = std::fs::metadata(directory.join("big.sqlite")).expect("index file").len();
    (size, options)
}

#[test]
fn clear_and_large_removals_give_the_space_back() {
    let dir = tempfile::tempdir().expect("dir");
    let options = LocalOptions::new(dir.path().join("big.sqlite"), "m1", 64);
    let store = open_local_store(&options).expect("open");
    let stored: Vec<StoredChunk> = (0..500)
        .map(|index| StoredChunk {
            chunk: Chunk {
                path: "big.ts".to_string(),
                start_line: index + 1,
                end_line: index + 2,
                text: "x".repeat(200),
            },
            vector: vec![0.5; 64],
        })
        .collect();
    for file in 0..10 {
        store.replace_file(&format!("f{file}.ts"), "h", &stored).expect("write");
    }
    let (full, _) = size_after_close(store, dir.path());

    let store = open_local_store(&options).expect("reopen");
    for file in 0..9 {
        store.remove_file(&format!("f{file}.ts")).expect("remove");
    }
    let (after_removals, _) = size_after_close(store, dir.path());

    let store = open_local_store(&options).expect("reopen");
    store.clear().expect("clear");
    let (after_clear, _) = size_after_close(store, dir.path());

    assert!(after_removals < full / 2, "removals gave back {full} -> {after_removals}");
    assert!(after_clear < full / 10, "clear gave back {full} -> {after_clear}");
}

#[test]
fn a_file_made_before_incremental_vacuum_is_rebuilt_once_to_use_it() {
    let dir = tempfile::tempdir().expect("dir");
    let target = dir.path().join("old.sqlite");
    {
        let connection = rusqlite::Connection::open(&target).expect("open");
        connection
            .execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
                 CREATE TABLE files (path TEXT PRIMARY KEY, hash TEXT NOT NULL) WITHOUT ROWID;
                 CREATE TABLE chunks (id INTEGER PRIMARY KEY, path TEXT NOT NULL, start_line INTEGER NOT NULL,
                   end_line INTEGER NOT NULL, text TEXT NOT NULL, vector BLOB NOT NULL);
                 INSERT INTO meta VALUES ('format', 'yukioshi-local-v1'), ('model', 'm1'), ('dimension', '3');",
            )
            .expect("old layout");
        let mode: i64 =
            connection.pragma_query_value(None, "auto_vacuum", |row| row.get(0)).expect("mode");
        assert_eq!(mode, 0, "the old file has no auto-vacuum");
    }

    let store = open_local_store(&LocalOptions::new(&target, "m1", DIM)).expect("open");

    let check = rusqlite::Connection::open(store.path()).expect("check");
    let mode: i64 = check.pragma_query_value(None, "auto_vacuum", |row| row.get(0)).expect("mode");
    assert_eq!(mode, 2);
}
