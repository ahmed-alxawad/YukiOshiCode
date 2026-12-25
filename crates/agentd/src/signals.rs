//! Waits to be told to end. Listening starts before the first client is let in, so that no signal
//! can end the program unprepared.

use std::io;

#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};

#[cfg(unix)]
pub struct Signals([Signal; 3]);

#[cfg(unix)]
impl Signals {
    pub fn listen() -> io::Result<Self> {
        Ok(Self([
            signal(SignalKind::terminate())?,
            signal(SignalKind::interrupt())?,
            signal(SignalKind::hangup())?,
        ]))
    }

    pub async fn ended(&mut self) {
        let [terminate, interrupt, hangup] = &mut self.0;
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
        }
    }
}

#[cfg(windows)]
use tokio::signal::windows::{self, CtrlC, CtrlClose, CtrlShutdown};

#[cfg(windows)]
pub struct Signals(CtrlC, CtrlClose, CtrlShutdown);

#[cfg(windows)]
impl Signals {
    pub fn listen() -> io::Result<Self> {
        Ok(Self(windows::ctrl_c()?, windows::ctrl_close()?, windows::ctrl_shutdown()?))
    }

    pub async fn ended(&mut self) {
        tokio::select! {
            _ = self.0.recv() => {}
            _ = self.1.recv() => {}
            _ = self.2.recv() => {}
        }
    }
}
