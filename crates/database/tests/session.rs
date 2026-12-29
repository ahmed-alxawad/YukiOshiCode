//! Behaviour tests for sessions, messages and parts. The store-level cases of `packages/core/test/session-store.test.ts`
//! and `session-archive.test.ts` are ported here with the same data and expectations; the rest pin behaviour the
//! TypeScript code has in its projector and blob module. Each test works in its own temporary folder.

use std::fs;
use std::path::Path;

use serde_json::json;
use yukioshi_database::session::read::title_pattern;
use yukioshi_database::session::row::{SESSION_COLUMNS, SESSION_NAMES};
use yukioshi_database::session::{
    self, Anchor, Direction, MessageQuery, NewMessage, NewPart, NewSession, Order, Scope,
    SessionError, SessionQuery, Usage,
};
use yukioshi_database::{Database, Layout};

struct Fixture {
    _root: tempfile::TempDir,
    data: std::path::PathBuf,
    state: std::path::PathBuf,
    file: std::path::PathBuf,
    database: Option<Database>,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("temp folder");
    let data = root.path().join("data");
    let state = root.path().join("state");
    fs::create_dir_all(&data).expect("data");
    fs::create_dir_all(&state).expect("state");
    let file = root.path().join("yukioshi.db");
    let database = Database::open(&file, &Layout::new(&data, &state)).expect("open");
    Fixture { _root: root, data, state, file, database: Some(database) }
}

impl Fixture {
    fn db(&mut self) -> &mut Database {
        self.database.as_mut().expect("open database")
    }

    fn conn(&self) -> &rusqlite::Connection {
        self.database.as_ref().expect("open database").connection()
    }

    fn reopen(&mut self) {
        self.database = None;
        self.database = Some(
            Database::open(&self.file, &Layout::new(&self.data, &self.state)).expect("reopen"),
        );
    }

    fn project(&self, id: &str, worktree: &str) {
        self.conn()
            .execute(
                "INSERT INTO project (id, worktree, sandboxes, time_created, time_updated) VALUES (?1, ?2, '[]', 1, 1)",
                [id, worktree],
            )
            .expect("project");
    }
}

fn session(id: &str, project: &str, directory: &str, time: i64) -> NewSession {
    NewSession {
        id: id.to_owned(),
        project_id: project.to_owned(),
        workspace_id: None,
        parent_id: None,
        slug: format!("slug-{id}"),
        directory: directory.to_owned(),
        path: None,
        title: None,
        agent: None,
        model: None,
        metadata: None,
        permission: None,
        version: "test".to_owned(),
        time,
    }
}

fn ids(rows: &[session::SessionRow]) -> Vec<&str> {
    rows.iter().map(|row| row.id.as_str()).collect()
}

fn list_all(conn: &rusqlite::Connection, order: Order) -> Vec<session::SessionRow> {
    session::list_sessions(conn, &SessionQuery { order, ..SessionQuery::default() }).expect("list")
}

fn seed(fixture: &mut Fixture, rows: &[(&str, i64, Option<&str>)]) {
    for (id, updated, title) in rows {
        let mut new = session(id, "global", "/store", *updated);
        new.title = title.map(str::to_owned);
        session::create_session(fixture.db().connection_mut(), &new).expect("create");
    }
}

#[test]
fn the_column_list_and_the_position_names_agree() {
    let fixture = fixture();
    let statement = fixture
        .conn()
        .prepare(&format!("SELECT {SESSION_COLUMNS} FROM session_v2"))
        .expect("prepare");
    let names: Vec<String> = statement.column_names().iter().map(|name| name.to_string()).collect();
    assert_eq!(names, SESSION_NAMES.to_vec());
}

#[test]
fn migrated_root_sessions_are_the_ones_at_the_worktree_or_with_an_empty_path() {
    let fixture = fixture();
    fixture.project("repo", "/repo");
    let conn = fixture.conn();
    for (id, directory, path) in [
        ("ses_legacy", "/repo", None),
        ("ses_root", "/repo", Some("")),
        ("ses_nested", "/repo/src", None),
    ] {
        conn.execute(
            "INSERT INTO session_v2 (id, project_id, slug, directory, path, version, time_created, time_updated) \
             VALUES (?1, 'repo', 'test', ?2, ?3, 'test', 1, 1)",
            (id, directory, path),
        )
        .expect("insert");
    }
    let root = session::list_sessions(
        conn,
        &SessionQuery {
            scope: Scope::Project { id: "repo", subpath: Some("") },
            parent: Some(None),
            ..SessionQuery::default()
        },
    )
    .expect("root");
    let mut root_ids = ids(&root);
    root_ids.sort_unstable();
    assert_eq!(root_ids, ["ses_legacy", "ses_root"]);
    let all = session::list_sessions(
        conn,
        &SessionQuery {
            scope: Scope::Project { id: "repo", subpath: None },
            ..SessionQuery::default()
        },
    )
    .expect("all");
    assert_eq!(all.len(), 3);
}

