//! The service's messages and events as the session view's model.

use std::collections::HashMap;

use serde_json::Value;

use crate::view::SessionView;
use crate::view::model::{Assistant, Footer, Message, Part, Status, Tool, ToolKind};

/// One tool call as it is so far.
#[derive(Debug, Clone, Default)]
struct Call {
    name: String,
    input: Value,
    content: Value,
    metadata: Value,
    error: Option<String>,
    done: bool,
}

#[derive(Debug, Clone)]
enum Piece {
    Text { ordinal: i64, text: String },
    Reasoning { ordinal: i64, text: String },
    Tool { id: String, call: Box<Call> },
}

/// One assistant turn as it is so far.
#[derive(Debug, Clone, Default)]
struct Turn {
    agent: String,
    model: String,
    pieces: Vec<Piece>,
    started: Option<f64>,
    completed: Option<f64>,
    error: Option<String>,
    interrupted: bool,
}

impl Turn {
    /// An interrupted step is named in the footer, not as an error.
    fn fail(&mut self, error: &Value) {
        match error["message"].as_str() {
            Some("Step interrupted") => self.interrupted = true,
            message => self.error = message.map(str::to_owned),
        }
    }

    fn message(&self) -> Message {
        let parts = self.pieces.iter().map(|piece| match piece {
            Piece::Text { text, .. } => Part::Text(text.clone()),
            Piece::Reasoning { text, .. } => Part::Reasoning(text.clone()),
            Piece::Tool { call, .. } => Part::Tool(tool(call)),
        });
        let duration = self.started.zip(self.completed).map(|(from, to)| to - from);
        Message::Assistant(Assistant {
            agent: self.agent.clone(),
            agent_slot: 0,
            model: self.model.clone(),
            parts: parts.collect(),
            footer: Footer {
                duration_ms: duration.map(|milliseconds| milliseconds.max(0.0) as u64),
                error: self.error.clone(),
                interrupted: self.interrupted,
            },
        })
    }

    fn call(&mut self, id: &str) -> Option<&mut Call> {
        self.pieces.iter_mut().find_map(|piece| match piece {
            Piece::Tool { id: own, call } if own == id => Some(&mut **call),
            _ => None,
        })
    }
}

/// The messages of one session: what was loaded and what the events added.
#[derive(Debug, Default)]
pub struct Transcript {
    session: String,
    /// The position of each message in the view, by its id.
    places: HashMap<String, usize>,
    turns: HashMap<usize, Turn>,
    /// Prompts that wait in the inbox, by their id.
    waiting: HashMap<String, String>,
    pub running: bool,
}

impl Transcript {
    pub fn new(session: &str) -> Self {
        Self { session: session.to_owned(), ..Self::default() }
    }

    /// The file and patch of one edit call, for the question it asks.
    pub(super) fn tool_file(&self, message: &str, id: &str) -> Option<(String, Option<String>)> {
        let turn = self.turns.get(self.places.get(message)?)?;
        let call = turn.pieces.iter().find_map(|piece| match piece {
            Piece::Tool { id: own, call } if own == id => Some(call),
            _ => None,
        })?;
        let file = &call.metadata["files"][0];
        let path = call.input["path"].as_str().or_else(|| file["file"].as_str())?;
        Some((path.to_owned(), file["patch"].as_str().map(str::to_owned)))
    }

    /// Where the view shows one tool call: its message and part.
    pub(super) fn tool_place(&self, message: &str, id: &str) -> Option<(usize, usize)> {
        let place = *self.places.get(message)?;
        let part = self
            .turns
            .get(&place)?
            .pieces
            .iter()
            .position(|piece| matches!(piece, Piece::Tool { id: own, .. } if own == id))?;
        Some((place, part))
    }

    /// Adds loaded messages, oldest first. Kinds the view does not show yet are
    /// left out.
    pub fn load(&mut self, messages: &[Value], view: &mut SessionView) {
        for message in messages {
            let id = text(&message["id"]);
            match message["type"].as_str() {
                Some("user") => self.add_user(&id, text(&message["text"]), view),
                Some("assistant") => self.add_turn(&id, loaded_turn(message), view),
                _ => {}
            }
        }
    }

    fn add_user(&mut self, id: &str, words: String, view: &mut SessionView) {
        if !self.places.contains_key(id) {
            self.places.insert(id.to_owned(), view.message_count());
            view.push(Message::User { text: words });
        }
    }

