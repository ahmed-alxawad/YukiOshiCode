//! Brings a database up to date, following `packages/core/src/database/migration.ts`.
//!
//! A database with session tables is migrated step by step. Each step runs in its own transaction together with
//! the row that records it in the `migration` table, so a step that fails leaves nothing behind. A database with
//! no tables gets the full current schema in one transaction.

pub mod catalog;
pub mod steps;

use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction};

use crate::error::DatabaseError;
use crate::layout::Layout;

/// The current schema, as the TypeScript `schema.gen.ts` creates it for a new database.
const SCHEMA_SQL: &str = include_str!("../../migrations/schema.sql");

/// Drafts that released under other IDs before `20261211112203_session_asset`. Their rows still count as known.
const DRAFT_ALIASES: [&str; 2] = ["20261210185440_session_asset", "20261211110435_session_asset"];

/// Creates the `migration` table exactly as the TypeScript bootstrap does.
const MIGRATION_TABLE_SQL: &str =
    r#"CREATE TABLE "migration" (id TEXT PRIMARY KEY, time_completed INTEGER NOT NULL)"#;

/// A function that runs a step with logic. It receives the step's transaction and the file layout.
pub type RunStep = fn(&Transaction<'_>, &Layout) -> Result<(), DatabaseError>;

/// What a step does: plain SQL run as one batch, or logic written in Rust.
#[derive(Clone, Copy)]
pub enum Body {
    Sql(&'static str),
    Rust(RunStep),
}

/// One migration: its ID, whether foreign keys are switched off while it runs, and its body.
#[derive(Clone, Copy)]
pub struct Step {
    pub id: &'static str,
    pub foreign_keys: bool,
    pub body: Body,
}

/// The migration IDs of the catalogue, in the order they run.
pub fn step_ids() -> impl Iterator<Item = &'static str> {
    catalog::STEPS.iter().map(|step| step.id)
}

/// Every migration ID this version knows, in order, including the draft aliases.
pub fn known_ids() -> impl Iterator<Item = &'static str> {
    catalog::STEPS.iter().map(|step| step.id).chain(DRAFT_ALIASES)
}

/// Brings `conn` up to date. `legacy_credentials` is true for a database that is a file, as the TypeScript bootstrap
/// imports the old credentials file only for those.
pub fn run(
    conn: &mut Connection,
    layout: &Layout,
    legacy_credentials: bool,
) -> Result<(), DatabaseError> {
    let tables = user_tables(conn)?;
    if tables.iter().any(|table| table == "session" || table == "session_v2") {
        return apply_only(conn, layout, catalog::STEPS);
    }
    if !tables.is_empty() {
        return Err(DatabaseError::NotEmpty);
    }
    bootstrap(conn, layout, legacy_credentials)
}

/// Everything that can refuse a database, checked without writing: unknown migration IDs and a non-empty database
/// without a session table. Run before any PRAGMA changes the file.
pub fn precheck(conn: &Connection) -> Result<(), DatabaseError> {
    check_known_ids(conn)?;
    let tables = user_tables(conn)?;
    let has_session = tables.iter().any(|table| table == "session" || table == "session_v2");
    if !has_session {
        return if tables.is_empty() { Ok(()) } else { Err(DatabaseError::NotEmpty) };
    }
    if recorded_ids(conn)?.is_empty() {
        journal_ids(conn, catalog::STEPS)?;
    }
    Ok(())
}

/// Fails before anything is written when the database holds migration IDs this version does not know.
pub fn check_known_ids(conn: &Connection) -> Result<(), DatabaseError> {
    if !user_tables(conn)?.iter().any(|table| table == "migration") {
        return Ok(());
    }
    let unknown: Vec<String> =
        completed_ids(conn)?.into_iter().filter(|id| !is_known(id)).collect();
    if unknown.is_empty() { Ok(()) } else { Err(DatabaseError::UnknownMigrations(unknown)) }
}

fn is_known(id: &str) -> bool {
    known_ids().any(|known| known == id)
}

/// The names of the tables YukiOshi owns: no SQLite internals, and no embedder tables that start with an underscore.
fn user_tables(conn: &Connection) -> Result<Vec<String>, DatabaseError> {
    let mut statement = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND substr(name, 1, 1) <> '_'",
    )?;
    let names =
        statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    Ok(names)
}

