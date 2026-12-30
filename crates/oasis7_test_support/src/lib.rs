//! Pure-`std`, zero-dependency L0 test primitives shared across Oasis7 workspace rings.
//!
//! Provides collision-free RAII temporary directories ([`TestTempDir`]), deterministic
//! thread synchronization gates ([`TestLatch`], [`StepGate`]), and bounded exponential-backoff
//! condition polling ([`poll_until`], [`try_poll_until`]) without enlarging incremental
//! `[dev-dependencies]` compile fan-out.

#![forbid(unsafe_code)]

mod poll;
mod sync;
mod temp_dir;

#[cfg(test)]
mod tests;

pub use poll::{PollTimeoutError, poll_until, poll_until_with_timeout, try_poll_until};
pub use sync::{GateTimeoutError, StepGate, TestLatch, default_gate_timeout};
pub use temp_dir::TestTempDir;
