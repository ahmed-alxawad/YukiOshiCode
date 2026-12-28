//! The service state that `/api/info` reports and that decides whether the upstream may be reached.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// The same four states as the TypeScript service status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    Stopping,
    Failed,
}

impl State {
    fn code(self) -> u8 {
        match self {
            Self::Starting => 0,
            Self::Ready => 1,
            Self::Stopping => 2,
            Self::Failed => 3,
        }
    }

    fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Ready,
            2 => Self::Stopping,
            3 => Self::Failed,
            _ => Self::Starting,
        }
    }
}

/// A state shared by every connection. Reads and writes are atomic, so no lock is held across a request.
#[derive(Debug, Clone)]
pub struct Status(Arc<AtomicU8>);

impl Status {
    pub fn new(state: State) -> Self {
        Self(Arc::new(AtomicU8::new(state.code())))
    }

    pub fn get(&self) -> State {
        State::from_code(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, state: State) {
        self.0.store(state.code(), Ordering::Release);
    }
}
