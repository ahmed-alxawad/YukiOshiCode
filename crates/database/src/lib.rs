//! Opens the session database and brings its tables up to date.
//!
//! The file, its PRAGMAs, its owner-only rights, the `migration` table and the cross-process lock all match the
//! TypeScript implementation in `packages/core/src/database/`, so both programs can use one database file.
#![forbid(unsafe_code)]

pub mod error;
pub mod file;
pub mod kv;
pub mod layout;
pub mod lock;
pub mod media_type;
pub mod migrate;
pub mod session;

use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;

pub use error::DatabaseError;
pub use layout::Layout;

/// How long SQLite waits for another connection's lock before a query fails (the TypeScript `busy_timeout`).
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// An open, migrated database.
#[derive(Debug)]
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Opens (creating if needed) the database file. A relative path is taken from the data folder.
    ///
    /// Migration runs under the cross-process lock and is released before this returns, so other processes can open
    /// the file as soon as it is ready.
    pub fn open(path: &Path, layout: &Layout) -> Result<Self, DatabaseError> {
        if path.as_os_str().is_empty() {
            return Err(DatabaseError::EmptyPath);
        }
        let file = if path.is_absolute() { path.to_path_buf() } else { layout.data_dir.join(path) };
        file::restrict_to_owner(&file)?;
        let key = format!("db-migrate:{}", file.display());
        let lock = lock::acquire(&key, &layout.state_dir.join("locks"), layout.lock_timeout)?;
        let mut conn = Connection::open(&file)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        migrate::precheck(&conn)?;
        set_pragmas(&conn)?;
        file::restrict_sidecars(&file)?;
        migrate::run(&mut conn, layout, true)?;
        file::restrict_sidecars(&file)?;
        lock.release()?;
        Ok(Self { conn })
    }

    /// Opens an in-memory database. No file, lock or rights are involved, and the legacy credentials file is not
    /// imported, as the TypeScript code does for in-memory databases.
    pub fn open_in_memory(layout: &Layout) -> Result<Self, DatabaseError> {
        let mut conn = Connection::open_in_memory()?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        migrate::precheck(&conn)?;
        set_pragmas(&conn)?;
        migrate::run(&mut conn, layout, false)?;
        Ok(Self { conn })
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

// The same tuning the TypeScript code applies. WAL is switched on only after the precheck, so a database that is
// refused is never changed.
fn set_pragmas(conn: &Connection) -> Result<(), DatabaseError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -64000;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}
