//! Reads compared with the TypeScript store. `golden/session/read-input.json` holds the statements that rebuild a
//! database made by the TypeScript projector and store (see `golden/session/make.ts`); `read-expect.json` holds what
//! the TypeScript store returned for the same list, get, message and model reads. The Rust reads must return the
//! same ids, in the same order, with the same fields.

mod session_common;

use serde_json::{Value, json};
use session_common::{golden, open_from_statements};
use yukioshi_database::Database;
use yukioshi_database::session::{
    self, Anchor, Direction, MessageQuery, Order, Scope, SessionQuery,
};

/// Rebuilds the TypeScript-made database in a temporary folder and opens it with this crate.
fn open_golden(folder: &tempfile::TempDir) -> Database {
    open_from_statements(folder.path(), &golden("read-input.json")["statements"])
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn int(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

/// The TypeScript `ListInput` as a query. `directory` wins over `project`, as the schema union allows only one.
fn list_query<'a>(input: &'a Value) -> SessionQuery<'a> {
    let scope = if let Some(directory) = text(input, "directory") {
        Scope::Directory(directory)
    } else if let Some(project) = text(input, "project") {
        Scope::Project { id: project, subpath: text(input, "subpath") }
    } else {
        Scope::All
    };
    let parent = input.get("parentID").map(|value| value.as_str());
    let anchor = input.get("anchor").map(|anchor| Anchor {
        id: text(anchor, "id").expect("anchor id"),
        time: int(anchor, "time").expect("anchor time"),
        direction: match text(anchor, "direction") {
            Some("previous") => Direction::Previous,
            _ => Direction::Next,
        },
    });
    SessionQuery {
        scope,
        workspace_id: text(input, "workspaceID"),
        search: text(input, "search"),
        parent,
        archived: input.get("archived").and_then(Value::as_bool),
        anchor,
        order: if text(input, "order") == Some("asc") { Order::Asc } else { Order::Desc },
        limit: int(input, "limit"),
    }
}

fn order_of(spec: &Value) -> Order {
    if text(spec, "order") == Some("asc") { Order::Asc } else { Order::Desc }
}

#[test]
fn session_lists_match_the_typescript_store() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    let expect = golden("read-expect.json");
    let mut checked = 0;
    for list in expect["lists"].as_array().expect("lists") {
        let query = list_query(&list["input"]);
        let rows = session::list_sessions(database.connection(), &query).expect("list");
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        let want: Vec<&str> = list["ids"]
            .as_array()
            .expect("ids")
            .iter()
            .map(|id| id.as_str().expect("id"))
            .collect();
        assert_eq!(ids, want, "list {}", list["name"]);
        checked += 1;
    }
    assert_eq!(checked, expect["lists"].as_array().expect("lists").len());
}

#[test]
fn session_gets_match_the_typescript_store() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    for want in golden("read-expect.json")["gets"].as_array().expect("gets") {
        let id = text(want, "id").expect("id");
        let row = session::get_session(database.connection(), id).expect("get");
        assert_eq!(row.is_some(), want["found"].as_bool().expect("found"), "found {id}");
        let Some(row) = row else { continue };
        // The TypeScript row mapping leaves an empty path or title out, so both read as null.
        let subpath = row.path.filter(|path| !path.is_empty());
        assert_eq!(row.title, want["title"].as_str().map(str::to_owned), "title {id}");
        assert_eq!(row.parent_id, want["parentID"].as_str().map(str::to_owned), "parent {id}");
        assert_eq!(subpath, want["subpath"].as_str().map(str::to_owned), "subpath {id}");
        assert_eq!(Some(row.directory.as_str()), want["directory"].as_str(), "directory {id}");
        assert_eq!(Some(row.time_archived.is_some()), want["archived"].as_bool(), "archived {id}");
        assert_eq!(Some(row.time_updated), want["updated"].as_i64(), "updated {id}");
        assert_eq!(Some(row.cost), want["cost"].as_f64(), "cost {id}");
    }
}

#[test]
fn message_pages_match_the_typescript_store() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    let expect = golden("read-expect.json");
    let mut checked = 0;
    for page in expect["messages"].as_array().expect("messages") {
        let spec = &page["spec"];
        let cursor = spec.get("cursor").map(|cursor| {
            let direction = if text(cursor, "direction") == Some("previous") {
                Direction::Previous
            } else {
                Direction::Next
            };
            (text(cursor, "id").expect("cursor id"), direction)
        });
        let query = MessageQuery {
            session_id: text(spec, "sessionID").expect("session"),
            kind: text(spec, "type"),
            order: order_of(spec),
            limit: int(spec, "limit"),
            cursor,
        };
        let rows = session::message_rows(database.connection(), &query).expect("messages");
        let got: Vec<Value> = rows
            .iter()
            .map(|row| json!({ "id": row.id, "type": row.kind, "created": row.time_created }))
            .collect();
        assert_eq!(Value::Array(got), page["rows"], "page {spec}");
        checked += 1;
    }
    assert_eq!(checked, expect["messages"].as_array().expect("messages").len());
}

#[test]
fn last_model_and_single_messages_match_the_typescript_store() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    let expect = golden("read-expect.json");
    for entry in expect["models"].as_array().expect("models") {
        let id = text(entry, "sessionID").expect("session");
        let model = session::last_model(database.connection(), id).expect("model");
        let want = if entry["model"].is_null() { None } else { Some(entry["model"].clone()) };
        assert_eq!(model, want, "last model of {id}");
    }
    for entry in expect["messageReads"].as_array().expect("message reads") {
        let id = text(entry, "id").expect("id");
        let row = session::message(database.connection(), id).expect("message");
        assert_eq!(
            row.as_ref().map(|row| row.session_id.as_str()),
            text(entry, "sessionID"),
            "session of {id}"
        );
        assert_eq!(row.as_ref().map(|row| row.kind.as_str()), text(entry, "type"), "type of {id}");
    }
}

#[test]
fn a_message_page_reads_its_parts_in_ordinal_order() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    let query = MessageQuery {
        session_id: "ses_golden_0001",
        kind: Some("assistant"),
        order: Order::Asc,
        limit: Some(20),
        cursor: None,
    };
    let pairs = session::messages_with_parts(database.connection(), &query).expect("pairs");
    assert!(!pairs.is_empty());
    for (message, parts) in pairs {
        assert_eq!(message.kind, "assistant");
        let ordinals: Vec<i64> = parts.iter().map(|part| part.ordinal).collect();
        assert_eq!(ordinals, (0..parts.len() as i64).collect::<Vec<_>>());
        for part in parts {
            assert_eq!(part.message_id, message.id);
            assert_eq!(part.call_id.is_some(), part.kind == "tool");
        }
    }
}

#[test]
fn the_project_root_lists_only_root_paths() {
    let folder = tempfile::tempdir().expect("folder");
    let database = open_golden(&folder);
    let query = SessionQuery {
        scope: Scope::Project { id: "global", subpath: Some("") },
        ..SessionQuery::default()
    };
    let rows = session::list_sessions(database.connection(), &query).expect("list");
    assert!(rows.iter().all(|row| row.path.as_deref().is_none_or(str::is_empty)));
}
