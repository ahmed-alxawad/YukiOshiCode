//! The local store: one SQLite file per index, with every vector kept as 32-bit floats.
//!
//! It takes the place of the LanceDB store of the TypeScript package without a native library. The search is
//! exact: every vector is compared with the query, which is what LanceDB does without an index. Scores (cosine
//! similarity), the order of the hits, the minimum score and the limit follow the TypeScript store: the top
//! `limit` rows are taken first, and the minimum score is applied to those.
//!
//! File layout: `meta` holds the format marker, the model and the dimension; `files` holds the hash of every
//! indexed file, including files without chunks; `chunks` holds one row per piece with its vector as a blob of
//! little-endian 32-bit floats.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

use super::{SearchHit, SearchOptions, StoredChunk, VectorStore};
use crate::error::{Error, Result};
use crate::types::Chunk;

/// The format marker, written in `meta`. A file with another marker is never changed.
pub const FORMAT: &str = "yukioshi-local-v1";
/// Vectors above this size are read again from the file on every search instead of being kept in memory.
pub const DEFAULT_CACHE_LIMIT_BYTES: usize = 1 << 30;
const SEARCH_THREADS: usize = 4;
/// Smaller indexes are searched on the calling thread; starting threads would cost more than the scan.
const PARALLEL_MIN_ROWS: usize = 4096;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Pages are given back this many at a time, so no single step holds the file for long.
const SHRINK_STEP_PAGES: i64 = 256;
/// A write that leaves at least this many free pages (about 1 MiB) gives them back; fewer stay for reuse.
const SHRINK_MIN_PAGES: i64 = 256;
const AUTO_VACUUM_INCREMENTAL: i64 = 2;
/// Lanes of the dot product; the compiler turns the lane loop into SIMD.
const LANES: usize = 8;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, hash TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS chunks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    text TEXT NOT NULL,
    vector BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS chunks_by_path ON chunks (path);
";

#[derive(Debug, Clone)]
pub struct LocalOptions {
    pub path: PathBuf,
    pub model: String,
    pub dimension: usize,
    /// Upper limit for the vectors kept in memory. Above it, searches read the file in turn.
    pub cache_limit_bytes: usize,
}

impl LocalOptions {
    pub fn new(path: impl Into<PathBuf>, model: impl Into<String>, dimension: usize) -> Self {
        Self {
            path: path.into(),
            model: model.into(),
            dimension,
            cache_limit_bytes: DEFAULT_CACHE_LIMIT_BYTES,
        }
    }
}

/// One file to store: its hash and its chunks. A file without chunks keeps only its hash.
#[derive(Debug, Clone, Copy)]
pub struct FileWrite<'a> {
    pub path: &'a str,
    pub hash: &'a str,
    pub chunks: &'a [StoredChunk],
}

pub struct LocalStore {
    path: PathBuf,
    dimension: usize,
    cache_limit_bytes: usize,
    connection: Mutex<Option<Connection>>,
    cache: Mutex<Option<Arc<VectorCache>>>,
    notice: Option<String>,
}

/// The vectors of every row, in row order, with their norms. Valid for one data version of the file.
struct VectorCache {
    version: i64,
    ids: Vec<i64>,
    norms: Vec<f32>,
    values: Vec<f32>,
}

/// A row with its score. Larger is better; for equal scores the smaller id is better, so the order is fixed.
#[derive(Debug, Clone, Copy)]
struct Ranked {
    score: f32,
    id: i64,
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Ranked {}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score.total_cmp(&other.score).then_with(|| other.id.cmp(&self.id))
    }
}

/// Keeps the best `limit` rows seen so far in a heap whose top is the worst kept row.
struct TopK {
    limit: usize,
    heap: BinaryHeap<Reverse<Ranked>>,
}

impl TopK {
    fn new(limit: usize) -> Self {
        Self { limit, heap: BinaryHeap::with_capacity(limit.min(1 << 16)) }
    }

    fn offer(&mut self, candidate: Ranked) {
        if self.heap.len() < self.limit {
            self.heap.push(Reverse(candidate));
        } else if let Some(Reverse(worst)) = self.heap.peek()
            && candidate > *worst
        {
            self.heap.pop();
            self.heap.push(Reverse(candidate));
        }
    }

