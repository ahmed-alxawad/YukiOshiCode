//! The permission mode of a session, read from the session and its ancestors, and what each mode answers.
//!
//! A mode only settles a question. `auto` and `auto-all` answer it with yes, `plan` and `review` can only refuse more.
//! Hard blocks, deny rules and forced questions come first, in the service that calls these functions.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::policy::EXPLICIT_ACTIONS;
use crate::risk::{self, Level};
use crate::rule::Mode;

/// The refusal a plan mode call receives.
pub const PLAN_REFUSAL: &str = "Plan mode refused this tool call: plan mode only allows read-only actions. Keep planning with read-only tools, or ask the user to leave plan mode.";

/// What the stored sessions say about one session: its parent and the mode it stores, when they are set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredSession {
    pub parent_id: Option<String>,
    pub permission_mode: Option<Mode>,
}

/// The mode that holds for a session. The session's own mode is considered, then its ancestors'. Plan anywhere up the
/// chain wins, then review, so a child is never looser than the session that started it. Otherwise the nearest stored
/// mode counts, and a session with none is manual.
pub fn resolve(lookup: impl Fn(&str) -> Option<StoredSession>, session_id: &str) -> Mode {
    let mut seen = HashSet::new();
    let mut modes = Vec::new();
    let mut current = Some(session_id.to_string());
    while let Some(id) = current.take() {
        if !seen.insert(id.clone()) {
            break;
        }
        let session = lookup(&id).unwrap_or_default();
        if let Some(mode) = session.permission_mode {
            modes.push(mode);
        }
        current = session.parent_id;
    }
    if modes.contains(&Mode::Plan) {
        return Mode::Plan;
    }
    if modes.contains(&Mode::Review) {
        return Mode::Review;
    }
    modes.first().copied().unwrap_or(Mode::Manual)
}

/// True for a request that only reads. A tool of an MCP server never counts, whatever its name looks like.
pub fn is_low_risk(
    action: &str,
    resources: &[&str],
    metadata: Option<&Map<String, Value>>,
) -> bool {
    if metadata.is_some_and(|map| map.contains_key("mcp")) {
        return false;
    }
    risk::classify(action, resources) == Level::Low
}

/// True when the mode answers a plain question with yes. Actions that only a rule naming them grants keep asking.
pub fn approves(mode: Mode, action: &str, low_risk: bool) -> bool {
    if EXPLICIT_ACTIONS.contains(&action) {
        return false;
    }
    match mode {
        Mode::AutoAll => true,
        Mode::Auto => low_risk,
        Mode::Manual | Mode::Plan | Mode::Review => false,
    }
}
