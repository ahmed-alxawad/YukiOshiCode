#![allow(dead_code)]

//! Helpers shared by the session tests: loading the TypeScript golden files, rebuilding a golden database, and
//! dumping session tables in the shape the golden files use.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Value, json};
use yukioshi_database::{Database, Layout};

pub const PRIMARY_KEYS: [(&str, &[&str]); 8] = [
    ("project", &["id"]),
    ("session_v2", &["id"]),
    ("session_message", &["id"]),
    ("session_part", &["message_id", "ordinal"]),
    ("blob_v2", &["id"]),
    ("blob_ref_v2", &["session_id", "message_id", "blob_id"]),
    ("blob", &["hash"]),
    ("blob_ref", &["session_id", "message_id", "hash"]),
];

pub fn golden(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/session").join(name);
    serde_json::from_str(&fs::read_to_string(path).expect("golden file")).expect("golden JSON")
}

/// Rebuilds a golden database from its statements, in `folder`, and opens it with this crate.
pub fn open_from_statements(folder: &Path, statements: &Value) -> Database {
    let file: PathBuf = folder.join("golden.db");
    let mut conn = Connection::open(&file).expect("create database");
    conn.execute_batch("PRAGMA foreign_keys = OFF").expect("foreign keys off");
    let tx = conn.transaction().expect("begin");
    for statement in statements.as_array().expect("statements") {
        tx.execute_batch(statement.as_str().expect("statement")).expect("statement runs");
    }
    tx.commit().expect("commit");
    drop(conn);
    let data = folder.join("data");
    let state = folder.join("state");
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(&state).expect("state");
    Database::open(&file, &Layout::new(&data, &state)).expect("open golden database")
}

/// A cell as the golden files write it: JSON-looking text becomes its document, and numbers become floats so an
/// integer and a real with the same value compare equal.
pub fn cell(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => json!(number as f64),
        ValueRef::Real(number) => json!(number),
        ValueRef::Text(bytes) => {
            let text = String::from_utf8_lossy(bytes);
            if text.starts_with('{') || text.starts_with('[') {
                serde_json::from_str(&text).unwrap_or(Value::String(text.into_owned()))
            } else {
                Value::String(text.into_owned())
            }
        }
        ValueRef::Blob(bytes) => {
            Value::String(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
        }
    }
}

/// The rows of every session table in primary key order, the same shape `make.ts` `dumpTables` writes.
pub fn dump_tables(conn: &Connection) -> Value {
    let mut tables = Map::new();
    for (table, keys) in PRIMARY_KEYS {
        let sql = format!("SELECT * FROM \"{table}\" ORDER BY {}", keys.join(", "));
        let mut statement = conn.prepare(&sql).expect("dump query");
        let names: Vec<String> =
            statement.column_names().iter().map(|name| name.to_string()).collect();
        let mut rows = statement.query([]).expect("dump rows");
        let mut out = Vec::new();
        while let Some(row) = rows.next().expect("row") {
            let mut object = Map::new();
            for (index, name) in names.iter().enumerate() {
                object.insert(name.clone(), cell(row.get_ref(index).expect("cell")));
            }
            out.push(Value::Object(object));
        }
        tables.insert(table.to_owned(), Value::Array(out));
    }
    Value::Object(tables)
}