    /// The kept rows, best first.
    fn into_sorted(self) -> Vec<Ranked> {
        let mut rows: Vec<Ranked> = self.heap.into_iter().map(|Reverse(row)| row).collect();
        rows.sort_unstable_by(|a, b| b.cmp(a));
        rows
    }
}

/// The query, with its norm computed once.
struct Query {
    values: Vec<f32>,
    norm: f32,
}

impl Query {
    fn new(vector: &[f64]) -> Self {
        let values: Vec<f32> = vector.iter().map(|value| *value as f32).collect();
        let norm = dot(&values, &values).sqrt();
        Self { values, norm }
    }

    /// The cosine similarity with a row. A zero vector has none; the row is left out, as NaN never matches.
    fn cosine(&self, row: &[f32], row_norm: f32) -> Option<f32> {
        let denominator = self.norm * row_norm;
        if denominator == 0.0 {
            return None;
        }
        let score = dot(&self.values, row) / denominator;
        score.is_finite().then_some(score)
    }
}

/// Why a file could not be used as an index. `Damaged` files are set aside and built again.
enum Failure {
    Damaged,
    NotAnIndex,
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for Failure {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(ref code, _)
                if matches!(code.code, ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) =>
            {
                Self::Damaged
            }
            other => Self::Sqlite(other),
        }
    }
}

/// Opens the index at `options.path`, creating it when it does not exist.
///
/// A damaged file is moved beside the original, with the time in its name, and a new index is built. The notice
/// tells the person which file was set aside. A file that is a database of another kind is refused and left alone.
pub fn open_local_store(options: &LocalOptions) -> Result<LocalStore> {
    if let Some(folder) = options.path.parent() {
        ensure_private_folder(folder)?;
    }
    create_index_file(&options.path)?;
    let (connection, notice) = match open_index(&options.path, options) {
        Ok(connection) => (connection, None),
        Err(Failure::Damaged) => {
            let aside = set_aside(&options.path)?;
            create_index_file(&options.path)?;
            let connection = open_index(&options.path, options)
                .map_err(|failure| into_error(&options.path, failure))?;
            (connection, Some(damaged_notice(&options.path, &aside)))
        }
        Err(failure) => return Err(into_error(&options.path, failure)),
    };
    restrict_files(&options.path)?;
    Ok(LocalStore {
        path: options.path.clone(),
        dimension: options.dimension,
        cache_limit_bytes: options.cache_limit_bytes,
        connection: Mutex::new(Some(connection)),
        cache: Mutex::new(None),
        notice,
    })
}

fn into_error(path: &Path, failure: Failure) -> Error {
    match failure {
        Failure::Damaged => Error::LocalDamaged { path: path.to_path_buf() },
        Failure::NotAnIndex => Error::NotAnIndex { path: path.to_path_buf() },
        Failure::Sqlite(source) => Error::LocalIndex { path: path.to_path_buf(), source },
    }
}

fn damaged_notice(path: &Path, aside: &Path) -> String {
    format!(
        "The index at {} was damaged, so it was set aside as {} and is built again. Every file will be embedded again.",
        path.display(),
        aside.display()
    )
}

/// Opens the file, checks it and makes sure the tables exist. A model or dimension change clears the rows.
///
/// A file of another format is refused before anything is written to it, so its bytes stay as they were.
fn open_index(path: &Path, options: &LocalOptions) -> std::result::Result<Connection, Failure> {
    let mut connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let check: String = connection.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if check != "ok" {
        return Err(Failure::Damaged);
    }
    if stored_format(&connection)?.is_some_and(|found| found != FORMAT) {
        return Err(Failure::NotAnIndex);
    }
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    prepare_auto_vacuum(&connection)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    reconcile_meta(&tx, options)?;
    tx.commit()?;
    Ok(connection)
}

