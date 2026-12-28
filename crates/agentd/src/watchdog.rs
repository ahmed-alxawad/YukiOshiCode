//! The start-up watchdog. A backend that is not ready to serve within the limit exits by itself, with
//! one line on stderr and a non-zero code, so that its client or a service manager can start it again.
//! It only watches the start: once the backend is ready it ends, and nothing is stopped after that.

use std::{
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

/// The exit code of a start that did not get ready in time (`EX_TEMPFAIL`: try again later).
pub const EXIT_CODE: u8 = 75;

/// The longest a start may take. Generous: a slow disk or a first-run migration may take minutes.
pub const LIMIT: Duration = Duration::from_secs(300);

/// Held by the start path. Calling `ready` ends the watch; so does dropping it.
pub struct Ready(mpsc::Sender<()>);

impl Ready {
    pub fn ready(self) {
        let _ = self.0.send(());
    }
}

/// Watches a start for `limit`. `on_timeout` runs only if `Ready` is not reached in time.
pub fn watch(limit: Duration, on_timeout: impl FnOnce() + Send + 'static) -> Result<Ready, String> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("startup-watchdog".to_owned())
        .spawn(move || match receiver.recv_timeout(limit) {
            Err(RecvTimeoutError::Timeout) => on_timeout(),
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
        })
        .map_err(|error| format!("cannot start the start-up watchdog: {error}"))?;
    Ok(Ready(sender))
}

/// Watches the start of the backend: a start that is not ready within `limit` exits with `EXIT_CODE`.
pub fn exit_if_slow(limit: Duration) -> Result<Ready, String> {
    watch(limit, move || {
        eprintln!(
            "yukioshi-agentd: not ready to serve after {} s, exiting so that it can be started again",
            limit.as_secs()
        );
        std::process::exit(i32::from(EXIT_CODE));
    })
}

/// The limit of this start. Only builds with the `start-hang-test` feature read the test variable.
pub fn start_limit() -> Duration {
    #[cfg(feature = "start-hang-test")]
    if let Some(ms) =
        std::env::var("YUKIOSHI_AGENTD_TEST_START_LIMIT_MS").ok().and_then(|v| v.parse().ok())
    {
        return Duration::from_millis(ms);
    }
    LIMIT
}

/// Test hook: a start that hangs here, so that the watchdog can be tested. Only builds with the
/// `start-hang-test` feature have it; a release build has none.
pub fn hang_if_test_asks() {
    #[cfg(feature = "start-hang-test")]
    if std::env::var_os("YUKIOSHI_AGENTD_TEST_HANG_START").is_some() {
        loop {
            thread::sleep(Duration::from_secs(3600));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn a_start_that_never_gets_ready_runs_the_timeout_action() {
        let (fired, seen) = channel();
        let _ready = watch(Duration::from_millis(20), move || fired.send(()).unwrap()).unwrap();
        seen.recv_timeout(Duration::from_secs(10)).expect("the timeout action runs");
    }

    #[test]
    fn a_start_that_is_ready_in_time_never_runs_the_timeout_action() {
        let (fired, seen) = channel();
        let ready = watch(Duration::from_millis(100), move || fired.send(()).unwrap()).unwrap();
        ready.ready();
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn dropping_the_handle_ends_the_watch_without_the_timeout_action() {
        let (fired, seen) = channel();
        drop(watch(Duration::from_millis(50), move || fired.send(()).unwrap()).unwrap());
        assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
    }
}