#[test]
fn lists_by_updated_time_and_id_with_exclusive_two_item_pages_in_either_direction() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(
        &mut fixture,
        &[
            ("ses_d", 20, None),
            ("ses_z", 10, None),
            ("ses_a", 30, None),
            ("ses_c", 20, None),
            ("ses_y", 10, None),
            ("ses_e", 30, None),
            ("ses_b", 20, None),
        ],
    );
    let conn = fixture.conn();
    assert_eq!(
        ids(&list_all(conn, Order::Desc)),
        ["ses_e", "ses_a", "ses_d", "ses_c", "ses_b", "ses_z", "ses_y"]
    );
    assert_eq!(
        ids(&list_all(conn, Order::Asc)),
        ["ses_y", "ses_z", "ses_b", "ses_c", "ses_d", "ses_a", "ses_e"]
    );
    let pages = [
        (Order::Asc, Direction::Next, ["ses_d", "ses_a"]),
        (Order::Asc, Direction::Previous, ["ses_z", "ses_b"]),
        (Order::Desc, Direction::Next, ["ses_b", "ses_z"]),
        (Order::Desc, Direction::Previous, ["ses_a", "ses_d"]),
    ];
    for (order, direction, want) in pages {
        let query = SessionQuery {
            order,
            limit: Some(2),
            anchor: Some(Anchor { id: "ses_c", time: 20, direction }),
            ..SessionQuery::default()
        };
        let rows = session::list_sessions(conn, &query).expect("page");
        assert_eq!(ids(&rows), want, "{order:?} {direction:?}");
    }
}

#[test]
fn title_search_is_case_insensitive_beyond_ascii_and_keeps_like_wildcards() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(
        &mut fixture,
        &[
            ("ses_cyrillic", 10, Some("Тестова сесия")),
            ("ses_ascii", 20, Some("YukiOshi notes")),
            ("ses_percent", 30, Some("100% done")),
            ("ses_underscore", 40, Some("file_name [draft]")),
        ],
    );
    let search = |text: &str| {
        let query = SessionQuery { search: Some(text), ..SessionQuery::default() };
        session::list_sessions(fixture.conn(), &query)
            .expect("search")
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(search("тестова"), ["ses_cyrillic"]);
    assert_eq!(search("ТЕСТОВА СЕСИЯ"), ["ses_cyrillic"]);
    assert_eq!(search("yukioshi"), ["ses_ascii"]);
    assert_eq!(search("YUKIOSHI"), ["ses_ascii"]);
    assert_eq!(search("тест%сия"), ["ses_cyrillic"]);
    assert_eq!(search("YUK_OSHI"), ["ses_ascii"]);
    assert_eq!(search("100%"), ["ses_percent"]);
    assert_eq!(search("file_name"), ["ses_underscore"]);
    assert_eq!(search("[DRAFT]"), ["ses_underscore"]);
    assert!(search("*").is_empty());
    assert!(search("?").is_empty());
}

#[test]
fn the_title_pattern_maps_wildcards_and_keeps_glob_characters_literal() {
    assert_eq!(title_pattern("a%b_c"), "*[aA]*[bB]?[cC]*");
    assert_eq!(title_pattern("*?["), "*[*][?][[]*");
    assert_eq!(title_pattern("ß"), "*ß*");
    assert_eq!(title_pattern("Ä"), "*[Ää]*");
}

#[test]
fn archived_sessions_are_filtered_and_archiving_moves_time_updated() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_a", 10, None), ("ses_b", 20, None)]);
    session::set_archived(fixture.conn(), "ses_a", true, 50).expect("archive");
    let archived = session::list_sessions(
        fixture.conn(),
        &SessionQuery { archived: Some(true), ..SessionQuery::default() },
    )
    .expect("archived");
    assert_eq!(ids(&archived), ["ses_a"]);
    let row = session::get_session(fixture.conn(), "ses_a").expect("get").expect("row");
    assert_eq!((row.time_archived, row.time_updated), (Some(50), 50));
    session::set_archived(fixture.conn(), "ses_a", false, 60).expect("restore");
    let row = session::get_session(fixture.conn(), "ses_a").expect("get").expect("row");
    assert_eq!((row.time_archived, row.time_updated), (None, 60));
    let active = session::list_sessions(
        fixture.conn(),
        &SessionQuery { archived: Some(false), ..SessionQuery::default() },
    )
    .expect("active");
    assert_eq!(active.len(), 2);
}

