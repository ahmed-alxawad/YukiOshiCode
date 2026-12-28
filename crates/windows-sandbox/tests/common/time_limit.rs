//! A limit per test: a test that runs longer ends the whole run and names itself, so a hang is
//! visible in the log instead of holding the job until it is cancelled.

use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(300);

/// Keeps the limit for as long as it is held. Dropping it, at the end of the test, cancels it.
pub struct TimeLimit(#[allow(dead_code)] Sender<()>);

pub fn time_limit(name: &'static str) -> TimeLimit {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(RecvTimeoutError::Timeout) = wait.recv_timeout(LIMIT) {
            eprintln!("test {name} did not finish within {LIMIT:?}; ending the run");
            std::process::exit(101);
        }
    });
    TimeLimit(done)
}
