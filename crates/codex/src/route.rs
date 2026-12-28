//! The state of one Codex session: its turn, its waiting messages and its open permission requests.

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::Mutex,
};

use serde_json::Value;
use tokio::sync::mpsc;
use yukioshi_agent_protocol::{
    AdapterEvent, AgentError, EventBody, Level, Outcome, SendMode, Tokens, TurnEnd,
};

use crate::{conn::lock, policy::CodexSettings};

/// Messages that wait for the running turn. Bounded, so a loop cannot fill memory.
const MAX_QUEUED: usize = 8;

/// File paths of recent `fileChange` items, kept for the approvals that come after them.
const MAX_REMEMBERED_ITEMS: usize = 256;

/// Everything a session needs to start its turns the same way every time.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub output_schema: Option<Value>,
    pub settings: CodexSettings,
    /// Thread settings that give the job its own job tools, when the job has them.
    pub job_config: Option<Value>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Turn {
    #[default]
    Idle,
    /// `turn/start` has been sent and its id is not known yet. The number tells this start apart
    /// from an earlier one whose answer may still arrive.
    Starting(u64),
    Active(String),
}

#[derive(Debug, Clone)]
pub struct OpenRequest {
    /// The id the server chose, sent back unchanged (a number or a string).
    pub server_id: Value,
    /// Set when a subagent asked.
    pub parent_tool: Option<String>,
}

#[derive(Debug, Default)]
pub struct RouteState {
    pub turn: Turn,
    pub next_start: u64,
    pub queue: VecDeque<String>,
    /// Keyed by the id the contract shows, which includes the app-server process it came from.
    pub open: BTreeMap<String, OpenRequest>,
    pub files: VecDeque<(String, Vec<PathBuf>)>,
    /// The last collaboration tool call of the session. Subagent events belong to it.
    pub collab: Option<String>,
    /// What the session's own model calls used since it opened.
    pub usage: Tokens,
    /// Set by the session's first turn. Codex repeats the last usage of a resumed thread before
    /// that turn, and those figures belong to the past, so they are not counted.
    pub turn_started: bool,
}

/// What `send` has to do with a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Dispatch {
    StartTurn(u64),
    Steer(String),
    Queued,
}

pub struct Route {
    pub thread: String,
    pub config: SessionConfig,
    events: mpsc::Sender<AdapterEvent>,
    state: Mutex<RouteState>,
}

