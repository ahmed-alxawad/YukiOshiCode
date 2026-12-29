//! Reads of sessions and messages, following `SessionStore` in `packages/core/src/session/store.ts`: the same filters,
//! the same ordering by `time_updated` and `id` for sessions and by `seq` for messages, and the same paging from a
//! cursor or an anchor. Rows come back as stored; decoding a message into the TypeScript message shape is not done
//! here.

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::error::SessionError;
use super::row::{
    MESSAGE_COLUMNS, PART_COLUMNS, SESSION_COLUMNS, message_from_row, part_from_row,
    session_from_row,
};
use super::types::{
    Direction, MessageQuery, MessageRow, Order, PartRow, Scope, SessionQuery, SessionRow,
};

/// The session with `id`, or `None` when there is none.
pub fn get_session(conn: &Connection, id: &str) -> Result<Option<SessionRow>, SessionError> {
    let sql = format!("SELECT {SESSION_COLUMNS} FROM session_v2 WHERE id = ?1");
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([id])?;
    rows.next()?.map(session_from_row).transpose()
}

/// The sessions a query asks for, in the query's order. A `Previous` anchor reads the other way and the result is
/// turned back, so the page still reads in the order asked.
pub fn list_sessions(
    conn: &Connection,
    query: &SessionQuery<'_>,
) -> Result<Vec<SessionRow>, SessionError> {
    let direction = query.anchor.map_or(Direction::Next, |anchor| anchor.direction);
    let order = effective_order(query.order, direction);
    let mut clauses = Clauses::default();
    add_scope(&mut clauses, query.scope);
    if let Some(workspace) = query.workspace_id.filter(|value| !value.is_empty()) {
        clauses.add("workspace_id = ?", [text(workspace)]);
    }
    if let Some(search) = query.search.filter(|value| !value.is_empty()) {
        clauses.add("title GLOB ?", [SqlValue::from(title_pattern(search))]);
    }
    match query.parent {
        Some(None) => clauses.add("parent_id IS NULL", []),
        Some(Some(parent)) => clauses.add("parent_id = ?", [text(parent)]),
        None => {}
    }
    match query.archived {
        Some(true) => clauses.add("time_archived IS NOT NULL", []),
        Some(false) => clauses.add("time_archived IS NULL", []),
        None => {}
    }
    if let Some(anchor) = query.anchor {
        let operator = if order == Order::Asc { ">" } else { "<" };
        clauses.add(
            &format!("(time_updated {operator} ? OR (time_updated = ? AND id {operator} ?))"),
            [SqlValue::from(anchor.time), SqlValue::from(anchor.time), text(anchor.id)],
        );
    }
    let sort = if order == Order::Asc { "ASC" } else { "DESC" };
    let mut sql = format!("SELECT {SESSION_COLUMNS} FROM session_v2");
    clauses.append_where(&mut sql);
    sql.push_str(&format!(" ORDER BY time_updated {sort}, id {sort}"));
    let limit = query.limit.map(SqlValue::from);
    if limit.is_some() {
        sql.push_str(" LIMIT ?");
    }
    let mut values = clauses.values;
    values.extend(limit);
    let mut statement = conn.prepare(&sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next()? {
        sessions.push(session_from_row(row)?);
    }
    if direction == Direction::Previous {
        sessions.reverse();
    }
    Ok(sessions)
}

/// The message rows of a session that a query asks for, by `seq`, with the type filter applied.
pub fn message_rows(
    conn: &Connection,
    query: &MessageQuery<'_>,
) -> Result<Vec<MessageRow>, SessionError> {
    let direction = query.cursor.map_or(Direction::Next, |(_, direction)| direction);
    let order = effective_order(query.order, direction);
    let mut clauses = Clauses::default();
    clauses.add("session_id = ?", [text(query.session_id)]);
    if let Some((cursor, _)) = query.cursor {
        let Some(anchor_seq) = message_seq(conn, query.session_id, cursor)? else {
            return Ok(Vec::new());
        };
        let operator = if order == Order::Asc { ">" } else { "<" };
        clauses.add(&format!("seq {operator} ?"), [SqlValue::from(anchor_seq)]);
    }
    if let Some(kind) = query.kind {
        clauses.add("type = ?", [text(kind)]);
    }
    let sort = if order == Order::Asc { "ASC" } else { "DESC" };
    let mut sql = format!("SELECT {MESSAGE_COLUMNS} FROM session_message");
    clauses.append_where(&mut sql);
    sql.push_str(&format!(" ORDER BY seq {sort}"));
    let limit = query.limit.map(SqlValue::from);
    if limit.is_some() {
        sql.push_str(" LIMIT ?");
    }
    let mut values = clauses.values;
    values.extend(limit);
    let mut statement = conn.prepare(&sql)?;
    let mut rows = statement.query(rusqlite::params_from_iter(values))?;
    let mut messages = Vec::new();
    while let Some(row) = rows.next()? {
        messages.push(message_from_row(row)?);
    }
    if direction == Direction::Previous {
        messages.reverse();
    }
    Ok(messages)
}

/// One message row by id.
pub fn message(conn: &Connection, id: &str) -> Result<Option<MessageRow>, SessionError> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM session_message WHERE id = ?1");
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([id])?;
    rows.next()?.map(message_from_row).transpose()
}

