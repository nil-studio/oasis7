use std::env;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const DEFAULT_GATE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONDVAR_WAIT_SLICE: Duration = Duration::from_secs(3600);
const GATE_TIMEOUT_ENV: &str = "OASIS7_TEST_GATE_TIMEOUT_MS";

/// Returns the default synchronization gate timeout (`10s`, or `OASIS7_TEST_GATE_TIMEOUT_MS`
/// when set to a positive integer number of milliseconds).
#[must_use]
pub fn default_gate_timeout() -> Duration {
    env::var(GATE_TIMEOUT_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map_or(DEFAULT_GATE_TIMEOUT, Duration::from_millis)
}

/// Structured timeout diagnostic returned by [`TestLatch`] and [`StepGate`] bounded wait methods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateTimeoutError {
    pub gate_kind: &'static str,
    pub label: String,
    pub timeout: Duration,
    pub detail: String,
}

impl fmt::Display for GateTimeoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}[{}] timed out after {:?}: {}",
            self.gate_kind, self.label, self.timeout, self.detail
        )
    }
}

impl std::error::Error for GateTimeoutError {}

#[derive(Debug)]
struct LatchState {
    arrived: usize,
    released: bool,
}

#[derive(Debug)]
struct LatchInner {
    label: String,
    state: Mutex<LatchState>,
    cvar: Condvar,
}

/// Cloneable one-shot synchronization latch with arrival tracking and deadlock-safe timeouts.
///
/// Replaces ad-hoc `thread::sleep` delays and sub-second `recv_timeout` race checks by letting
/// the test coordinator wait deterministically for worker arrival ([`TestLatch::wait_arrived`])
/// before releasing the gate ([`TestLatch::release`]).
#[derive(Clone, Debug)]
pub struct TestLatch {
    inner: Arc<LatchInner>,
}

impl Default for TestLatch {
    fn default() -> Self {
        Self::new("unnamed_latch")
    }
}

