//! Golden cases made by the TypeScript migrations (see `tests/golden/make.ts`). Each `step-NN.json` holds a database
//! that the TypeScript code migrated to step NN, with made-up rows and blob files. Opening it with this crate must
//! end with the same schema, migration IDs, rows and blob files that the TypeScript production open produced.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Value, json};
use yukioshi_database::{Database, Layout};

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

fn golden_files() -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(golden_dir())
        .expect("golden folder")
        .map(|entry| entry.expect("golden entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
}

/// Writes the golden input's data files (blobs with fixed modification times) under `data`.
fn write_data_files(data: &Path, files: &[Value]) {
    for file in files {
        let target = data.join(file["path"].as_str().expect("path"));
        fs::create_dir_all(target.parent().expect("parent")).expect("data folder");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file["base64"].as_str().expect("base64"))
            .expect("valid base64");
        fs::write(&target, bytes).expect("write data file");
        let millis = file["mtimeMs"].as_u64().expect("mtime");
        let modified = UNIX_EPOCH + Duration::from_millis(millis);
        fs::File::options()
            .write(true)
            .open(&target)
            .expect("open")
            .set_modified(modified)
            .expect("mtime");
    }
}

/// Recreates the TypeScript-made database from its golden SQL statements.
fn create_input_database(file: &Path, statements: &[Value]) {
    let mut conn = Connection::open(file).expect("create database");
    // The golden rows were written with foreign keys off, as the TypeScript seeding did.
    conn.execute_batch("PRAGMA foreign_keys = OFF").expect("foreign keys off");
    // One transaction keeps the setup to a single commit.
    let tx = conn.transaction().expect("begin");
    for statement in statements {
        tx.execute_batch(statement.as_str().expect("statement")).expect("golden statement runs");
    }
    tx.commit().expect("commit");
}

/// A number as JavaScript prints it, so an integer and the same real value compare equal.
fn canonical(value: &Value) -> String {
    match value {
        Value::Number(number) => format!("{}", number.as_f64().expect("finite number")),
        other => other.to_string(),
    }
}

/// A table's rows as comparable strings, in the sorted order the dump uses.
fn row_keys(table: &Value) -> Vec<String> {
    let mut keys: Vec<String> = table["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| {
            row.as_array().expect("row").iter().map(canonical).collect::<Vec<_>>().join("\u{1}")
        })
        .collect();
    keys.sort();
    keys
}

fn normalize_sql(sql: &str) -> String {
    sql.chars().filter(|c| !c.is_whitespace()).collect()
}

fn value_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => json!(number),
        ValueRef::Real(number) => json!(number),
        ValueRef::Text(text) => json!(String::from_utf8_lossy(text)),
        ValueRef::Blob(bytes) => json!(bytes),
    }
}

/// The schema, migration IDs, every table's rows (sorted), and the blob folder listing, as the golden output has them.
fn dump(conn: &Connection, data: &Path) -> Value {
    let mut schema = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .expect("schema query");
    let schema: Vec<Value> = schema
        .query_map([], |row| {
            Ok(json!({
                "type": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "tbl_name": row.get::<_, String>(2)?,
                "sql": row.get::<_, String>(3)?,
            }))
        })
        .expect("schema rows")
        .collect::<Result<_, _>>()
        .expect("schema row");
    let mut ids_statement =
        conn.prepare("SELECT id FROM migration ORDER BY id").expect("migration query");
    let ids: Vec<String> = ids_statement
        .query_map([], |row| row.get(0))
        .expect("id rows")
        .collect::<Result<_, _>>()
        .expect("id row");
    let mut tables = BTreeMap::new();
    let names: Vec<String> = schema
        .iter()
        .filter(|object| object["type"] == "table" && object["name"] != "migration")
        .map(|object| object["name"].as_str().expect("name").to_owned())
        .collect();
    for name in names {
        let mut columns_statement =
            conn.prepare(&format!("PRAGMA table_info(\"{name}\")")).expect("columns");
        let columns: Vec<String> = columns_statement
            .query_map([], |row| row.get::<_, String>(1))
            .expect("column rows")
            .collect::<Result<_, _>>()
            .expect("column");
        let mut rows_statement = conn.prepare(&format!("SELECT * FROM \"{name}\"")).expect("rows");
        let mut rows: Vec<Vec<Value>> = rows_statement
            .query_map([], |row| {
                (0..columns.len()).map(|index| Ok(value_json(row.get_ref(index)?))).collect()
            })
            .expect("row query")
            .collect::<Result<_, _>>()
            .expect("row");
        rows.sort_by_key(|row| row.iter().map(canonical).collect::<Vec<_>>().join("\u{1}"));
        tables.insert(name, json!({ "columns": columns, "rows": rows }));
    }
    let blob_files = list_names(&data.join("blobs"));
    json!({ "migrationIds": ids, "schema": schema, "tables": tables, "blobFiles": blob_files })
}

