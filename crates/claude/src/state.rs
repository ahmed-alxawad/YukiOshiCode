//! What the adapter remembers about one session. Shared by the reader task and the session calls.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::Value;
use tokio::sync::oneshot;
use yukioshi_agent_protocol::{Millis, Tokens};

#[derive(Default)]
pub(crate) struct State {
    pub(crate) native_session_id: Option<String>,
    pub(crate) started: bool,
    /// A turn was sent or started and no `result` has come yet.
    pub(crate) turn_open: bool,
    /// Tool calls waiting for their result, by tool-use id.
    pub(crate) tools: HashMap<String, ToolUse>,
    /// Permission requests and questions waiting for an answer, by request id.
    pub(crate) open: HashMap<String, OpenRequest>,
    /// Questions calls waiting for their answers, by the request id of Claude Code.
    pub(crate) calls: HashMap<String, QuestionCall>,
    /// Calls to Claude Code that wait for their `control_response`, by request id.
    pub(crate) waiters: HashMap<String, oneshot::Sender<Result<Value, String>>>,
    /// When the plan limit was last reported to be reached.
    pub(crate) limit_reset: Option<Millis>,
    pub(crate) next_request: u64,
    /// What this process's turns used, added up since it started.
    pub(crate) usage: Tokens,
}

pub(crate) struct ToolUse {
    pub(crate) name: String,
    /// The file an edit tool changes, for the file-change event.
    pub(crate) path: Option<PathBuf>,
    /// Answered with a deny, so its result is a denial and not a failure.
    pub(crate) denied: bool,
}

pub(crate) enum OpenRequest {
    Permission {
        tool_use_id: String,
        input: Value,
    },
    /// One question of a questions call, by its position in the call.
    Question {
        call: String,
        index: usize,
    },
}

/// One `AskUserQuestion` call. Claude Code waits for one reply with the answer to every question,
/// so the questions are asked one after the other and the reply is sent when all are answered.
#[derive(Clone)]
pub(crate) struct QuestionCall {
    /// The request id Claude Code sent, which the reply is written under.
    pub(crate) request_id: String,
    pub(crate) input: Value,
    /// The question texts, which are the keys of the answers.
    pub(crate) questions: Vec<String>,
    /// The open request id of each question.
    pub(crate) ids: Vec<String>,
    pub(crate) answers: Vec<Option<String>>,
}

impl State {
    pub(crate) fn new_request_id(&mut self) -> String {
        self.next_request += 1;
        format!("yukioshi-{}", self.next_request)
    }
}