impl TestLatch {
    /// Creates a new unreleased latch with a diagnostic `label`.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(LatchInner {
                label: label.into(),
                state: Mutex::new(LatchState {
                    arrived: 0,
                    released: false,
                }),
                cvar: Condvar::new(),
            }),
        }
    }

    /// Records one participant arrival and wakes any [`TestLatch::wait_arrived`] callers.
    pub fn arrive(&self) -> usize {
        let mut guard = lock_unpoisoned(&self.inner.state);
        guard.arrived = guard.arrived.saturating_add(1);
        let count = guard.arrived;
        self.inner.cvar.notify_all();
        count
    }

    /// Atomically records arrival and blocks until [`TestLatch::release`] is called (up to
    /// [`default_gate_timeout`]).
    pub fn arrive_and_wait(&self) {
        self.try_arrive_and_wait(default_gate_timeout())
            .unwrap_or_else(|err| panic!("{err}"));
    }

    /// Bounded variant of [`TestLatch::arrive_and_wait`].
    pub fn try_arrive_and_wait(&self, timeout: Duration) -> Result<(), GateTimeoutError> {
        let mut guard = lock_unpoisoned(&self.inner.state);
        guard.arrived = guard.arrived.saturating_add(1);
        self.inner.cvar.notify_all();
        self.wait_released_locked(guard, timeout)
    }

    /// Blocks until at least `min_arrivals` callers have reached the latch (up to
    /// [`default_gate_timeout`]).
    pub fn wait_arrived(&self, min_arrivals: usize) {
        self.try_wait_arrived(min_arrivals, default_gate_timeout())
            .unwrap_or_else(|err| panic!("{err}"));
    }

    /// Bounded variant of [`TestLatch::wait_arrived`].
    pub fn try_wait_arrived(
        &self,
        min_arrivals: usize,
        timeout: Duration,
    ) -> Result<usize, GateTimeoutError> {
        let started = Instant::now();
        let mut guard = lock_unpoisoned(&self.inner.state);
        while guard.arrived < min_arrivals {
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(GateTimeoutError {
                    gate_kind: "TestLatch::wait_arrived",
                    label: self.inner.label.clone(),
                    timeout,
                    detail: format!(
                        "expected at least {min_arrivals} arrival(s), observed {}",
                        guard.arrived
                    ),
                });
            }
            let remaining = timeout.saturating_sub(elapsed).min(MAX_CONDVAR_WAIT_SLICE);
            let (next_guard, _) = wait_timeout_unpoisoned(&self.inner.cvar, guard, remaining);
            guard = next_guard;
        }
        Ok(guard.arrived)
    }

    /// Releases all current and future waiters on this latch.
    pub fn release(&self) {
        let mut guard = lock_unpoisoned(&self.inner.state);
        guard.released = true;
        self.inner.cvar.notify_all();
    }

    /// Blocks until [`TestLatch::release`] is called (up to [`default_gate_timeout`]).
    pub fn wait(&self) {
        self.try_wait(default_gate_timeout())
            .unwrap_or_else(|err| panic!("{err}"));
    }

    /// Alias for [`TestLatch::wait`] matching readiness-gate call sites.
    pub fn wait_ready(&self) {
        self.wait();
    }

    /// Bounded variant of [`TestLatch::wait`].
    pub fn try_wait(&self, timeout: Duration) -> Result<(), GateTimeoutError> {
        let guard = lock_unpoisoned(&self.inner.state);
        self.wait_released_locked(guard, timeout)
    }

    /// Returns whether [`TestLatch::release`] has been called.
    #[must_use]
    pub fn is_released(&self) -> bool {
        lock_unpoisoned(&self.inner.state).released
    }

    /// Returns the number of arrivals recorded so far.
    #[must_use]
    pub fn arrived_count(&self) -> usize {
        lock_unpoisoned(&self.inner.state).arrived
    }

    fn wait_released_locked(
        &self,
        mut guard: MutexGuard<'_, LatchState>,
        timeout: Duration,
    ) -> Result<(), GateTimeoutError> {
        let started = Instant::now();
        while !guard.released {
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(GateTimeoutError {
                    gate_kind: "TestLatch::wait",
                    label: self.inner.label.clone(),
                    timeout,
                    detail: format!("latch remained unreleased (arrived={})", guard.arrived),
                });
            }
            let remaining = timeout.saturating_sub(elapsed).min(MAX_CONDVAR_WAIT_SLICE);
            let (next_guard, _) = wait_timeout_unpoisoned(&self.inner.cvar, guard, remaining);
            guard = next_guard;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct StepGateInner {
    label: String,
    step: Mutex<u64>,
    cvar: Condvar,
}

/// Cloneable monotonic multi-step sequencer for deterministic multi-thread test interleavings.
#[derive(Clone, Debug)]
pub struct StepGate {
    inner: Arc<StepGateInner>,
}

impl Default for StepGate {
    fn default() -> Self {
        Self::new("unnamed_step_gate")
    }
}

impl StepGate {
    /// Creates a new [`StepGate`] initialized at step `0`.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self::with_initial_step(label, 0)
    }

    /// Creates a new [`StepGate`] initialized at `initial_step`.
    #[must_use]
    pub fn with_initial_step(label: impl Into<String>, initial_step: u64) -> Self {
        Self {
            inner: Arc::new(StepGateInner {
                label: label.into(),
                step: Mutex::new(initial_step),
                cvar: Condvar::new(),
            }),
        }
    }

    /// Returns the current monotonic step value.
    #[must_use]
    pub fn current_step(&self) -> u64 {
        *lock_unpoisoned(&self.inner.step)
    }

    /// Monotonically advances the gate to at least `target_step`, waking all waiters and
    /// returning the updated step value.
    pub fn advance_to(&self, target_step: u64) -> u64 {
        let mut guard = lock_unpoisoned(&self.inner.step);
        if target_step > *guard {
            *guard = target_step;
            self.inner.cvar.notify_all();
        }
        *guard
    }

    /// Increments the step counter by `1`, waking all waiters and returning the new step.
    pub fn advance_one(&self) -> u64 {
        let mut guard = lock_unpoisoned(&self.inner.step);
        *guard = guard.saturating_add(1);
        let next = *guard;
        self.inner.cvar.notify_all();
        next
    }

    /// Blocks until `current_step() >= min_step` (up to [`default_gate_timeout`]).
    pub fn wait_for_step(&self, min_step: u64) -> u64 {
        self.try_wait_for_step(min_step, default_gate_timeout())
            .unwrap_or_else(|err| panic!("{err}"))
    }

    /// Bounded variant of [`StepGate::wait_for_step`].
    pub fn try_wait_for_step(
        &self,
        min_step: u64,
        timeout: Duration,
    ) -> Result<u64, GateTimeoutError> {
        let started = Instant::now();
        let mut guard = lock_unpoisoned(&self.inner.step);
        while *guard < min_step {
            let elapsed = started.elapsed();
            if elapsed >= timeout {
                return Err(GateTimeoutError {
                    gate_kind: "StepGate::wait_for_step",
                    label: self.inner.label.clone(),
                    timeout,
                    detail: format!("waiting for step >= {min_step}, stuck at step {}", *guard),
                });
            }
            let remaining = timeout.saturating_sub(elapsed).min(MAX_CONDVAR_WAIT_SLICE);
            let (next_guard, _) = wait_timeout_unpoisoned(&self.inner.cvar, guard, remaining);
            guard = next_guard;
        }
        Ok(*guard)
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn wait_timeout_unpoisoned<'a, T>(
    cvar: &Condvar,
    guard: MutexGuard<'a, T>,
    dur: Duration,
) -> (MutexGuard<'a, T>, std::sync::WaitTimeoutResult) {
    cvar.wait_timeout(guard, dur)
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