fn list_names(directory: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Compares the golden expectation with the actual dump, reporting every difference by name.
fn assert_same(name: &str, expected: &Value, actual: &Value) {
    assert_eq!(actual["migrationIds"], expected["migrationIds"], "{name}: migration IDs");
    assert_eq!(actual["blobFiles"], expected["blobFiles"], "{name}: blob files");
    let expected_schema = expected["schema"].as_array().expect("schema");
    let actual_schema = actual["schema"].as_array().expect("schema");
    assert_eq!(actual_schema.len(), expected_schema.len(), "{name}: number of schema objects");
    for (want, got) in expected_schema.iter().zip(actual_schema) {
        assert_eq!(got["name"], want["name"], "{name}: schema object order");
        assert_eq!(got["type"], want["type"], "{name}: schema object type for {}", want["name"]);
        assert_eq!(
            normalize_sql(got["sql"].as_str().unwrap_or_default()),
            normalize_sql(want["sql"].as_str().unwrap_or_default()),
            "{name}: schema of {}",
            want["name"]
        );
    }
    let expected_tables = expected["tables"].as_object().expect("tables");
    let actual_tables = actual["tables"].as_object().expect("tables");
    assert_eq!(
        actual_tables.keys().collect::<Vec<_>>(),
        expected_tables.keys().collect::<Vec<_>>(),
        "{name}: tables"
    );
    for (table, want) in expected_tables {
        let got = &actual_tables[table];
        assert_eq!(got["columns"], want["columns"], "{name}: columns of {table}");
        assert_eq!(row_keys(got), row_keys(want), "{name}: rows of {table}");
    }
}

fn run_golden(path: &Path) {
    let golden: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("read golden")).expect("golden JSON");
    let name = path.file_name().expect("name").to_string_lossy().into_owned();
    let root = tempfile::tempdir().expect("temp folder");
    let data = root.path().join("data");
    let state = root.path().join("state");
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(&state).expect("state");
    let input = &golden["input"];
    write_data_files(&data, input["dataFiles"].as_array().expect("data files"));
    let database = root.path().join("yukioshi.db");
    if let Some(statements) = input["sql"].as_array() {
        create_input_database(&database, statements);
    }
    Database::open(&database, &Layout::new(&data, &state))
        .unwrap_or_else(|error| panic!("{name}: open failed: {error}"));
    let conn = Connection::open(&database).expect("reopen");
    let actual = dump(&conn, &data);
    assert_same(&name, &golden["expected"], &actual);
}

#[test]
fn fresh_database_matches_the_typescript_schema() {
    run_golden(&golden_dir().join("fresh.json"));
}

#[test]
fn every_step_ends_as_the_typescript_migration_leaves_it() {
    let files: Vec<PathBuf> = golden_files()
        .into_iter()
        .filter(|path| path.file_name().is_some_and(|n| n != "fresh.json"))
        .collect();
    assert_eq!(files.len(), 82, "one golden case per migration step");
    for path in files {
        run_golden(&path);
    }
}
