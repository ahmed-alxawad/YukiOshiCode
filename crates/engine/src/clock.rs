//! Wall-clock time. A trait, so that tests can move it by hand.

use std::time::{SystemTime, UNIX_EPOCH};

use yukioshi_agent_protocol::Millis;

pub trait Clock: Send + Sync {
    fn now(&self) -> Millis;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Millis {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_millis() as Millis)
            .unwrap_or_default()
    }
}
