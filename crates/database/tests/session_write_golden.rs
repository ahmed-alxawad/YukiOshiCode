//! Writes compared with the TypeScript projector. `golden/session/write-input.json` rebuilds a database; the actions in
//! `write-actions.json` ran through the TypeScript bus and projector on it, and `write-expect.json` holds every session
//! table afterwards. Running the same actions with this crate must leave the same tables.

mod session_common;

use serde_json::{Value, json};
use session_common::{PRIMARY_KEYS, dump_tables, golden, open_from_statements};
use yukioshi_database::session::{
    self, NewMessage, NewPart, NewSession, Usage, add_usage, create_session, delete_session,
    insert_message, rename_session, set_archived,
};

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_else(|| panic!("text field {key}")).to_owned()
}

fn int(value: &Value, key: &str) -> i64 {
    value[key].as_i64().unwrap_or_else(|| panic!("integer field {key}"))
}

fn float(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or_else(|| panic!("number field {key}"))
}

fn new_message(value: &Value, session_id: &str) -> NewMessage {
    NewMessage {
        id: text(value, "id"),
        session_id: session_id.to_owned(),
        kind: text(value, "type"),
        seq: int(value, "seq"),
        time_created: int(value, "timeCreated"),
        time_updated: int(value, "timeUpdated"),
        data: value["data"].clone(),
        parts: value["parts"]
            .as_array()
            .expect("parts")
            .iter()
            .map(|part| NewPart {
                ordinal: int(part, "ordinal"),
                kind: text(part, "type"),
                call_id: part["callID"].as_str().map(str::to_owned),
                time_created: int(part, "timeCreated"),
                time_updated: int(part, "timeUpdated"),
                data: part["data"].clone(),
            })
            .collect(),
    }
}

/// Applies one recorded action with the Rust functions. The action names match the TypeScript recording.
fn apply(conn: &mut rusqlite::Connection, action: &Value) {
    match text(action, "op").as_str() {
        "create" => {
            let title = text(action, "title");
            let new = NewSession {
                id: text(action, "id"),
                project_id: text(action, "projectID"),
                workspace_id: None,
                parent_id: None,
                slug: text(action, "slug"),
                directory: text(action, "directory"),
                path: None,
                title: Some(title),
                agent: None,
                model: None,
                metadata: None,
                permission: None,
                version: "golden".to_owned(),
                time: int(action, "time"),
            };
            create_session(conn, &new).expect("create");
        }
        "rename" => {
            rename_session(conn, &text(action, "id"), &text(action, "title"), int(action, "time"))
                .expect("rename")
        }
        "archive" => {
            set_archived(conn, &text(action, "id"), true, int(action, "time")).expect("archive")
        }
        "unarchive" => {
            set_archived(conn, &text(action, "id"), false, int(action, "time")).expect("unarchive")
        }
        "usage" => {
            let usage = Usage {
                cost: float(action, "cost"),
                input: int(action, "input"),
                output: int(action, "output"),
                reasoning: int(action, "reasoning"),
                cache_read: int(action, "cacheRead"),
                cache_write: int(action, "cacheWrite"),
            };
            add_usage(conn, &text(action, "id"), usage).expect("usage");
        }
        "insert_message" => {
            let message = new_message(&action["message"], &text(action, "sessionID"));
            insert_message(conn, &message).expect("insert message");
        }
        "delete" => {
            delete_session(conn, &text(action, "id")).expect("delete");
        }
        other => panic!("unknown action {other}"),
    }
}

fn normalized(value: &Value) -> Value {
    match value {
        Value::Number(number) => json!(number.as_f64()),
        Value::Array(items) => Value::Array(items.iter().map(normalized).collect()),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, item)| (key.clone(), normalized(item))).collect())
        }
        other => other.clone(),
    }
}

#[test]
fn recorded_actions_leave_the_same_session_tables_as_the_typescript_projector() {
    let folder = tempfile::tempdir().expect("folder");
    let mut database =
        open_from_statements(folder.path(), &golden("write-input.json")["statements"]);
    for action in golden("write-actions.json")["actions"].as_array().expect("actions") {
        apply(database.connection_mut(), action);
    }
    let got = normalized(&dump_tables(database.connection()));
    let want = normalized(&golden("write-expect.json")["tables"]);
    for (table, _) in PRIMARY_KEYS {
        assert_eq!(got[table], want[table], "table {table}");
    }
}

#[test]
fn a_second_create_with_the_same_id_is_refused_and_changes_nothing() {
    let folder = tempfile::tempdir().expect("folder");
    let mut database =
        open_from_statements(folder.path(), &golden("write-input.json")["statements"]);
    let action = golden("write-actions.json")["actions"][0].clone();
    apply(database.connection_mut(), &action);
    let before = dump_tables(database.connection());
    let duplicate = NewSession {
        id: text(&action, "id"),
        project_id: text(&action, "projectID"),
        workspace_id: None,
        parent_id: None,
        slug: "again".to_owned(),
        directory: text(&action, "directory"),
        path: None,
        title: None,
        agent: None,
        model: None,
        metadata: None,
        permission: None,
        version: "golden".to_owned(),
        time: 1,
    };
    let error = create_session(database.connection_mut(), &duplicate).expect_err("refused");
    assert!(matches!(error, session::SessionError::AlreadyExists(_)));
    assert_eq!(dump_tables(database.connection()), before);
}

#[test]
fn deleting_a_session_keeps_a_blob_that_another_session_still_refers_to() {
    let folder = tempfile::tempdir().expect("folder");
    let mut database =
        open_from_statements(folder.path(), &golden("write-input.json")["statements"]);
    let removed = delete_session(database.connection_mut(), "ses_golden_0004").expect("delete");
    assert_eq!(removed, vec![golden_hash(901)]);
    let shared: i64 = database
        .connection()
        .query_row("SELECT COUNT(*) FROM blob_v2 WHERE hash = ?1", [golden_hash(902)], |row| {
            row.get(0)
        })
        .expect("count");
    assert_eq!(shared, 1);
}

fn golden_hash(index: u32) -> String {
    format!("{index:0>64x}")
}
