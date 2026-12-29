//! Retries with a doubling pause, for requests that fail now and then.

use std::thread;
use std::time::Duration;

/// Runs `work`, and after each failure waits and tries again, up to `retries` more times.
/// The pause starts at `delay` and doubles each time. The last error is returned.
pub fn with_retries<T, E>(
    mut work: impl FnMut() -> Result<T, E>,
    retries: u32,
    delay: Duration,
) -> Result<T, E> {
    let mut pause = delay;
    let mut attempt = 0;
    loop {
        match work() {
            Ok(value) => return Ok(value),
            Err(error) if attempt >= retries => return Err(error),
            Err(_) => {
                thread::sleep(pause);
                pause = pause.saturating_mul(2);
                attempt += 1;
            }
        }
    }
}