impl Route {
    pub fn new(thread: String, config: SessionConfig, events: mpsc::Sender<AdapterEvent>) -> Self {
        Self { thread, config, events, state: Mutex::new(RouteState::default()) }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, RouteState> {
        lock(&self.state)
    }

    /// Hands events to the session. A session whose receiver is gone simply stops receiving.
    pub async fn emit(&self, events: Vec<AdapterEvent>) {
        for event in events {
            if self.events.send(event).await.is_err() {
                return;
            }
        }
    }

    /// Decides what a new message needs, and records it. Called with the state lock held.
    pub fn dispatch(
        state: &mut RouteState,
        mode: SendMode,
        text: &str,
    ) -> Result<Dispatch, AgentError> {
        match (&state.turn, mode) {
            (Turn::Idle, _) => Ok(Dispatch::StartTurn(begin_turn(state))),
            (Turn::Active(id), SendMode::Steer) => Ok(Dispatch::Steer(id.clone())),
            _ => queue(state, text),
        }
    }

    /// Records that a turn ended. Returns false for a turn that is not the running one.
    pub fn turn_ended(state: &mut RouteState, turn_id: Option<&str>) -> bool {
        let matches = match (&state.turn, turn_id) {
            (Turn::Active(active), Some(id)) => active == id,
            _ => true,
        };
        if matches {
            state.turn = Turn::Idle;
        }
        matches
    }

    /// Starts the next waiting message, if no turn is running.
    pub fn next_queued(state: &mut RouteState) -> Option<(String, u64)> {
        if state.turn != Turn::Idle {
            return None;
        }
        let text = state.queue.pop_front()?;
        Some((text, begin_turn(state)))
    }

    /// Remembers which files an item changes, so that the approval for it can name them.
    pub fn remember_files(state: &mut RouteState, item_id: &str, paths: Vec<PathBuf>) {
        state.files.push_back((item_id.to_string(), paths));
        while state.files.len() > MAX_REMEMBERED_ITEMS {
            state.files.pop_front();
        }
    }

    pub fn files_of(state: &RouteState, item_id: &str) -> Option<Vec<PathBuf>> {
        state.files.iter().rev().find(|(id, _)| id == item_id).map(|(_, paths)| paths.clone())
    }

    /// Closes what the lost process had open. Tells whether a turn was running; the caller decides
    /// how it ends, since an unexpected death restarts the session and a wanted stop fails the turn.
    pub fn lost(&self) -> (Vec<AdapterEvent>, bool) {
        let mut state = self.state();
        let events = close_open_requests(&mut state);
        let was_open = state.turn != Turn::Idle;
        state.turn = Turn::Idle;
        (events, was_open)
    }
}

/// The turn a stopped process leaves unfinished, failed with the reason.
pub fn failed_turn(reason: &str) -> AdapterEvent {
    let end = TurnEnd {
        outcome: Outcome::Failed,
        structured: None,
        error: Some(reason.into()),
        resets_at: None,
    };
    event(EventBody::TurnEnd(end), None)
}

/// A turn ends the requests it still had open. The server answers them only when it ends the turn.
pub fn close_open_requests(state: &mut RouteState) -> Vec<AdapterEvent> {
    let open = std::mem::take(&mut state.open);
    open.into_iter()
        .map(|(id, open)| event(EventBody::RequestClosed { id, answer: None }, open.parent_tool))
        .collect()
}

/// Marks a turn as starting and returns the number that tells this start apart from earlier ones.
pub fn begin_turn(state: &mut RouteState) -> u64 {
    state.next_start += 1;
    state.turn = Turn::Starting(state.next_start);
    state.next_start
}

fn queue(state: &mut RouteState, text: &str) -> Result<Dispatch, AgentError> {
    if state.queue.len() >= MAX_QUEUED {
        return Err(AgentError::Protocol(format!(
            "{MAX_QUEUED} messages already wait for the running turn; wait for it to end"
        )));
    }
    state.queue.push_back(text.to_string());
    Ok(Dispatch::Queued)
}

/// The notice for a steer that could not join the running turn and waits in the queue instead.
/// Said to the user, so that a steer is never silently turned into a queued message.
pub fn steer_notice(mode: SendMode, dispatch: &Dispatch) -> Option<AdapterEvent> {
    match (mode, dispatch) {
        (SendMode::Steer, Dispatch::Queued) => Some(event(
            EventBody::Notice {
                level: Level::Info,
                text: "the turn is still starting, so the message waits in the queue instead of steering it"
                    .into(),
            },
            None,
        )),
        _ => None,
    }
}

pub fn event(body: EventBody, parent_tool: Option<String>) -> AdapterEvent {
    AdapterEvent { parent_tool, body }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steer_that_queues_is_announced_and_nothing_else_is() {
        let notice = steer_notice(SendMode::Steer, &Dispatch::Queued).expect("a notice");
        assert!(matches!(notice.body, EventBody::Notice { level: Level::Info, .. }));
        assert!(steer_notice(SendMode::Queue, &Dispatch::Queued).is_none());
        assert!(steer_notice(SendMode::Steer, &Dispatch::Steer("t1".into())).is_none());
        assert!(steer_notice(SendMode::Steer, &Dispatch::StartTurn(1)).is_none());
    }

    #[test]
    fn idle_sessions_start_a_turn_and_busy_ones_queue_or_steer() {
        let mut state = RouteState::default();
        assert_eq!(
            Route::dispatch(&mut state, SendMode::Queue, "a").ok(),
            Some(Dispatch::StartTurn(1))
        );
        assert_eq!(state.turn, Turn::Starting(1));
        assert_eq!(Route::dispatch(&mut state, SendMode::Steer, "b").ok(), Some(Dispatch::Queued));
        state.turn = Turn::Active("t1".into());
        assert_eq!(
            Route::dispatch(&mut state, SendMode::Steer, "c").ok(),
            Some(Dispatch::Steer("t1".into()))
        );
        assert_eq!(Route::dispatch(&mut state, SendMode::Queue, "d").ok(), Some(Dispatch::Queued));
        assert_eq!(state.queue.len(), 2);
    }

    #[test]
    fn the_queue_is_bounded() {
        let mut state = RouteState { turn: Turn::Active("t".into()), ..RouteState::default() };
        for _ in 0..MAX_QUEUED {
            assert!(Route::dispatch(&mut state, SendMode::Queue, "x").is_ok());
        }
        assert!(Route::dispatch(&mut state, SendMode::Queue, "x").is_err());
    }

    #[test]
    fn a_finished_turn_hands_over_the_next_queued_message() {
        let mut state = RouteState { turn: Turn::Active("t1".into()), ..RouteState::default() };
        state.queue.push_back("next".into());
        assert!(!Route::turn_ended(&mut state, Some("other")));
        assert_eq!(state.turn, Turn::Active("t1".into()));
        assert!(Route::turn_ended(&mut state, Some("t1")));
        assert_eq!(Route::next_queued(&mut state), Some(("next".into(), 1)));
        assert_eq!(state.turn, Turn::Starting(1));
        assert_eq!(Route::next_queued(&mut state), None);
    }

    #[test]
    fn remembered_files_are_found_by_item() {
        let mut state = RouteState::default();
        Route::remember_files(&mut state, "item-1", vec![PathBuf::from("/w/a")]);
        assert_eq!(Route::files_of(&state, "item-1"), Some(vec![PathBuf::from("/w/a")]));
        assert_eq!(Route::files_of(&state, "item-2"), None);
        for n in 0..MAX_REMEMBERED_ITEMS {
            Route::remember_files(&mut state, &format!("x{n}"), Vec::new());
        }
        assert_eq!(Route::files_of(&state, "item-1"), None);
    }
}