    fn add_turn(&mut self, id: &str, turn: Turn, view: &mut SessionView) {
        if !self.places.contains_key(id) {
            let place = view.message_count();
            self.places.insert(id.to_owned(), place);
            view.push(turn.message());
            self.turns.insert(place, turn);
        }
    }

    /// Changes one turn and draws it again.
    fn change(&mut self, id: &str, view: &mut SessionView, edit: impl FnOnce(&mut Turn)) {
        let Some(&place) = self.places.get(id) else { return };
        let Some(turn) = self.turns.get_mut(&place) else { return };
        edit(turn);
        view.replace(place, turn.message());
    }

    /// Takes one event of the stream. Returns whether the screen changes.
    pub fn apply(&mut self, event: &Value, view: &mut SessionView) -> bool {
        let data = &event["data"];
        if data["sessionID"].as_str() != Some(self.session.as_str()) {
            return false;
        }
        let kind = event["type"].as_str().unwrap_or_default();
        let id = text(&data["assistantMessageID"]);
        let call = text(&data["id"]);
        let ordinal = data["ordinal"].as_i64().unwrap_or(0);
        let now = event["created"].as_f64();
        match kind {
            "session.inbox.enqueued" if data["item"]["type"] == "user" => {
                let words = text(&data["item"]["payload"]["text"]);
                self.waiting.insert(text(&data["inboxID"]), words);
            }
            "session.inbox.delivered" => {
                let inbox = text(&data["inboxID"]);
                if let Some(words) = self.waiting.remove(&inbox) {
                    self.add_user(&inbox, words, view);
                }
            }
            "session.execution.started" => self.running = true,
            "session.execution.succeeded" => self.running = false,
            "session.execution.failed" | "session.execution.interrupted" => {
                self.running = false;
                let last = self.turns.keys().max().copied();
                if let Some(place) = last
                    && let Some(turn) = self.turns.get_mut(&place)
                {
                    turn.interrupted = kind.ends_with("interrupted");
                    turn.fail(&data["error"]);
                    view.replace(place, turn.message());
                }
            }
            "session.step.started" => {
                let turn = Turn {
                    agent: text(&data["agent"]),
                    model: model(&data["model"]),
                    started: now,
                    ..Turn::default()
                };
                self.add_turn(&id, turn, view);
            }
            "session.step.ended" => self.change(&id, view, |turn| turn.completed = now),
            "session.step.failed" => self.change(&id, view, |turn| {
                turn.completed = now;
                turn.fail(&data["error"]);
            }),
            "session.text.started" => self.change(&id, view, |turn| {
                turn.pieces.push(Piece::Text { ordinal, text: String::new() });
            }),
            "session.reasoning.started" => self.change(&id, view, |turn| {
                turn.pieces.push(Piece::Reasoning { ordinal, text: String::new() });
            }),
            "session.text.delta" => self.delta(&id, ordinal, false, &text(&data["delta"]), view),
            "session.reasoning.delta" => {
                self.delta(&id, ordinal, true, &text(&data["delta"]), view);
            }
            "session.text.ended" => self.change(&id, view, |turn| {
                if let Some(found) = find_text(turn, ordinal, false) {
                    *found = text(&data["text"]);
                }
            }),
            "session.reasoning.ended" => self.change(&id, view, |turn| {
                if let Some(found) = find_text(turn, ordinal, true) {
                    *found = text(&data["text"]);
                }
            }),
            "session.tool.input.started" => self.change(&id, view, |turn| {
                let named = Call { name: text(&data["name"]), ..Call::default() };
                turn.pieces.push(Piece::Tool { id: call.clone(), call: Box::new(named) });
            }),
            "session.tool.called" => self.change(&id, view, |turn| {
                if let Some(found) = turn.call(&call) {
                    found.input = data["input"].clone();
                }
            }),
            "session.tool.success" | "session.tool.failed" => self.change(&id, view, |turn| {
                if let Some(found) = turn.call(&call) {
                    found.done = true;
                    found.content = data["content"].clone();
                    found.metadata = data["metadata"].clone();
                    found.error = data["error"]["message"].as_str().map(str::to_owned);
                }
            }),
            _ => return false,
        }
        true
    }

    /// Adds streamed text. The view parses only the unfinished block again.
    fn delta(
        &mut self,
        id: &str,
        ordinal: i64,
        reasoning: bool,
        piece: &str,
        view: &mut SessionView,
    ) {
        let Some(&place) = self.places.get(id) else { return };
        let Some(turn) = self.turns.get_mut(&place) else { return };
        let part = turn.pieces.iter().position(|found| is_text(found, ordinal, reasoning));
        let Some(text) = find_text(turn, ordinal, reasoning) else { return };
        text.push_str(piece);
        match part {
            Some(part) if !reasoning => view.append_text(place, part, piece),
            _ => view.replace(place, turn.message()),
        }
    }
}

