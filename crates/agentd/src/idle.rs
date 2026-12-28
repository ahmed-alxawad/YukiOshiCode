//! The backend ends when nobody has needed it for a while.

use yukioshi_agent_protocol::Millis;

pub const IDLE_END: Millis = 10 * 60_000;

#[derive(Default)]
pub struct Idle {
    since: Option<Millis>,
}

impl Idle {
    /// Whether there has been no client and no unfinished job for long enough.
    pub fn over(&mut self, now: Millis, busy: bool, clients: usize) -> bool {
        if busy || clients > 0 {
            self.since = None;
            return false;
        }
        now.saturating_sub(*self.since.get_or_insert(now)) >= IDLE_END
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_only_after_ten_quiet_minutes_in_a_row() {
        let mut idle = Idle::default();
        assert!(!idle.over(0, false, 0));
        assert!(!idle.over(IDLE_END - 1, false, 1));
        assert!(!idle.over(IDLE_END, false, 0));
        assert!(!idle.over(IDLE_END * 2 - 1, false, 0));
        assert!(idle.over(IDLE_END * 2, false, 0));
        assert!(!idle.over(IDLE_END * 3, true, 0));
    }
}
