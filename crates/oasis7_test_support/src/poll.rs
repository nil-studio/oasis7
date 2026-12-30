use std::fmt;
use std::thread;
use std::time::{Duration, Instant};

use crate::sync::default_gate_timeout;

const DEFAULT_INITIAL_BACKOFF: Duration = Duration::from_millis(1);
const DEFAULT_MAX_BACKOFF: Duration = Duration::from_millis(20);
const MAX_SLEEP_SLICE: Duration = Duration::from_secs(60);

/// Structured timeout diagnostic returned by [`try_poll_until`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollTimeoutError {
    pub label: String,
    pub timeout: Duration,
    pub attempts: u64,
}

impl fmt::Display for PollTimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "poll_until[{}] did not converge within {:?} ({} attempts)",
            self.label, self.timeout, self.attempts
        )
    }
}

impl std::error::Error for PollTimeoutError {}

/// Polls `predicate` with bounded exponential backoff (`1ms..=20ms`) up to
/// [`default_gate_timeout`], returning the first `Some(value)` or panicking with context.
pub fn poll_until<T, F>(label: &str, predicate: F) -> T
where
    F: FnMut() -> Option<T>,
{
    poll_until_with_timeout(label, default_gate_timeout(), predicate)
}

/// Polls `predicate` with bounded exponential backoff (`1ms..=20ms`) up to `timeout`,
/// panicking with a readable diagnostic if it does not converge.
pub fn poll_until_with_timeout<T, F>(label: &str, timeout: Duration, predicate: F) -> T
where
    F: FnMut() -> Option<T>,
{
    try_poll_until(
        label,
        timeout,
        DEFAULT_INITIAL_BACKOFF,
        DEFAULT_MAX_BACKOFF,
        predicate,
    )
    .unwrap_or_else(|err| panic!("{err}"))
}

/// Fallible bounded condition poller with configurable exponential backoff.
pub fn try_poll_until<T, F>(
    label: &str,
    timeout: Duration,
    initial_backoff: Duration,
    max_backoff: Duration,
    mut predicate: F,
) -> Result<T, PollTimeoutError>
where
    F: FnMut() -> Option<T>,
{
    let started = Instant::now();
    let floor = initial_backoff.max(Duration::from_micros(250));
    let ceiling = max_backoff.max(floor);
    let mut backoff = floor;
    let mut attempts = 0_u64;

    loop {
        attempts = attempts.saturating_add(1);
        if let Some(value) = predicate() {
            return Ok(value);
        }

        let elapsed = started.elapsed();
        if elapsed >= timeout {
            return Err(PollTimeoutError {
                label: String::from(label),
                timeout,
                attempts,
            });
        }

        let remaining = timeout.saturating_sub(elapsed);
        thread::sleep(backoff.min(remaining).min(MAX_SLEEP_SLICE));
        backoff = backoff.saturating_mul(2).min(ceiling);
    }
}