#[test]
fn a_missing_session_is_absent_and_a_rename_of_it_changes_nothing() {
    let fixture = fixture();
    assert!(session::get_session(fixture.conn(), "ses_missing").expect("get").is_none());
    session::rename_session(fixture.conn(), "ses_missing", "x", 5).expect("rename is not an error");
    assert_eq!(
        fixture
            .conn()
            .query_row("SELECT COUNT(*) FROM session_v2", [], |row| row.get::<_, i64>(0))
            .expect("count"),
        0
    );
}

#[test]
fn messages_page_by_sequence_and_a_cursor_from_another_session_finds_nothing() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_messages", 0, None), ("ses_foreign", 0, None)]);
    let times = [300, 700, 100, 400, 200, 600, 500];
    for (index, created) in times.iter().enumerate() {
        insert_text(
            &mut fixture,
            "ses_messages",
            &format!("msg_{index}"),
            index as i64 + 1,
            *created,
        );
    }
    insert_text(&mut fixture, "ses_foreign", "msg_foreign", 1, 999);
    let page = |order, cursor, kind| MessageQuery {
        session_id: "ses_messages",
        kind,
        order,
        limit: None,
        cursor,
    };
    let all = session::message_rows(fixture.conn(), &page(Order::Desc, None, None)).expect("all");
    assert_eq!(
        all.iter().map(|row| row.seq).collect::<Vec<_>>(),
        (1..=7).rev().collect::<Vec<_>>()
    );
    let after = session::message_rows(
        fixture.conn(),
        &page(Order::Asc, Some(("msg_2", Direction::Next)), None),
    )
    .expect("after");
    assert_eq!(
        after.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["msg_3", "msg_4", "msg_5", "msg_6"]
    );
    let before = session::message_rows(
        fixture.conn(),
        &page(Order::Asc, Some(("msg_4", Direction::Previous)), None),
    )
    .expect("before");
    assert_eq!(
        before.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["msg_0", "msg_1", "msg_2", "msg_3"]
    );
    let foreign = session::message_rows(
        fixture.conn(),
        &page(Order::Asc, Some(("msg_foreign", Direction::Next)), None),
    )
    .expect("foreign");
    assert!(foreign.is_empty(), "a cursor from another session is not found here");
    let typed = session::message_rows(fixture.conn(), &page(Order::Desc, None, Some("assistant")))
        .expect("typed");
    assert!(typed.is_empty());
}

fn insert_text(fixture: &mut Fixture, session_id: &str, id: &str, seq: i64, created: i64) {
    let message = NewMessage {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        kind: "synthetic".to_owned(),
        seq,
        time_created: created,
        time_updated: created,
        data: json!({ "text": id, "time": { "created": created } }),
        parts: Vec::new(),
    };
    session::insert_message(fixture.db().connection_mut(), &message).expect("message");
}

#[test]
fn unknown_fields_survive_a_write_to_another_column() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    let mut new = session("ses_future", "global", "/store", 1);
    new.metadata = Some(json!({ "future": { "kept": [1, 2, 3] }, "label": "one" }));
    new.model = Some(json!({ "id": "m", "providerID": "p", "newField": true }));
    session::create_session(fixture.db().connection_mut(), &new).expect("create");
    session::rename_session(fixture.conn(), "ses_future", "renamed", 2).expect("rename");
    session::add_usage(
        fixture.conn(),
        "ses_future",
        Usage { cost: 0.5, input: 3, ..Usage::default() },
    )
    .expect("usage");
    let row = session::get_session(fixture.conn(), "ses_future").expect("get").expect("row");
    assert_eq!(row.metadata, Some(json!({ "future": { "kept": [1, 2, 3] }, "label": "one" })));
    assert_eq!(row.model, Some(json!({ "id": "m", "providerID": "p", "newField": true })));
    assert_eq!((row.title.as_deref(), row.cost, row.tokens_input), (Some("renamed"), 0.5, 3));
}

#[test]
fn a_stored_json_column_that_is_not_json_is_an_error_not_a_guess() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_bad", 1, None)]);
    fixture
        .conn()
        .execute("UPDATE session_v2 SET metadata = '{not json' WHERE id = 'ses_bad'", [])
        .expect("corrupt");
    assert!(matches!(session::get_session(fixture.conn(), "ses_bad"), Err(SessionError::Json(_))));
}

