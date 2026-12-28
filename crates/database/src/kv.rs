//! The key-value table `kv`, as `packages/core/src/kv.ts` reads and writes it. Values are JSON text. A stored value
//! that is not valid JSON is skipped by reads and scans, never returned.

use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::error::DatabaseError;
use crate::migrate::now_ms;

const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScanPage {
    pub entries: Vec<Entry>,
    /// The key to pass as `after` for the next page, present only when more rows follow.
    pub next: Option<String>,
}

/// The stored value for `key`, or `None` when there is no entry or its JSON is invalid.
pub fn get(conn: &Connection, key: &str) -> Result<Option<Value>, DatabaseError> {
    let text: Option<String> = conn
        .query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| row.get(0))
        .optional()?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// Stores `value` under `key`, keeping the original creation time of an existing entry.
pub fn set(conn: &Connection, key: &str, value: &Value) -> Result<(), DatabaseError> {
    let text = serde_json::to_string(value).map_err(std::io::Error::other)?;
    let now = now_ms();
    conn.execute(
        "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?1, ?2, ?3, ?3) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, time_updated = excluded.time_updated",
        (key, text, now),
    )?;
    Ok(())
}

pub fn remove(conn: &Connection, key: &str) -> Result<(), DatabaseError> {
    conn.execute("DELETE FROM kv WHERE key = ?1", [key])?;
    Ok(())
}

/// The entries whose keys start with `prefix`, in key order, after `after`, at most `limit` (1 to 1000, default 100).
pub fn scan(
    conn: &Connection,
    prefix: &str,
    after: Option<&str>,
    limit: Option<i64>,
) -> Result<ScanPage, DatabaseError> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    let start = (!prefix.is_empty()).then_some(prefix);
    let end = prefix_end(prefix);
    let mut statement = conn.prepare(
        "SELECT key, value FROM kv \
         WHERE (?1 IS NULL OR key >= ?1) AND (?2 IS NULL OR key < ?2) AND (?3 IS NULL OR key > ?3) \
         ORDER BY key ASC LIMIT ?4",
    )?;
    let rows: Vec<(String, String)> = statement
        .query_map((start, end.as_deref(), after, limit + 1), |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let page_len = usize::try_from(limit).unwrap_or(usize::MAX);
    let next = (rows.len() > page_len).then(|| rows[page_len - 1].0.clone());
    let entries = rows
        .into_iter()
        .take(page_len)
        .filter_map(|(key, text)| Some(Entry { key, value: serde_json::from_str(&text).ok()? }))
        .collect();
    Ok(ScanPage { entries, next })
}

/// The smallest string that sorts after every string starting with `prefix`, or `None` when there is none.
///
/// The TypeScript version steps the last code point below U+10FFFF. Rust strings cannot hold a lone surrogate, so a
/// step onto the surrogate range moves to U+E000. SQLite stores text as UTF-8, where no such key can exist anyway.
pub fn prefix_end(prefix: &str) -> Option<String> {
    let mut points: Vec<char> = prefix.chars().collect();
    let index = points.iter().rposition(|&point| (point as u32) < 0x10ffff)?;
    let next = match points[index] as u32 + 1 {
        surrogate @ 0xd800..=0xdfff => char::from_u32(surrogate + (0xe000 - 0xd800)),
        code => char::from_u32(code),
    }?;
    points.truncate(index);
    points.push(next);
    Some(points.into_iter().collect())
}
