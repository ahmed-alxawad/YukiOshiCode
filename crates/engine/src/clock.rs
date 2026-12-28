//! Wall-clock time. A trait, so that tests can move it by hand.

use std::time::{SystemTime, UNIX_EPOCH};

use std::sync::LazyLock;
use std::time::Instant;

use yukioshi_agent_protocol::Millis;

pub trait Clock: Send + Sync {
    fn now(&self) -> Millis;
    /// How long this backend has been running, from a clock that nobody can set.
    fn running(&self) -> Millis;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn running(&self) -> Millis {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed().as_millis() as Millis
    }

    fn now(&self) -> Millis {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_millis() as Millis)
            .unwrap_or_default()
    }
}
