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
/// A finished job leaves memory once it has been quiet this long. The store keeps it, and a call
/// that names it reads it back.
pub const EVICT_AFTER: Millis = 2 * MINUTE;
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

pub fn patience(in_tool: bool) -> Millis {
    if in_tool { STALL_IN_TOOL } else { STALL }
}

/// Forgets restarts older than the window and those from after `now`, when the clock was set
/// back, then tells whether one more is allowed.
pub fn may_restart(restarts: &mut VecDeque<Millis>, fruitless: u32, now: Millis) -> bool {
    restarts.retain(|at| *at <= now && now - *at < RESTART_WINDOW);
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

/// Why a job may not take another turn: the turns it has counted, and the turns it has been sent
/// and has not finished, use up its turn limit.
pub fn turns_used_up(limits: Limits, counted: u32, running: u32) -> Option<String> {
    let limit = limits.turns?;
    let used = counted.saturating_add(running);
    (used >= limit).then(|| format!("the job has used its {limit} turns"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Millis = 60 * MINUTE;

    #[test]
    fn restarts_recorded_after_the_clock_was_set_back_do_not_block_a_restart() {
        let now = 2 * HOUR;
        let mut restarts = VecDeque::from(vec![3 * HOUR; MAX_RESTARTS]);
        assert!(may_restart(&mut restarts, 0, now));
        assert!(restarts.is_empty());
    }

    #[test]
    fn restarts_inside_the_window_still_block() {
        let now = 2 * HOUR;
        let mut restarts = VecDeque::from(vec![now - MINUTE; MAX_RESTARTS]);
        assert!(!may_restart(&mut restarts, 0, now));
    }

    #[test]
    fn messages_that_are_sent_count_towards_the_turn_limit() {
        let limits = Limits { turns: Some(2), ..Limits::default() };
        assert_eq!(turns_used_up(limits, 1, 0), None);
        assert!(turns_used_up(limits, 1, 1).is_some());
        assert_eq!(turns_used_up(Limits::default(), 9, 9), None);
    }
}