fn is_text(piece: &Piece, wanted: i64, reasoning: bool) -> bool {
    match piece {
        Piece::Text { ordinal, .. } => !reasoning && *ordinal == wanted,
        Piece::Reasoning { ordinal, .. } => reasoning && *ordinal == wanted,
        Piece::Tool { .. } => false,
    }
}

fn find_text(turn: &mut Turn, ordinal: i64, reasoning: bool) -> Option<&mut String> {
    turn.pieces.iter_mut().find(|piece| is_text(piece, ordinal, reasoning)).and_then(|piece| {
        match piece {
            Piece::Text { text, .. } | Piece::Reasoning { text, .. } => Some(text),
            Piece::Tool { .. } => None,
        }
    })
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn model(value: &Value) -> String {
    format!("{}/{}", text(&value["providerID"]), text(&value["id"]))
}

fn loaded_turn(message: &Value) -> Turn {
    let content = message["content"].as_array().map(Vec::as_slice).unwrap_or_default();
    let (mut texts, mut thoughts) = (0, 0);
    let pieces = content.iter().filter_map(|item| match item["type"].as_str()? {
        "text" => {
            texts += 1;
            Some(Piece::Text { ordinal: texts - 1, text: text(&item["text"]) })
        }
        "reasoning" => {
            thoughts += 1;
            Some(Piece::Reasoning { ordinal: thoughts - 1, text: text(&item["text"]) })
        }
        "tool" => {
            let state = &item["state"];
            let call = Call {
                name: text(&item["name"]),
                input: state["input"].clone(),
                content: state["content"].clone(),
                metadata: state["metadata"].clone(),
                error: state["error"]["message"].as_str().map(str::to_owned),
                done: matches!(state["status"].as_str(), Some("completed" | "error")),
            };
            Some(Piece::Tool { id: text(&item["id"]), call: Box::new(call) })
        }
        _ => None,
    });
    let mut turn = Turn {
        agent: text(&message["agent"]),
        model: model(&message["model"]),
        pieces: pieces.collect(),
        started: message["time"]["created"].as_f64(),
        completed: message["time"]["completed"].as_f64(),
        ..Turn::default()
    };
    turn.fail(&message["error"]);
    turn
}

/// The view's tool of a call, read the way the TypeScript session reads it.
fn tool(call: &Call) -> Tool {
    let input = &call.input;
    let metadata = &call.metadata;
    let optional = |value: &Value| value.as_str().map(str::to_owned);
    let output = || {
        let items = call.content.as_array().map(Vec::as_slice).unwrap_or_default();
        items.iter().filter_map(|item| item["text"].as_str()).collect::<Vec<_>>().join("\n")
    };
    let status = match &call.error {
        Some(error) => Status::Failed(error.clone()),
        None if call.done => Status::Completed,
        None => Status::Running,
    };
    let kind = match call.name.as_str() {
        "shell" => ToolKind::Shell {
            command: text(&input["command"]),
            workdir: optional(&input["workdir"]),
            output: output(),
        },
        "read" => ToolKind::Read {
            path: text(&input["path"]),
            offset: input["offset"].as_u64(),
            limit: input["limit"].as_u64(),
            loaded: metadata["loaded"]
                .as_array()
                .map(|items| items.iter().map(text).collect())
                .unwrap_or_default(),
        },
        "grep" => ToolKind::Grep {
            pattern: text(&input["pattern"]),
            path: optional(&input["path"]),
            matches: metadata["matches"].as_u64(),
        },
        "glob" => ToolKind::Glob {
            pattern: text(&input["pattern"]),
            path: optional(&input["path"]),
            count: metadata["count"].as_u64(),
        },
        "edit" => ToolKind::Edit {
            path: text(&input["path"]),
            patch: optional(&metadata["files"][0]["patch"]),
        },
        name => ToolKind::Generic {
            name: name.to_owned(),
            input: input
                .as_object()
                .map(|map| {
                    let shown =
                        |value: &Value| optional(value).unwrap_or_else(|| value.to_string());
                    map.iter()
                        .filter(|(_, value)| !value.is_object() && !value.is_array())
                        .map(|(key, value)| (key.clone(), shown(value)))
                        .collect()
                })
                .unwrap_or_default(),
        },
    };
    Tool { status, kind }
}