/// Sets incremental auto-vacuum, so freed pages can be given back in steps. SQLite changes the mode only when it
/// rebuilds the file, so an existing file with tables is rebuilt once here.
fn prepare_auto_vacuum(connection: &Connection) -> rusqlite::Result<()> {
    let mode: i64 = connection.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
    if mode == AUTO_VACUUM_INCREMENTAL {
        return Ok(());
    }
    let tables: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |row| row.get(0),
    )?;
    connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    if tables > 0 {
        connection.execute_batch("VACUUM")?;
    }
    Ok(())
}

/// Gives the free pages back to the system a step at a time, then empties the write-ahead file.
/// Stops as soon as a step frees nothing, so it cannot loop.
fn give_back_space(connection: &Connection) -> rusqlite::Result<()> {
    loop {
        let before = free_pages(connection)?;
        if before == 0 {
            break;
        }
        connection.execute_batch(&format!("PRAGMA incremental_vacuum({SHRINK_STEP_PAGES})"))?;
        if free_pages(connection)? >= before {
            break;
        }
    }
    connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
}

fn free_pages(connection: &Connection) -> rusqlite::Result<i64> {
    connection.pragma_query_value(None, "freelist_count", |row| row.get(0))
}

/// The format marker, or `None` for an empty file. A file without the meta table has no marker.
fn stored_format(connection: &Connection) -> rusqlite::Result<Option<String>> {
    match connection.query_row("SELECT value FROM meta WHERE key = 'format'", [], |row| row.get(0))
    {
        Ok(format) => Ok(Some(format)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(rusqlite::Error::SqliteFailure(_, Some(message)))
            if message.starts_with("no such table") =>
        {
            Ok(None)
        }
        Err(other) => Err(other),
    }
}

/// Keeps the rows only when the model and the dimension are the ones they were written with.
fn reconcile_meta(
    tx: &Transaction<'_>,
    options: &LocalOptions,
) -> std::result::Result<(), Failure> {
    let model: Option<String> = tx
        .query_row("SELECT value FROM meta WHERE key = 'model'", [], |row| row.get(0))
        .optional()?;
    let dimension: Option<String> = tx
        .query_row("SELECT value FROM meta WHERE key = 'dimension'", [], |row| row.get(0))
        .optional()?;
    let dimension_text = options.dimension.to_string();
    let compatible = model.as_deref() == Some(options.model.as_str())
        && dimension.as_deref() == Some(dimension_text.as_str());
    if !compatible {
        tx.execute("DELETE FROM chunks", [])?;
        tx.execute("DELETE FROM files", [])?;
    }
    write_meta(tx, options)?;
    Ok(())
}

fn write_meta(tx: &Transaction<'_>, options: &LocalOptions) -> rusqlite::Result<()> {
    let dimension = options.dimension.to_string();
    let rows =
        [("format", FORMAT), ("model", options.model.as_str()), ("dimension", dimension.as_str())];
    for (key, value) in rows {
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    Ok(())
}

impl VectorStore for LocalStore {
    fn file_hashes(&self) -> Result<BTreeMap<String, String>> {
        let mut guard = self.lock_connection();
        let connection = guard.as_mut().ok_or(Error::LocalClosed)?;
        let mut hashes = BTreeMap::new();
        {
            let mut statement = connection.prepare("SELECT path, hash FROM files")?;
            let rows = statement
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            for row in rows {
                let (path, hash) = row?;
                hashes.insert(path, hash);
            }
        }
        // A path with rows but no hash is listed with an empty hash, as the TypeScript store does.
        let mut statement = connection.prepare("SELECT DISTINCT path FROM chunks")?;
        for path in statement.query_map([], |row| row.get::<_, String>(0))? {
            hashes.entry(path?).or_default();
        }
        Ok(hashes)
    }

    fn replace_file(&self, path: &str, hash: &str, chunks: &[StoredChunk]) -> Result<()> {
        self.write_files(&[FileWrite { path, hash, chunks }], &[])
    }

    fn remove_file(&self, path: &str) -> Result<()> {
        self.write_files(&[], &[path])
    }

    fn search(&self, vector: &[f64], options: SearchOptions) -> Result<Vec<SearchHit>> {
        check_vector_size(vector.len(), self.dimension)?;
        if options.limit == 0 {
            return Ok(Vec::new());
        }
        let query = Query::new(vector);
        let mut guard = self.lock_connection();
        let connection = guard.as_mut().ok_or(Error::LocalClosed)?;
        let version = data_version(connection)?;
        let tx = connection.transaction()?;
        let ranked = self.rank(&tx, version, &query, options.limit)?;
        let hits = load_hits(&tx, &ranked, options.min_score)?;
        Ok(hits)
    }

    fn clear(&self) -> Result<()> {
        let mut guard = self.lock_connection();
        let connection = guard.as_mut().ok_or(Error::LocalClosed)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM chunks", [])?;
        tx.execute("DELETE FROM files", [])?;
        tx.commit()?;
        give_back_space(connection)?;
        *self.lock_cache() = None;
        Ok(())
    }

    fn close(&self) -> Result<()> {
        *self.lock_cache() = None;
        self.lock_connection().take();
        Ok(())
    }
}

impl LocalStore {
    /// The file this store writes to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the person should know about opening the index, such as a damaged file that was set aside.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Stores several files and removes others in one transaction: all of it lands, or none of it does.
    pub fn write_files(&self, writes: &[FileWrite<'_>], removals: &[&str]) -> Result<()> {
        for write in writes {
            for stored in write.chunks {
                check_vector_size(stored.vector.len(), self.dimension)?;
            }
        }
        {
            let mut guard = self.lock_connection();
            let connection = guard.as_mut().ok_or(Error::LocalClosed)?;
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for write in writes {
                replace_rows(&tx, write)?;
            }
            for path in removals {
                tx.execute("DELETE FROM chunks WHERE path = ?1", params![path])?;
                tx.execute("DELETE FROM files WHERE path = ?1", params![path])?;
            }
            tx.commit()?;
            if free_pages(connection)? >= SHRINK_MIN_PAGES {
                give_back_space(connection)?;
            }
        }
        *self.lock_cache() = None;
        restrict_files(&self.path)
    }

    fn lock_connection(&self) -> MutexGuard<'_, Option<Connection>> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_cache(&self) -> MutexGuard<'_, Option<Arc<VectorCache>>> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The best `limit` rows, from memory when the vectors fit the limit, else from the file.
    fn rank(
        &self,
        tx: &Transaction<'_>,
        version: i64,
        query: &Query,
        limit: usize,
    ) -> Result<Vec<Ranked>> {
        match self.cached_vectors(tx, version)? {
            Some(cache) => rank_cached(&cache, query, limit),
            None => rank_streaming(tx, self.dimension, query, limit),
        }
    }

    /// Loads the vectors when they are not in memory for this data version. Returns `None` above the limit.
    fn cached_vectors(
        &self,
        tx: &Transaction<'_>,
        version: i64,
    ) -> Result<Option<Arc<VectorCache>>> {
        let mut slot = self.lock_cache();
        if let Some(cache) = slot.as_ref()
            && cache.version == version
        {
            return Ok(Some(Arc::clone(cache)));
        }
        let rows: i64 = tx.query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))?;
        let bytes_per_row = self.dimension * std::mem::size_of::<f32>()
            + std::mem::size_of::<f32>()
            + std::mem::size_of::<i64>();
        let rows = usize::try_from(rows).unwrap_or(usize::MAX);
        if rows.saturating_mul(bytes_per_row) > self.cache_limit_bytes {
            *slot = None;
            return Ok(None);
        }
        let cache = Arc::new(load_cache(tx, version, self.dimension, rows)?);
        *slot = Some(Arc::clone(&cache));
        Ok(Some(cache))
    }
}

fn check_vector_size(got: usize, expected: usize) -> Result<()> {
    if got == expected { Ok(()) } else { Err(Error::VectorSize { expected, got }) }
}

fn data_version(connection: &Connection) -> rusqlite::Result<i64> {
    connection.pragma_query_value(None, "data_version", |row| row.get(0))
}

fn replace_rows(tx: &Transaction<'_>, write: &FileWrite<'_>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM chunks WHERE path = ?1", params![write.path])?;
    {
        let mut insert = tx.prepare_cached(
            "INSERT INTO chunks (path, start_line, end_line, text, vector) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for stored in write.chunks {
            let chunk = &stored.chunk;
            let blob = encode_vector(&stored.vector);
            insert.execute(params![
                write.path,
                chunk.start_line as i64,
                chunk.end_line as i64,
                chunk.text,
                blob
            ])?;
        }
    }
    tx.execute(
        "INSERT INTO files (path, hash) VALUES (?1, ?2) ON CONFLICT(path) DO UPDATE SET hash = excluded.hash",
        params![write.path, write.hash],
    )?;
    Ok(())
}

/// Vectors are stored as 32-bit floats, little-endian, so the file reads the same on every system.
fn encode_vector(vector: &[f64]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&(*value as f32).to_le_bytes());
    }
    bytes
}

