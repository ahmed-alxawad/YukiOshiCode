//! Decides, for one agent, whether a new job may start, how often its quota is read again, and
//! when the user is warned. Pure: the quota left arrives as a value.

use yukioshi_agent_protocol::{AgentKind, Millis};

use crate::{rules, text};

/// What to do with a job that wants to start, or a turn that wants to continue.
#[derive(Debug, Clone, PartialEq)]
pub enum Admission {
    Start,
    /// Waits in the queue. The sentence says why.
    Queue(String),
    /// Held until the quota resets. The sentence says why.
    Hold(String),
}

/// `left` is the percent left of the agent's quota, None when it is unknown. Each running job
/// counts as `rules::JOB_SHARE` percent until a fresh report says otherwise.
pub fn admit(left: Option<f32>, reserve: f32, running: usize) -> Admission {
    let Some(left) = left else {
        return unknown_admission(running);
    };
    if left <= reserve {
        return Admission::Hold(format!(
            "It has {}% left, at or below its {}% reserve. No new turn starts until the quota resets.",
            text::percent(left),
            text::percent(reserve),
        ));
    }
    let free = left - reserve - running as f32 * rules::JOB_SHARE;
    if free < rules::JOB_SHARE {
        return Admission::Queue(format!(
            "{running} jobs are running and each may use about {}% more, which would take it to its {}% reserve. The job waits.",
            text::percent(rules::JOB_SHARE),
            text::percent(reserve),
        ));
    }
    Admission::Start
}

fn unknown_admission(running: usize) -> Admission {
    if running < rules::UNKNOWN_JOBS {
        return Admission::Start;
    }
    Admission::Queue(format!(
        "Its quota is unknown, so at most {} jobs run at once, and {running} are running. The job waits.",
        rules::UNKNOWN_JOBS,
    ))
}

/// How long to wait before reading the quota again. Shorter when many jobs run or little is left.
pub fn check_every(left: Option<f32>, running: usize) -> Millis {
    let low = left.is_some_and(|left| warning_level(left).is_some());
    match (low, running > 1) {
        (true, true) => rules::CHECK_LOW_BUSY,
        (true, false) => rules::CHECK_LOW,
        (false, true) => rules::CHECK_BUSY,
        (false, false) => rules::CHECK_IDLE,
    }
}

/// The lowest warning level that `left` is at or below, if any.
pub fn warning_level(left: f32) -> Option<f32> {
    rules::WARN_LEVELS.iter().copied().find(|level| left <= *level)
}

/// The level to warn about now. `previous` is the level in force at the last check. A level
/// is warned once, and only a lower one is warned again.
pub fn warning_due(previous: Option<f32>, left: f32) -> Option<f32> {
    let level = warning_level(left)?;
    match previous {
        Some(sent) if level >= sent => None,
        _ => Some(level),
    }
}

/// The sentence for a warning, with the reset time.
pub fn warning(
    kind: AgentKind,
    level: f32,
    left: f32,
    resets_at: Option<Millis>,
    now: Millis,
) -> String {
    let name = text::agent_name(kind);
    let reset = match resets_at.filter(|at| *at > now) {
        Some(at) => format!("It resets {}", text::until(now, at)),
        None => "The reset time is unknown".to_string(),
    };
    format!(
        "{name} has {}% of its quota left, at or below {}%. {reset}.",
        text::percent(left),
        text::percent(level),
    )
}
