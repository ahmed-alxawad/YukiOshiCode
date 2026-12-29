//! Sending a read again after a retryable failure, on the schedule the TypeScript media reads use.
//!
//! Gaps start at one second and double, each jittered between 80% and 120%, up to 30 seconds.
//! A provider's `retry-after` raises a gap for rate limits and provider faults, still capped at
//! 30 seconds. At most eight retries follow the first attempt: nine attempts in all.
//!
//! Only wrap an operation that has delivered no output yet. A text stream that already emitted
//! events must not be sent again; the client does not retry a streamed answer.

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::time::Duration;

use crate::error::{AiError, ErrorKind};

use super::errors::is_retryable;

/// Retries after the first attempt.
pub const MAX_RETRIES: u32 = 8;

/// The longest gap between two attempts.
pub const MAX_DELAY: Duration = Duration::from_secs(30);

const FIRST_GAP_MS: u64 = 1_000;

/// The gap before retry `retry` (counted from 0), before jitter: one second, doubled each time,
/// up to [`MAX_DELAY`].
pub fn backoff(retry: u32) -> Duration {
    let doubling = 2u64.saturating_pow(retry);
    Duration::from_millis(FIRST_GAP_MS.saturating_mul(doubling)).min(MAX_DELAY)
}

/// The gap before retry `retry`: the jittered backoff, raised to the provider's `retry-after`,
/// and capped at [`MAX_DELAY`].
pub fn retry_delay(retry: u32, retry_after_ms: Option<u64>, jitter: f64) -> Duration {
    let jittered = backoff(retry).mul_f64(jitter);
    let raised = match retry_after_ms {
        Some(millis) => jittered.max(Duration::from_millis(millis)),
        None => jittered,
    };
    raised.min(MAX_DELAY)
}

/// A factor between 0.8 and 1.2, drawn from the process's random hash state.
pub fn jitter_factor() -> f64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(0);
    let unit = hasher.finish() as f64 / u64::MAX as f64;
    0.8 + 0.4 * unit
}

/// Runs `operation` until it succeeds, fails for good, or the retries run out.
pub async fn run<T, Op, Fut>(operation: Op) -> Result<T, AiError>
where
    Op: FnMut() -> Fut,
    Fut: Future<Output = Result<T, AiError>>,
{
    run_with(operation, tokio::time::sleep).await
}

/// [`run`] with the wait between attempts supplied by the caller.
pub async fn run_with<T, Op, Fut, Pause, PauseFut>(
    mut operation: Op,
    mut pause: Pause,
) -> Result<T, AiError>
where
    Op: FnMut() -> Fut,
    Fut: Future<Output = Result<T, AiError>>,
    Pause: FnMut(Duration) -> PauseFut,
    PauseFut: Future<Output = ()>,
{
    let mut retry = 0;
    loop {
        match operation().await {
            Ok(value) => return Ok(value),
            Err(error) if retry < MAX_RETRIES && is_retryable(&error) => {
                pause(retry_delay(retry, delay_hint(&error), jitter_factor())).await;
                retry += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// The provider's delay, for the classes that carry one.
fn delay_hint(error: &AiError) -> Option<u64> {
    match error.kind {
        ErrorKind::RateLimit | ErrorKind::Provider => error.retry_after_ms,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_double_from_one_second_up_to_the_cap() {
        let gaps: Vec<u64> = (0..=7).map(|retry| backoff(retry).as_millis() as u64).collect();
        assert_eq!(gaps, vec![1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
    }

    #[test]
    fn jitter_moves_gaps_within_eighty_to_one_twenty_percent() {
        assert_eq!(retry_delay(2, None, 0.8), Duration::from_millis(3200));
        assert_eq!(retry_delay(2, None, 1.2), Duration::from_millis(4800));
    }

    #[test]
    fn provider_delay_raises_a_gap_but_never_past_the_cap() {
        assert_eq!(retry_delay(0, Some(5_000), 1.0), Duration::from_millis(5000));
        assert_eq!(retry_delay(0, Some(600_000), 1.0), MAX_DELAY);
        assert_eq!(retry_delay(4, Some(0), 1.0), Duration::from_millis(16_000));
    }

    #[test]
    fn jitter_factor_stays_in_range() {
        for _ in 0..200 {
            let factor = jitter_factor();
            assert!((0.8..=1.2).contains(&factor), "{factor}");
        }
    }

    #[tokio::test]
    async fn stops_after_nine_attempts_on_a_retryable_failure() {
        let attempts = std::cell::Cell::new(0u32);
        let mut pauses = Vec::new();
        let result: Result<(), AiError> = run_with(
            || {
                attempts.set(attempts.get() + 1);
                async { Err(AiError::new(ErrorKind::Network, "reset")) }
            },
            |gap| {
                pauses.push(gap);
                std::future::ready(())
            },
        )
        .await;
        assert_eq!(result.err().map(|error| error.kind), Some(ErrorKind::Network));
        assert_eq!(attempts.get(), MAX_RETRIES + 1);
        assert_eq!(pauses.len(), MAX_RETRIES as usize);
    }

    #[tokio::test]
    async fn does_not_retry_a_deterministic_failure() {
        let attempts = std::cell::Cell::new(0u32);
        let result: Result<(), AiError> = run_with(
            || {
                attempts.set(attempts.get() + 1);
                async { Err(AiError::new(ErrorKind::InvalidRequest, "bad")) }
            },
            |_| std::future::ready(()),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(attempts.get(), 1);
    }
}