/// Appends the floats of one blob to `out`. Returns `false` when the blob is not `dimension` floats long.
fn decode_append(blob: &[u8], dimension: usize, out: &mut Vec<f32>) -> bool {
    if blob.len() != dimension * 4 {
        return false;
    }
    let (words, _) = blob.as_chunks::<4>();
    out.extend(words.iter().map(|word| f32::from_le_bytes(*word)));
    true
}

fn corrupt_row(id: i64) -> Error {
    Error::Engine(format!("the index holds a vector of the wrong size in row {id}"))
}

fn load_cache(
    tx: &Transaction<'_>,
    version: i64,
    dimension: usize,
    rows: usize,
) -> Result<VectorCache> {
    let mut ids = Vec::with_capacity(rows);
    let mut norms = Vec::with_capacity(rows);
    let mut values = Vec::with_capacity(rows * dimension);
    let mut statement = tx.prepare("SELECT id, vector FROM chunks ORDER BY id")?;
    let mut result_rows = statement.query([])?;
    while let Some(row) = result_rows.next()? {
        let id: i64 = row.get(0)?;
        let blob = row.get_ref(1)?.as_blob().map_err(|_| corrupt_row(id))?;
        let start = values.len();
        if !decode_append(blob, dimension, &mut values) {
            return Err(corrupt_row(id));
        }
        let norm = dot(&values[start..], &values[start..]).sqrt();
        ids.push(id);
        norms.push(norm);
    }
    Ok(VectorCache { version, ids, norms, values })
}

