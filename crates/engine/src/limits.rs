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
/// How long a job is held when nobody knows the reset time (as in Hermes).
pub const COOLDOWN: Millis = 5 * MINUTE;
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

/// Why the job is over one of its limits, if it is. The turn limit is checked at the end of a turn.
pub fn exceeded(limits: Limits, active: Millis, cost: Option<f64>) -> Option<String> {
    if let Some(minutes) = limits.minutes.filter(|limit| active >= Millis::from(*limit) * MINUTE) {
        return Some(format!("the time limit of {minutes} minutes is reached"));
    }
    let limit = limits.cost_usd?;
    let cost = cost.filter(|cost| *cost >= limit)?;
    Some(format!("the cost limit of {limit} USD is reached ({cost:.2} USD used)"))
}
