//! When old jobs may be deleted. A wall clock that was set ahead looks like weeks gone by, so one
//! reading of it never deletes anything: it is compared with the time the backend ran, and with
//! what the last sweep saved.

use yukioshi_agent_protocol::{Millis, SweepMark};

const DAY: Millis = 24 * 60 * 60 * 1000;
/// How far the clock may move beyond the running time between two sweeps.
const JUMP: Millis = DAY;
/// How long the computer may have been off before the clock is doubted.
const AWAY: Millis = 7 * DAY;
/// How long the backend runs with a steady clock before it deletes again.
const HOLD: Millis = DAY;

pub(crate) struct SweepGuard {
    /// The wall clock and the running time at the last look.
    last: (Millis, Millis),
    /// The running time before which nothing is deleted.
    until: Option<Millis>,
}

impl SweepGuard {
    /// `mark` is what was saved; `jobs` says whether the store holds jobs. Jobs without a
    /// readable mark have no time to compare with, so they are held as well.
    pub fn new(mark: Option<Option<SweepMark>>, jobs: bool, now: Millis, running: Millis) -> Self {
        let hold = match mark {
            Some(Some(mark)) if now.saturating_sub(mark.seen) <= AWAY => mark.hold.min(HOLD),
            Some(None) if !jobs => 0,
            _ => HOLD,
        };
        if hold > 0 {
            tracing::warn!("the age of old jobs is in doubt: none is deleted for now");
        }
        let until = (hold > 0).then(|| running.saturating_add(hold));
        Self { last: (now, running), until }
    }

    /// Looks at the clock before a sweep. Returns what to save, and whether to delete.
    pub fn look(&mut self, now: Millis, running: Millis) -> (SweepMark, bool) {
        let (wall, ran) = self.last;
        self.last = (now, running);
        if now.saturating_sub(wall) > running.saturating_sub(ran).saturating_add(JUMP) {
            tracing::warn!("the clock jumped ahead: no old job is deleted for the next 24 hours");
            self.until = Some(running.saturating_add(HOLD));
        }
        if self.until.is_some_and(|until| until <= running) {
            self.until = None;
        }
        let hold = self.until.map_or(0, |until| until - running);
        (SweepMark { seen: now, hold }, hold == 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WALL: Millis = 1_800_000_000_000;
    const MINUTE: Millis = 60 * 1000;
    const HOUR: Millis = 60 * MINUTE;

    /// A guard whose last sweep was saved a moment ago with no hold, as after a clean shutdown.
    fn steady_guard() -> SweepGuard {
        let mark = SweepMark { seen: WALL, hold: 0 };
        SweepGuard::new(Some(Some(mark)), true, WALL, 0)
    }

    /// Expected when the running time counts the time the computer sleeps (it moves with the wall
    /// clock): a 3-day sleep moves both by 3 days, which is no jump, so the next sweep deletes as
    /// it does on a steady clock.
    #[test]
    fn a_sleep_that_running_time_counts_is_not_a_clock_jump() {
        let mut guard = steady_guard();
        let (_, delete) = guard.look(WALL + HOUR, HOUR);
        assert!(delete);

        let woke = HOUR + 3 * DAY;
        let (mark, delete) = guard.look(WALL + woke, woke);

        assert!(delete, "a sleep that both clocks count is not a jump");
        assert_eq!(mark.hold, 0);
    }

    /// Expected when the running time does not count the sleep (it stands still while the wall
    /// clock moves on, as CLOCK_MONOTONIC and mach time do): the 3-day sleep looks like a jump of
    /// 3 days, so nothing is deleted for 24 hours of running time. Deletion resumes once that time
    /// has passed, and not before.
    #[test]
    fn a_sleep_that_running_time_does_not_count_holds_deletion_for_a_day() {
        let mut guard = steady_guard();
        guard.look(WALL + HOUR, HOUR);

        let woke = HOUR + MINUTE;
        let (mark, delete) = guard.look(WALL + HOUR + 3 * DAY, woke);
        assert!(!delete, "a sleep that running time does not count looks like a jump");
        assert_eq!(mark.hold, DAY);

        let (mark, delete) = guard.look(WALL + HOUR + 3 * DAY + 23 * HOUR, woke + 23 * HOUR);
        assert!(!delete, "the hold lasts 24 hours of running time");
        assert_eq!(mark.hold, HOUR);

        let (mark, delete) = guard.look(WALL + HOUR + 3 * DAY + 24 * HOUR, woke + DAY);
        assert!(delete, "the hold is over after 24 hours of running time");
        assert_eq!(mark.hold, 0);
    }
}