fn rank_cached(cache: &VectorCache, query: &Query, limit: usize) -> Result<Vec<Ranked>> {
    let rows = cache.ids.len();
    if rows == 0 {
        return Ok(Vec::new());
    }
    let threads = if rows < PARALLEL_MIN_ROWS { 1 } else { SEARCH_THREADS };
    let per_thread = rows.div_ceil(threads);
    let partials = thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|thread_index| {
                let start = (thread_index * per_thread).min(rows);
                let end = (start + per_thread).min(rows);
                scope.spawn(move || scan_range(cache, query, start, end, limit))
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().map_err(|_| Error::SearchWorker))
            .collect::<Result<Vec<_>>>()
    })?;
    let mut merged = TopK::new(limit);
    for candidate in partials.into_iter().flatten() {
        merged.offer(candidate);
    }
    Ok(merged.into_sorted())
}

fn scan_range(
    cache: &VectorCache,
    query: &Query,
    start: usize,
    end: usize,
    limit: usize,
) -> Vec<Ranked> {
    let dimension = query.values.len();
    let mut top = TopK::new(limit);
    for index in start..end {
        let row = &cache.values[index * dimension..(index + 1) * dimension];
        if let Some(score) = query.cosine(row, cache.norms[index]) {
            top.offer(Ranked { score, id: cache.ids[index] });
        }
    }
    top.into_sorted()
}

