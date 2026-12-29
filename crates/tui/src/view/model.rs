//! Plain data the session view draws. The caller turns its own message type
//! into these values, so the view never depends on the server's types.

/// One entry of the transcript, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    User { text: String },
    Assistant(Assistant),
}

/// An assistant turn: its parts in order, then its footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assistant {
    /// The agent's name, shown in the footer.
    pub agent: String,
    /// The agent's position in the list of agents; it picks the agent's colour.
    pub agent_slot: usize,
    /// The model's display name, shown in the footer.
    pub model: String,
    pub parts: Vec<Part>,
    pub footer: Footer,
}

/// The line under an assistant turn: duration, error and interruption.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Footer {
    pub duration_ms: Option<u64>,
    pub error: Option<String>,
    pub interrupted: bool,
}

/// One part of an assistant turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Reasoning(String),
    Tool(Tool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub status: Status,
    pub kind: ToolKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Running,
    Completed,
    Failed(String),
}

/// The tools the view knows how to show. Any other tool is `Generic`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolKind {
    Shell {
        command: String,
        workdir: Option<String>,
        output: String,
    },
    Read {
        path: String,
        offset: Option<u64>,
        limit: Option<u64>,
        loaded: Vec<String>,
    },
    Grep {
        pattern: String,
        path: Option<String>,
        matches: Option<u64>,
    },
    Glob {
        pattern: String,
        path: Option<String>,
        count: Option<u64>,
    },
    Edit {
        path: String,
        patch: Option<String>,
    },
    Generic {
        name: String,
        /// Primitive inputs only, in the order the caller gives them.
        input: Vec<(String, String)>,
    },
}