#[test]
fn a_session_needs_an_existing_project_and_a_free_id() {
    let mut fixture = fixture();
    let orphan = session("ses_orphan", "missing-project", "/store", 1);
    assert!(matches!(
        session::create_session(fixture.db().connection_mut(), &orphan),
        Err(SessionError::Sqlite(_))
    ));
    assert!(session::get_session(fixture.conn(), "ses_orphan").expect("get").is_none());
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_once", 1, None)]);
    let again = session("ses_once", "global", "/store", 2);
    assert!(matches!(
        session::create_session(fixture.db().connection_mut(), &again),
        Err(SessionError::AlreadyExists(_))
    ));
}

#[test]
fn claims_keep_their_first_time_and_release_resets_the_resume_count() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_claim", 5, None)]);
    session::claim(fixture.conn(), "ses_claim", "owner-a", 100).expect("claim");
    session::claim(fixture.conn(), "ses_claim", "owner-b", 200).expect("second claim");
    let row = session::get_session(fixture.conn(), "ses_claim").expect("get").expect("row");
    assert_eq!(
        (row.time_suspended, row.claim_owner.as_deref(), row.time_updated),
        (Some(100), Some("owner-b"), 5)
    );
    assert_eq!(session::count_resume(fixture.conn(), "ses_claim").expect("count"), Some(1));
    assert_eq!(session::count_resume(fixture.conn(), "ses_claim").expect("count"), Some(2));
    assert_eq!(session::count_resume(fixture.conn(), "ses_missing").expect("count"), None);
    session::release(fixture.conn(), "ses_claim").expect("release");
    let row = session::get_session(fixture.conn(), "ses_claim").expect("get").expect("row");
    assert_eq!(
        (row.time_suspended, row.claim_owner, row.resume_attempts, row.time_updated),
        (None, None, 0, 5)
    );
}

#[test]
fn usage_adds_up_and_keeps_time_updated() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_usage", 7, None)]);
    let usage =
        Usage { cost: 0.25, input: 10, output: 2, reasoning: 1, cache_read: 4, cache_write: 1 };
    session::add_usage(fixture.conn(), "ses_usage", usage).expect("first");
    session::add_usage(fixture.conn(), "ses_usage", usage).expect("second");
    let row = session::get_session(fixture.conn(), "ses_usage").expect("get").expect("row");
    assert_eq!(
        (row.cost, row.tokens_input, row.tokens_output, row.tokens_reasoning),
        (0.5, 20, 4, 2)
    );
    assert_eq!((row.tokens_cache_read, row.tokens_cache_write, row.time_updated), (8, 2, 7));
}

#[test]
fn a_message_and_its_parts_are_written_together_or_not_at_all() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_parts", 1, None)]);
    let part = |ordinal| NewPart {
        ordinal,
        kind: "text".to_owned(),
        call_id: None,
        time_created: 1,
        time_updated: 1,
        data: json!({ "type": "text", "text": "hi" }),
    };
    let broken = NewMessage {
        id: "msg_broken".to_owned(),
        session_id: "ses_parts".to_owned(),
        kind: "assistant".to_owned(),
        seq: 1,
        time_created: 1,
        time_updated: 1,
        data: json!({ "content": [] }),
        parts: vec![part(0), part(0)],
    };
    assert!(session::insert_message(fixture.db().connection_mut(), &broken).is_err());
    assert!(session::message(fixture.conn(), "msg_broken").expect("read").is_none());
    assert_eq!(
        fixture
            .conn()
            .query_row("SELECT COUNT(*) FROM session_part", [], |row| row.get::<_, i64>(0))
            .expect("count"),
        0
    );

    let tool = NewPart {
        ordinal: 1,
        kind: "tool".to_owned(),
        call_id: Some("call_1".to_owned()),
        time_created: 1,
        time_updated: 1,
        data: json!({ "type": "tool", "id": "call_1", "name": "shell" }),
    };
    let good = NewMessage { parts: vec![part(0), tool], ..broken };
    session::insert_message(fixture.db().connection_mut(), &good).expect("insert");
    let parts = session::parts_of(fixture.conn(), "msg_broken").expect("parts");
    assert_eq!(
        parts
            .iter()
            .map(|part| (part.ordinal, part.kind.as_str(), part.call_id.is_some()))
            .collect::<Vec<_>>(),
        [(0, "text", false), (1, "tool", true)]
    );
}