/// The search for an index above the memory limit: rows are read one at a time, in id order.
fn rank_streaming(
    tx: &Transaction<'_>,
    dimension: usize,
    query: &Query,
    limit: usize,
) -> Result<Vec<Ranked>> {
    let mut statement = tx.prepare("SELECT id, vector FROM chunks ORDER BY id")?;
    let mut rows = statement.query([])?;
    let mut top = TopK::new(limit);
    let mut values = Vec::with_capacity(dimension);
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let blob = row.get_ref(1)?.as_blob().map_err(|_| corrupt_row(id))?;
        values.clear();
        if !decode_append(blob, dimension, &mut values) {
            return Err(corrupt_row(id));
        }
        let norm = dot(&values, &values).sqrt();
        if let Some(score) = query.cosine(&values, norm) {
            top.offer(Ranked { score, id });
        }
    }
    Ok(top.into_sorted())
}

fn load_hits(tx: &Transaction<'_>, ranked: &[Ranked], min_score: f64) -> Result<Vec<SearchHit>> {
    let mut statement =
        tx.prepare_cached("SELECT path, start_line, end_line, text FROM chunks WHERE id = ?1")?;
    let mut hits = Vec::new();
    for row in ranked {
        let score = f64::from(row.score);
        if score < min_score {
            continue;
        }
        let chunk = statement.query_row(params![row.id], |found| {
            Ok(Chunk {
                path: found.get(0)?,
                start_line: found.get::<_, i64>(1)? as usize,
                end_line: found.get::<_, i64>(2)? as usize,
                text: found.get(3)?,
            })
        })?;
        hits.push(SearchHit { chunk, score });
    }
    Ok(hits)
}

/// The dot product, with eight partial sums so the compiler can use SIMD. The sums are added in a fixed order.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let split = a.len() - a.len() % LANES;
    let (a_head, a_tail) = a.split_at(split);
    let (b_head, b_tail) = b.split_at(split);
    let mut lanes = [0.0f32; LANES];
    let (a_blocks, _) = a_head.as_chunks::<LANES>();
    let (b_blocks, _) = b_head.as_chunks::<LANES>();
    for (x, y) in a_blocks.iter().zip(b_blocks) {
        for lane in 0..LANES {
            lanes[lane] += x[lane] * y[lane];
        }
    }
    let tail: f32 = a_tail.iter().zip(b_tail).map(|(x, y)| x * y).sum();
    lanes.iter().sum::<f32>() + tail
}

fn create_index_file(path: &Path) -> Result<()> {
    create_private_file(path)
        .map_err(|source| Error::LocalFile { path: path.to_path_buf(), source })
}

/// Creates the file with owner-only rights. Existing files keep their rights; `restrict_files` fixes those.
fn create_private_file(path: &Path) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(|_| ())
}

/// Creates the index folder for its owner only. An existing folder is left as it is.
fn ensure_private_folder(folder: &Path) -> Result<()> {
    if folder.as_os_str().is_empty() || folder.exists() {
        return Ok(());
    }
    fs::create_dir_all(folder)
        .map_err(|source| Error::LocalFile { path: folder.to_path_buf(), source })?;
    restrict_mode(folder, 0o700)
}

/// Owner-only rights for the index file and SQLite's write-ahead files. Windows keeps the rights of the user folder.
fn restrict_files(path: &Path) -> Result<()> {
    for candidate in sidecar_paths(path) {
        if candidate.exists() {
            restrict_mode(&candidate, 0o600)?;
        }
    }
    Ok(())
}

fn sidecar_paths(path: &Path) -> [PathBuf; 3] {
    let with_suffix = |suffix: &str| {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        PathBuf::from(name)
    };
    [path.to_path_buf(), with_suffix("-wal"), with_suffix("-shm")]
}

#[cfg(unix)]
fn restrict_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|source| Error::LocalFile { path: path.to_path_buf(), source })
}

#[cfg(not(unix))]
fn restrict_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

/// Moves a damaged index, and its write-ahead files, to a name with the current time. Returns the new main file.
fn set_aside(path: &Path) -> Result<PathBuf> {
    let seconds =
        SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0);
    let file_name =
        path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let stamped = path.with_file_name(format!("{file_name}.damaged-{seconds}"));
    for (source, destination) in sidecar_paths(path).into_iter().zip(sidecar_paths(&stamped)) {
        if source.exists() {
            fs::rename(&source, &destination)
                .map_err(|source_error| Error::LocalFile { path: source, source: source_error })?;
        }
    }
    Ok(stamped)
}