fn completed_ids(conn: &Connection) -> Result<Vec<String>, DatabaseError> {
    let mut statement = conn.prepare("SELECT id FROM migration")?;
    let ids = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    Ok(ids)
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

fn bootstrap(
    conn: &mut Connection,
    layout: &Layout,
    legacy_credentials: bool,
) -> Result<(), DatabaseError> {
    let tx = conn.transaction()?;
    tx.execute_batch(SCHEMA_SQL)?;
    if legacy_credentials {
        steps::legacy_credentials::run(&tx, layout)?;
    }
    tx.execute_batch(MIGRATION_TABLE_SQL)?;
    let now = now_ms();
    for step in catalog::STEPS {
        tx.execute("INSERT INTO migration (id, time_completed) VALUES (?1, ?2)", (step.id, now))?;
    }
    tx.commit()?;
    Ok(())
}

/// Runs every step that is not yet recorded, in order. Refuses unknown IDs before writing anything.
pub fn apply_only(
    conn: &mut Connection,
    layout: &Layout,
    steps: &[Step],
) -> Result<(), DatabaseError> {
    check_known_ids(conn)?;
    let journal = if recorded_ids(conn)?.is_empty() { journal_ids(conn, steps)? } else { None };
    conn.execute_batch(
        MIGRATION_TABLE_SQL.replace("CREATE TABLE", "CREATE TABLE IF NOT EXISTS").as_str(),
    )?;
    if let Some(ids) = journal {
        seed_from_journal(conn, &ids)?;
    }
    let completed = completed_ids(conn)?;
    for step in steps {
        if completed.iter().any(|id| id == step.id) {
            continue;
        }
        run_step(conn, layout, step)?;
    }
    Ok(())
}

/// The recorded IDs, or none when the `migration` table does not exist yet.
fn recorded_ids(conn: &Connection) -> Result<Vec<String>, DatabaseError> {
    if user_tables(conn)?.iter().any(|table| table == "migration") {
        completed_ids(conn)
    } else {
        Ok(Vec::new())
    }
}

/// Runs one step: its statements and its `migration` row commit together, or neither does.
fn run_step(conn: &mut Connection, layout: &Layout, step: &Step) -> Result<(), DatabaseError> {
    if !step.foreign_keys {
        conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    }
    let result = apply_step(conn, layout, step);
    if !step.foreign_keys {
        // Turned back on even when the step failed, so the connection is never left without foreign keys.
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
    }
    result
}

fn apply_step(conn: &mut Connection, layout: &Layout, step: &Step) -> Result<(), DatabaseError> {
    let tx = conn.transaction()?;
    match step.body {
        Body::Sql(sql) => tx.execute_batch(sql)?,
        Body::Rust(run) => run(&tx, layout)?,
    }
    tx.execute("INSERT INTO migration (id, time_completed) VALUES (?1, ?2)", (step.id, now_ms()))?;
    tx.commit()?;
    Ok(())
}

/// A database made before the `migration` table existed recorded its history in Drizzle's journal. Its entries are
/// read before anything is written, so a journal that names an unknown migration is refused with nothing changed.
/// Returns the IDs to record, or `None` when there is no journal.
fn journal_ids(conn: &Connection, steps: &[Step]) -> Result<Option<Vec<String>>, DatabaseError> {
    let has_journal: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = '__drizzle_migrations'",
            [],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !has_journal {
        return Ok(None);
    }
    if journal_has_name_column(conn)? {
        let mut statement =
            conn.prepare("SELECT name FROM __drizzle_migrations WHERE name IS NOT NULL")?;
        let names: Vec<String> =
            statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
        let unknown: Vec<String> = names.iter().filter(|name| !is_known(name)).cloned().collect();
        if !unknown.is_empty() {
            return Err(DatabaseError::UnknownMigrations(unknown));
        }
        return Ok(Some(names));
    }
    // Unnamed journal entries carry only a timestamp, so each one is matched to the step its time falls in.
    let mut statement = conn.prepare(
        "SELECT created_at, strftime('%Y%m%d%H%M%S', created_at / 1000, 'unixepoch') AS prefix \
         FROM __drizzle_migrations WHERE created_at IS NOT NULL",
    )?;
    let rows: Vec<(i64, Option<String>)> =
        statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut ids = Vec::with_capacity(rows.len());
    for (created_at, prefix) in rows {
        let prefix = format!("{}_", prefix.unwrap_or_default());
        let Some(step) = steps.iter().find(|step| step.id.starts_with(&prefix)) else {
            return Err(DatabaseError::UnknownJournalEntry(created_at));
        };
        ids.push(step.id.to_owned());
    }
    Ok(Some(ids))
}

fn journal_has_name_column(conn: &Connection) -> Result<bool, DatabaseError> {
    let mut statement =
        conn.prepare("SELECT name FROM pragma_table_info('__drizzle_migrations')")?;
    let columns: Vec<String> =
        statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<_, _>>()?;
    Ok(columns.iter().any(|column| column == "name"))
}

fn seed_from_journal(conn: &mut Connection, ids: &[String]) -> Result<(), DatabaseError> {
    let tx = conn.transaction()?;
    let now = now_ms();
    for id in ids {
        tx.execute(
            "INSERT OR IGNORE INTO migration (id, time_completed) VALUES (?1, ?2)",
            (id, now),
        )?;
    }
    tx.commit()?;
    Ok(())
}
