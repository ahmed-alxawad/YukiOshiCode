//! The numbers the engine keeps to.

use std::{collections::VecDeque, time::Duration};

use yukioshi_agent_protocol::{Limits, Millis};

const MINUTE: Millis = 60_000;

/// A working agent that says nothing for this long is restarted.
pub const STALL: Millis = 10 * MINUTE;
/// A tool call, such as a long build, may be silent for longer (Hermes waits an hour for a
/// heartbeat).
pub const STALL_IN_TOOL: Millis = 60 * MINUTE;
/// Restarts allowed within the window, and in a row without progress.
pub const MAX_RESTARTS: usize = 3;
pub const RESTART_WINDOW: Millis = 10 * MINUTE;
/// When neither the agent nor its usage gives a reset time, a held job tries again after this
/// long, this many times.
pub const BLIND_WAIT: Millis = 15 * MINUTE;
pub const BLIND_TRIES: u32 = 3;
pub const IDLE_CLOSE: Millis = 5 * MINUTE;
/// Time between two ticks that means the computer slept.
pub const SLEEP_GAP: Millis = 5 * MINUTE;
pub const SWEEP_EVERY: Millis = 60 * MINUTE;
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn patience(in_tool: bool) -> Millis {
    if in_tool { STALL_IN_TOOL } else { STALL }
}

/// Forgets restarts older than the window, then tells whether one more is allowed.
pub fn may_restart(restarts: &mut VecDeque<Millis>, fruitless: u32, now: Millis) -> bool {
    restarts.retain(|at| now.saturating_sub(*at) < RESTART_WINDOW);
    restarts.len() < MAX_RESTARTS && (fruitless as usize) < MAX_RESTARTS
}

/// Takes whole minutes of work off what is left of the time limit. True when that changed.
pub fn count(worked: &mut Millis, passed: Millis, left: &mut Option<u32>) -> bool {
    let Some(left) = left else { return false };
    *worked += passed;
    let minutes = u32::try_from(*worked / MINUTE).unwrap_or(u32::MAX);
    *worked %= MINUTE;
    *left = left.saturating_sub(minutes);
    minutes > 0
}

/// Why the job is over one of its limits, if it is. The turn limit is checked at the end of a turn.
pub fn exceeded(limits: Limits, cost: Option<f64>) -> Option<String> {
    if limits.minutes == Some(0) {
        return Some("the time limit is reached".into());
    }
    let limit = limits.cost_usd?;
    let cost = cost.filter(|cost| *cost >= limit)?;
    Some(format!("the cost limit of {limit} USD is reached ({cost:.2} USD used)"))
}