/// The parts of one message, in ordinal order.
pub fn parts_of(conn: &Connection, message_id: &str) -> Result<Vec<PartRow>, SessionError> {
    let sql =
        format!("SELECT {PART_COLUMNS} FROM session_part WHERE message_id = ?1 ORDER BY ordinal");
    let mut statement = conn.prepare_cached(&sql)?;
    let mut rows = statement.query([message_id])?;
    let mut parts = Vec::new();
    while let Some(row) = rows.next()? {
        parts.push(part_from_row(row)?);
    }
    Ok(parts)
}

/// The messages a query asks for, each with its parts in ordinal order.
pub fn messages_with_parts(
    conn: &Connection,
    query: &MessageQuery<'_>,
) -> Result<Vec<(MessageRow, Vec<PartRow>)>, SessionError> {
    message_rows(conn, query)?
        .into_iter()
        .map(|message| {
            let parts = parts_of(conn, &message.id)?;
            Ok((message, parts))
        })
        .collect()
}

/// The model of the newest assistant message, read from its JSON without loading the message. `None` when there is
/// no assistant message or its model is not valid JSON.
pub fn last_model(conn: &Connection, session_id: &str) -> Result<Option<Value>, SessionError> {
    let text: Option<Option<String>> = conn
        .query_row(
            "SELECT json_extract(data, '$.model') FROM session_message \
             WHERE session_id = ?1 AND type = 'assistant' ORDER BY seq DESC LIMIT 1",
            [session_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(text.flatten().and_then(|text| serde_json::from_str(&text).ok()))
}

fn message_seq(
    conn: &Connection,
    session_id: &str,
    message_id: &str,
) -> Result<Option<i64>, SessionError> {
    let seq = conn
        .query_row(
            "SELECT seq FROM session_message WHERE session_id = ?1 AND id = ?2",
            [session_id, message_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(seq)
}

/// The order a page reads in: a backwards read flips the requested order.
fn effective_order(requested: Order, direction: Direction) -> Order {
    match (direction, requested) {
        (Direction::Next, order) => order,
        (Direction::Previous, Order::Asc) => Order::Desc,
        (Direction::Previous, Order::Desc) => Order::Asc,
    }
}

fn add_scope(clauses: &mut Clauses, scope: Scope<'_>) {
    match scope {
        Scope::All => {}
        Scope::Directory(directory) => clauses.add("directory = ?", [text(directory)]),
        Scope::Project { id, subpath } => {
            clauses.add("project_id = ?", [text(id)]);
            match subpath {
                None => {}
                // A row whose path was never set (V1 data) is at the root only when its directory is the project's
                // worktree, so the root also matches those rows.
                Some("") => clauses.add(
                    "(path = ? OR (path IS NULL AND directory = (SELECT worktree FROM project WHERE id = ?)))",
                    [text(""), text(id)],
                ),
                Some(path) => clauses.add("path = ?", [text(path)]),
            }
        }
    }
}

/// The WHERE conditions of one query and their values, in the order the placeholders appear.
#[derive(Default)]
struct Clauses {
    parts: Vec<String>,
    values: Vec<SqlValue>,
}

impl Clauses {
    fn add(&mut self, clause: &str, values: impl IntoIterator<Item = SqlValue>) {
        self.parts.push(clause.to_owned());
        self.values.extend(values);
    }

    fn append_where(&self, sql: &mut String) {
        if !self.parts.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&self.parts.join(" AND "));
        }
    }
}

/// A text parameter.
fn text(value: &str) -> SqlValue {
    SqlValue::Text(value.to_owned())
}

/// The GLOB pattern for a title search. SQLite's LIKE folds case for ASCII only, so each cased letter becomes a
/// character class of its case forms, and the LIKE wildcards `%` and `_` keep their meaning. GLOB metacharacters that
/// are not wildcards are wrapped in a class so they match literally, as they did under LIKE.
pub fn title_pattern(search: &str) -> String {
    let mut pattern = String::from("*");
    for character in search.chars() {
        match character {
            '%' => pattern.push('*'),
            '_' => pattern.push('?'),
            other => push_case_insensitive(&mut pattern, other),
        }
    }
    pattern.push('*');
    pattern
}

fn push_case_insensitive(pattern: &mut String, character: char) {
    let mut forms: Vec<String> = Vec::new();
    for form in [
        character.to_string(),
        character.to_lowercase().collect(),
        character.to_uppercase().collect::<String>(),
    ] {
        if form.chars().count() == 1 && !forms.contains(&form) {
            forms.push(form);
        }
    }
    if forms.len() > 1 {
        pattern.push('[');
        pattern.push_str(&forms.concat());
        pattern.push(']');
    } else if "*?[".contains(character) {
        pattern.push('[');
        pattern.push(character);
        pattern.push(']');
    } else {
        pattern.push(character);
    }
}