#[test]
fn last_model_is_the_newest_assistant_model_and_none_without_one() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_model", 1, None)]);
    assert_eq!(session::last_model(fixture.conn(), "ses_model").expect("none"), None);
    for (seq, model) in [(1, "old"), (2, "new")] {
        let message = NewMessage {
            id: format!("msg_model_{seq}"),
            session_id: "ses_model".to_owned(),
            kind: "assistant".to_owned(),
            seq,
            time_created: seq,
            time_updated: seq,
            data: json!({ "model": { "id": model, "providerID": "p" } }),
            parts: Vec::new(),
        };
        session::insert_message(fixture.db().connection_mut(), &message).expect("insert");
    }
    assert_eq!(
        session::last_model(fixture.conn(), "ses_model").expect("model"),
        Some(json!({ "id": "new", "providerID": "p" }))
    );
}

#[test]
fn a_blob_link_takes_the_new_sequence_and_deleting_the_session_releases_unshared_blobs() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_blob", 1, None), ("ses_other", 1, None)]);
    insert_text(&mut fixture, "ses_blob", "msg_blob", 1, 1);
    insert_text(&mut fixture, "ses_other", "msg_other", 1, 1);
    let conn = fixture.conn();
    for (blob, hash) in [("blob_solo", "aa"), ("blob_shared", "bb")] {
        conn.execute("INSERT INTO blob_v2 (id, hash, mime, bytes, time_created, time_updated) VALUES (?1, ?2, 'image/png', 1, 1, 1)", (blob, hash))
            .expect("blob");
    }
    session::link_blob(conn, "ses_blob", "msg_blob", "blob_solo", 1).expect("link");
    session::link_blob(conn, "ses_blob", "msg_blob", "blob_shared", 1).expect("link");
    session::link_blob(conn, "ses_other", "msg_other", "blob_shared", 1).expect("link other");
    session::link_blob(conn, "ses_blob", "msg_blob", "blob_solo", 9).expect("relink");
    let seq: i64 = conn
        .query_row("SELECT seq FROM blob_ref_v2 WHERE blob_id = 'blob_solo'", [], |row| row.get(0))
        .expect("seq");
    assert_eq!(seq, 9);

    let removed =
        session::delete_session(fixture.db().connection_mut(), "ses_blob").expect("delete");
    assert_eq!(removed, ["aa"]);
    let remaining: Vec<String> = fixture
        .conn()
        .prepare("SELECT id FROM blob_v2 ORDER BY id")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("collect");
    assert_eq!(remaining, ["blob_shared"]);
    assert!(session::get_session(fixture.conn(), "ses_blob").expect("get").is_none());
    assert_eq!(
        fixture
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM session_message WHERE session_id = 'ses_blob'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .expect("count"),
        0
    );
}

#[test]
fn a_legacy_blob_reference_is_released_with_its_session() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_legacy_blob", 1, None)]);
    let conn = fixture.conn();
    conn.execute("INSERT INTO blob (hash, mime, bytes, data, time_created) VALUES ('cc', 'image/png', 1, X'00', 1)", [])
        .expect("legacy blob");
    conn.execute(
        "INSERT INTO blob_ref (session_id, message_id, hash, seq) VALUES ('ses_legacy_blob', 'msg_x', 'cc', 1)",
        [],
    )
    .expect("legacy ref");
    session::delete_session(fixture.db().connection_mut(), "ses_legacy_blob").expect("delete");
    assert_eq!(
        fixture
            .conn()
            .query_row("SELECT COUNT(*) FROM blob WHERE hash = 'cc'", [], |row| row
                .get::<_, i64>(0))
            .expect("count"),
        0
    );
}

#[test]
fn rows_written_before_a_restart_read_the_same_after_it() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    let mut new = session("ses_restart", "global", "/store", 4);
    new.metadata = Some(json!({ "kept": true }));
    session::create_session(fixture.db().connection_mut(), &new).expect("create");
    let before = session::get_session(fixture.conn(), "ses_restart").expect("get").expect("row");
    fixture.reopen();
    let after = session::get_session(fixture.conn(), "ses_restart").expect("get").expect("row");
    assert_eq!(before, after);
    assert!(Path::new(&fixture.file).exists());
}

#[test]
fn a_backwards_page_returns_rows_in_the_order_asked() {
    let mut fixture = fixture();
    fixture.project("global", "/store");
    seed(&mut fixture, &[("ses_1", 1, None), ("ses_2", 2, None), ("ses_3", 3, None)]);
    let query = SessionQuery {
        order: Order::Asc,
        limit: Some(5),
        anchor: Some(Anchor { id: "ses_3", time: 3, direction: Direction::Previous }),
        ..SessionQuery::default()
    };
    let rows = session::list_sessions(fixture.conn(), &query).expect("previous");
    assert_eq!(ids(&rows), ["ses_1", "ses_2"]);
}
