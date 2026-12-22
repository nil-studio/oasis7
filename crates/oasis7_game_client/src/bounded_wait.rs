//! Bounded read-only `wait` engine (`1..=16` ticks) with hard read budgets,
//! exponential backoff, wall-clock timeout, cancellation, and Fence/Stop
//! control-change interruption.
//!
//! Never submits writes or fabricates tick progress on timeout/stall.

use crate::native_tools::{MAX_WAIT_TICKS, MIN_WAIT_TICKS};
use oasis7_agent_api::game::{GameTaskFenceV1, GameTaskStatusV1};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Default maximum number of authenticated read polls permitted in one wait call.
pub const DEFAULT_WAIT_MAX_READS: u32 = 32;
/// Default initial backoff interval in milliseconds between consecutive polls.
pub const DEFAULT_WAIT_INITIAL_BACKOFF_MS: u64 = 100;
/// Default maximum backoff interval in milliseconds between consecutive polls.
pub const DEFAULT_WAIT_MAX_BACKOFF_MS: u64 = 1_600;
/// Default wall-clock timeout for a bounded wait call.
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default initial backoff interval in milliseconds for tick-scaled CLI/tool waits.
pub const DEFAULT_SCALED_WAIT_INITIAL_BACKOFF_MS: u64 = 1_000;
/// Default maximum backoff interval in milliseconds for tick-scaled CLI/tool waits.
pub const DEFAULT_SCALED_WAIT_MAX_BACKOFF_MS: u64 = 4_000;
/// Default read budget for tick-scaled CLI/tool waits, covering the 120s max timeout
/// under progressive `1s -> 2s -> 4s` backoff without exhausting reads prematurely.
pub const DEFAULT_SCALED_WAIT_MAX_READS: u32 = 40;

/// Scales the default bounded wait timeout linearly with requested `ticks`,
/// clamped to `[30s, 120s]`.
pub fn timeout_for_ticks(ticks: u32) -> Duration {
    Duration::from_secs(u64::from(ticks).saturating_mul(20).clamp(30, 120))
}

/// Bounds governing a read-only wait operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundedWaitConfig {
    pub max_reads: u32,
    pub initial_backoff_ms: u64,
    pub max_backoff_ms: u64,
    pub timeout: Duration,
    /// Optional upper tick bound (for example a context lease `valid_until_tick`).
    pub valid_until_tick: Option<u64>,
}

impl Default for BoundedWaitConfig {
    fn default() -> Self {
        Self {
            max_reads: DEFAULT_WAIT_MAX_READS,
            initial_backoff_ms: DEFAULT_WAIT_INITIAL_BACKOFF_MS,
            max_backoff_ms: DEFAULT_WAIT_MAX_BACKOFF_MS,
            timeout: DEFAULT_WAIT_TIMEOUT,
            valid_until_tick: None,
        }
    }
}

impl BoundedWaitConfig {
    /// Builds a bounded wait configuration whose timeout and read budget scale cleanly
    /// for CLI/tool callers requesting `ticks` world ticks (e.g. `wait --ticks 4` at
    /// ~15s/tick completes well before `timeout_for_ticks(4) == 80s` without hitting
    /// `max_reads` prematurely).
    pub fn for_ticks(ticks: u32) -> Self {
        Self {
            max_reads: DEFAULT_SCALED_WAIT_MAX_READS,
            initial_backoff_ms: DEFAULT_SCALED_WAIT_INITIAL_BACKOFF_MS,
            max_backoff_ms: DEFAULT_SCALED_WAIT_MAX_BACKOFF_MS,
            timeout: timeout_for_ticks(ticks),
            valid_until_tick: None,
        }
    }

    pub fn validate(&self) -> Result<(), BoundedWaitError> {
        if self.max_reads == 0 {
            return Err(BoundedWaitError::InvalidConfig(
                "max_reads must be at least 1".into(),
            ));
        }
        if self.initial_backoff_ms == 0 {
            return Err(BoundedWaitError::InvalidConfig(
                "initial_backoff_ms must be at least 1".into(),
            ));
        }
        if self.max_backoff_ms < self.initial_backoff_ms {
            return Err(BoundedWaitError::InvalidConfig(
                "max_backoff_ms must be >= initial_backoff_ms".into(),
            ));
        }
        if self.timeout.is_zero() {
            return Err(BoundedWaitError::InvalidConfig(
                "timeout must be non-zero".into(),
            ));
        }
        Ok(())
    }
}

/// Read-only world/control observation returned by each poll callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedWaitSnapshot {
    pub logical_tick: u64,
    pub fence: Option<GameTaskFenceV1>,
    pub task_active: bool,
}

impl BoundedWaitSnapshot {
    fn control_changed(&self, expected_fence: Option<&GameTaskFenceV1>) -> bool {
        if !self.task_active {
            return true;
        }
        if let Some(expected) = expected_fence {
            match self.fence.as_ref() {
                Some(actual) => {
                    actual != expected || actual.task_status != GameTaskStatusV1::Active
                }
                None => true,
            }
        } else {
            self.fence
                .as_ref()
                .is_some_and(|actual| actual.task_status != GameTaskStatusV1::Active)
        }
    }
}

/// Terminal reason why a bounded wait stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundedWaitStopReason {
    TargetReached,
    MaxReadsReached,
    TimeoutReached,
    Cancelled,
    ControlChanged,
    ContextLeaseExpired,
}

/// Honest structured result of a read-only bounded wait.
///
/// `reached` is `true` only when `stop_reason == BoundedWaitStopReason::TargetReached`
/// and `current_tick >= target_tick`. No tick progress is ever fabricated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundedWaitOutcome {
    pub start_tick: u64,
    pub current_tick: u64,
    pub target_tick: u64,
    pub reached: bool,
    pub stop_reason: BoundedWaitStopReason,
    pub reads_used: u32,
}

/// Validation or transport error preventing bounded wait execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedWaitError {
    InvalidTickCount(u32),
    InvalidConfig(String),
    TickOverflow {
        start_tick: u64,
        ticks: u32,
    },
    TargetExceedsContextValidity {
        target_tick: u64,
        valid_until_tick: u64,
    },
    ReadFailed(String),
}

impl std::fmt::Display for BoundedWaitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidTickCount(ticks) => write!(
                f,
                "wait ticks {ticks} outside allowed range {MIN_WAIT_TICKS}..={MAX_WAIT_TICKS}"
            ),
            Self::InvalidConfig(msg) => write!(f, "invalid bounded wait config: {msg}"),
            Self::TickOverflow { start_tick, ticks } => {
                write!(
                    f,
                    "wait target overflow: start_tick={start_tick}, ticks={ticks}"
                )
            }
            Self::TargetExceedsContextValidity {
                target_tick,
                valid_until_tick,
            } => write!(
                f,
                "wait target_tick {target_tick} exceeds context valid_until_tick {valid_until_tick}"
            ),
            Self::ReadFailed(msg) => write!(f, "bounded wait read failed: {msg}"),
        }
    }
}

impl std::error::Error for BoundedWaitError {}

/// Pluggable monotonic clock and sleep abstraction for deterministic tests.
pub trait WaitClock {
    fn now_elapsed(&self) -> Duration;
    fn sleep(&mut self, duration: Duration);
}

/// Production wall-clock implementation backed by [`Instant`] and [`std::thread::sleep`].
#[derive(Debug)]
pub struct StdWaitClock {
    started: Instant,
}

impl StdWaitClock {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Default for StdWaitClock {
    fn default() -> Self {
        Self::new()
    }
}

impl WaitClock for StdWaitClock {
    fn now_elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep(&mut self, duration: Duration) {
        if !duration.is_zero() {
            std::thread::sleep(duration);
        }
    }
}

/// Runs a bounded read-only wait using the real monotonic wall clock.
pub fn run_bounded_wait<R, Cancel>(
    ticks: u32,
    config: &BoundedWaitConfig,
    expected_fence: Option<&GameTaskFenceV1>,
    read_snapshot: R,
    is_cancelled: Cancel,
) -> Result<BoundedWaitOutcome, BoundedWaitError>
where
    R: FnMut() -> Result<BoundedWaitSnapshot, String>,
    Cancel: FnMut() -> bool,
{
    let mut clock = StdWaitClock::new();
    run_bounded_wait_with_clock(
        ticks,
        config,
        expected_fence,
        &mut clock,
        read_snapshot,
        is_cancelled,
    )
}

/// Runs a bounded read-only wait parameterized by a pluggable [`WaitClock`],
/// read callback, and cancellation predicate.
pub fn run_bounded_wait_with_clock<C, R, Cancel>(
    ticks: u32,
    config: &BoundedWaitConfig,
    expected_fence: Option<&GameTaskFenceV1>,
    clock: &mut C,
    mut read_snapshot: R,
    mut is_cancelled: Cancel,
) -> Result<BoundedWaitOutcome, BoundedWaitError>
where
    C: WaitClock,
    R: FnMut() -> Result<BoundedWaitSnapshot, String>,
    Cancel: FnMut() -> bool,
{
    if !(MIN_WAIT_TICKS..=MAX_WAIT_TICKS).contains(&ticks) {
        return Err(BoundedWaitError::InvalidTickCount(ticks));
    }
    config.validate()?;

    if is_cancelled() {
        return Ok(BoundedWaitOutcome {
            start_tick: 0,
            current_tick: 0,
            target_tick: u64::from(ticks),
            reached: false,
            stop_reason: BoundedWaitStopReason::Cancelled,
            reads_used: 0,
        });
    }

    let initial = read_snapshot().map_err(BoundedWaitError::ReadFailed)?;
    let mut reads_used = 1u32;
    let start_tick = initial.logical_tick;
    let target_tick = start_tick
        .checked_add(u64::from(ticks))
        .ok_or(BoundedWaitError::TickOverflow { start_tick, ticks })?;

    if initial.control_changed(expected_fence) {
        return Ok(BoundedWaitOutcome {
            start_tick,
            current_tick: start_tick,
            target_tick,
            reached: false,
            stop_reason: BoundedWaitStopReason::ControlChanged,
            reads_used,
        });
    }
    if let Some(limit) = config.valid_until_tick {
        if start_tick > limit {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick: start_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::ContextLeaseExpired,
                reads_used,
            });
        }
        if target_tick > limit {
            return Err(BoundedWaitError::TargetExceedsContextValidity {
                target_tick,
                valid_until_tick: limit,
            });
        }
    }

    let mut current_tick = start_tick;
    let mut backoff_ms = config.initial_backoff_ms;

    loop {
        if reads_used >= config.max_reads {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::MaxReadsReached,
                reads_used,
            });
        }
        if is_cancelled() {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::Cancelled,
                reads_used,
            });
        }

        let elapsed = clock.now_elapsed();
        if elapsed >= config.timeout {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::TimeoutReached,
                reads_used,
            });
        }

        let remaining = config.timeout.saturating_sub(elapsed);
        let sleep_duration = Duration::from_millis(backoff_ms).min(remaining);
        clock.sleep(sleep_duration);
        backoff_ms = backoff_ms.saturating_mul(2).min(config.max_backoff_ms);

        if is_cancelled() {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::Cancelled,
                reads_used,
            });
        }
        if clock.now_elapsed() >= config.timeout {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::TimeoutReached,
                reads_used,
            });
        }

        reads_used += 1;
        let snapshot = read_snapshot().map_err(BoundedWaitError::ReadFailed)?;
        current_tick = snapshot.logical_tick;

        if snapshot.control_changed(expected_fence) {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::ControlChanged,
                reads_used,
            });
        }
        if config
            .valid_until_tick
            .is_some_and(|limit| current_tick > limit)
        {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: false,
                stop_reason: BoundedWaitStopReason::ContextLeaseExpired,
                reads_used,
            });
        }
        if current_tick >= target_tick {
            return Ok(BoundedWaitOutcome {
                start_tick,
                current_tick,
                target_tick,
                reached: true,
                stop_reason: BoundedWaitStopReason::TargetReached,
                reads_used,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_agent_api::game::DecimalU64;
    use std::sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    };

    #[derive(Default)]
    struct FakeClock {
        elapsed: Duration,
        sleeps: Vec<Duration>,
    }

    impl WaitClock for FakeClock {
        fn now_elapsed(&self) -> Duration {
            self.elapsed
        }

        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
            self.elapsed += duration;
        }
    }

    fn active_fence(task_revision: u64) -> GameTaskFenceV1 {
        GameTaskFenceV1 {
            world_id: "world.test".into(),
            genesis_digest: "00".repeat(32),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            agent_id: "agent.1".into(),
            owner_binding: "owner.1".into(),
            owner_generation: DecimalU64(1),
            owner_public_key: "11".repeat(32),
            task_id: "task.1".into(),
            task_revision: DecimalU64(task_revision),
            task_status: GameTaskStatusV1::Active,
            latest_goal_revision: DecimalU64(1),
            active_goal_revision: DecimalU64(1),
            active_goal_reference: None,
            executor_epoch: DecimalU64(1),
            executor_binding: None,
        }
    }

    #[test]
    fn rejects_out_of_range_ticks_with_zero_reads() {
        for invalid in [0, 17, u32::MAX] {
            let mut clock = FakeClock::default();
            let mut reads = 0u32;
            let err = run_bounded_wait_with_clock(
                invalid,
                &BoundedWaitConfig::default(),
                None,
                &mut clock,
                || {
                    reads += 1;
                    Ok(BoundedWaitSnapshot {
                        logical_tick: 10,
                        fence: None,
                        task_active: true,
                    })
                },
                || false,
            )
            .expect_err("out-of-range ticks must fail");
            assert_eq!(err, BoundedWaitError::InvalidTickCount(invalid));
            assert_eq!(reads, 0, "must perform zero reads for ticks={invalid}");
            assert!(clock.sleeps.is_empty());
        }
    }

    #[test]
    fn enforces_max_reads_and_exponential_backoff_on_stalled_world() {
        let mut clock = FakeClock::default();
        let config = BoundedWaitConfig {
            max_reads: 6,
            initial_backoff_ms: 100,
            max_backoff_ms: 400,
            timeout: Duration::from_secs(60),
            valid_until_tick: None,
        };
        let outcome = run_bounded_wait_with_clock(
            3,
            &config,
            None,
            &mut clock,
            || {
                Ok(BoundedWaitSnapshot {
                    logical_tick: 100,
                    fence: None,
                    task_active: true,
                })
            },
            || false,
        )
        .expect("stalled wait should return honest outcome");

        assert_eq!(
            outcome,
            BoundedWaitOutcome {
                start_tick: 100,
                current_tick: 100,
                target_tick: 103,
                reached: false,
                stop_reason: BoundedWaitStopReason::MaxReadsReached,
                reads_used: 6,
            }
        );
        assert_eq!(
            clock.sleeps,
            vec![
                Duration::from_millis(100),
                Duration::from_millis(200),
                Duration::from_millis(400),
                Duration::from_millis(400),
                Duration::from_millis(400),
            ]
        );
    }

    #[test]
    fn stops_honestly_on_timeout_without_fabricating_progress() {
        let mut clock = FakeClock::default();
        let config = BoundedWaitConfig {
            max_reads: 32,
            initial_backoff_ms: 100,
            max_backoff_ms: 1_000,
            timeout: Duration::from_millis(350),
            valid_until_tick: None,
        };
        let ticks = [50u64, 51, 51, 51];
        let mut idx = 0usize;
        let outcome = run_bounded_wait_with_clock(
            5,
            &config,
            None,
            &mut clock,
            || {
                let tick = ticks[idx.min(ticks.len() - 1)];
                idx += 1;
                Ok(BoundedWaitSnapshot {
                    logical_tick: tick,
                    fence: None,
                    task_active: true,
                })
            },
            || false,
        )
        .expect("timeout should return honest outcome");

        assert_eq!(outcome.start_tick, 50);
        assert_eq!(outcome.current_tick, 51);
        assert_eq!(outcome.target_tick, 55);
        assert!(!outcome.reached);
        assert_eq!(outcome.stop_reason, BoundedWaitStopReason::TimeoutReached);
        assert_eq!(clock.elapsed, Duration::from_millis(350));
        assert_eq!(outcome.reads_used, 3);
    }

    #[test]
    fn interrupts_immediately_on_fence_or_stop_control_change() {
        let expected = active_fence(1);
        let mut updated = expected.clone();
        updated.task_revision = DecimalU64(2);

        let mut clock = FakeClock::default();
        let mut poll = 0u32;
        let outcome = run_bounded_wait_with_clock(
            4,
            &BoundedWaitConfig::default(),
            Some(&expected),
            &mut clock,
            || {
                poll += 1;
                let fence = if poll == 1 {
                    expected.clone()
                } else {
                    updated.clone()
                };
                Ok(BoundedWaitSnapshot {
                    logical_tick: 10 + u64::from(poll - 1),
                    fence: Some(fence),
                    task_active: true,
                })
            },
            || false,
        )
        .expect("fence change should interrupt cleanly");

        assert_eq!(
            outcome,
            BoundedWaitOutcome {
                start_tick: 10,
                current_tick: 11,
                target_tick: 14,
                reached: false,
                stop_reason: BoundedWaitStopReason::ControlChanged,
                reads_used: 2,
            }
        );

        let mut suspended = expected.clone();
        suspended.task_status = GameTaskStatusV1::Suspended;
        let mut clock2 = FakeClock::default();
        let outcome2 = run_bounded_wait_with_clock(
            2,
            &BoundedWaitConfig::default(),
            Some(&expected),
            &mut clock2,
            || {
                Ok(BoundedWaitSnapshot {
                    logical_tick: 20,
                    fence: Some(suspended.clone()),
                    task_active: true,
                })
            },
            || false,
        )
        .expect("suspended task should interrupt on first read");
        assert!(!outcome2.reached);
        assert_eq!(outcome2.stop_reason, BoundedWaitStopReason::ControlChanged);
        assert_eq!(outcome2.reads_used, 1);
        assert!(clock2.sleeps.is_empty());
    }

    #[test]
    fn interrupts_on_cancellation_and_succeeds_when_target_reached() {
        let mut clock = FakeClock::default();
        let mut cancel_checks = 0u32;
        let cancelled = run_bounded_wait_with_clock(
            3,
            &BoundedWaitConfig::default(),
            None,
            &mut clock,
            || {
                Ok(BoundedWaitSnapshot {
                    logical_tick: 5,
                    fence: None,
                    task_active: true,
                })
            },
            || {
                cancel_checks += 1;
                cancel_checks >= 2
            },
        )
        .expect("cancelled wait should return honest outcome");
        assert!(!cancelled.reached);
        assert_eq!(cancelled.stop_reason, BoundedWaitStopReason::Cancelled);
        assert_eq!(cancelled.reads_used, 1);

        let mut clock_ok = FakeClock::default();
        let mut step = 0u64;
        let reached = run_bounded_wait_with_clock(
            3,
            &BoundedWaitConfig::default(),
            None,
            &mut clock_ok,
            || {
                let tick = 10 + step;
                step += 2;
                Ok(BoundedWaitSnapshot {
                    logical_tick: tick,
                    fence: None,
                    task_active: true,
                })
            },
            || false,
        )
        .expect("advancing world should reach target");
        assert_eq!(
            reached,
            BoundedWaitOutcome {
                start_tick: 10,
                current_tick: 14,
                target_tick: 13,
                reached: true,
                stop_reason: BoundedWaitStopReason::TargetReached,
                reads_used: 3,
            }
        );
    }

    #[test]
    fn multi_agent_concurrent_waits_bound_total_reads() {
        const AGENTS: usize = 4;
        const MAX_READS: u32 = 5;

        let shared_reads = Arc::new(AtomicU32::new(0));
        let world_tick = Arc::new(AtomicU64::new(100));

        let mut handles = Vec::with_capacity(AGENTS);
        for agent_idx in 0..AGENTS {
            let shared_reads = Arc::clone(&shared_reads);
            let world_tick = Arc::clone(&world_tick);
            handles.push(std::thread::spawn(move || {
                let mut clock = FakeClock::default();
                let config = BoundedWaitConfig {
                    max_reads: MAX_READS,
                    initial_backoff_ms: 50,
                    max_backoff_ms: 200,
                    timeout: Duration::from_secs(10),
                    valid_until_tick: None,
                };
                run_bounded_wait_with_clock(
                    (agent_idx as u32) + 2,
                    &config,
                    None,
                    &mut clock,
                    || {
                        shared_reads.fetch_add(1, Ordering::Relaxed);
                        Ok(BoundedWaitSnapshot {
                            logical_tick: world_tick.load(Ordering::Relaxed),
                            fence: None,
                            task_active: true,
                        })
                    },
                    || false,
                )
                .expect("concurrent stalled wait should terminate cleanly")
            }));
        }

        for handle in handles {
            let outcome = handle.join().expect("agent thread completed");
            assert!(!outcome.reached);
            assert_eq!(outcome.stop_reason, BoundedWaitStopReason::MaxReadsReached);
            assert_eq!(outcome.current_tick, 100);
            assert_eq!(outcome.reads_used, MAX_READS);
        }

        let total_reads = shared_reads.load(Ordering::Relaxed);
        assert_eq!(total_reads, (AGENTS as u32) * MAX_READS);
    }

    #[test]
    fn timeout_for_ticks_scales_linearly_and_clamps_to_bounds() {
        assert_eq!(timeout_for_ticks(0), Duration::from_secs(30));
        assert_eq!(timeout_for_ticks(1), Duration::from_secs(30));
        assert_eq!(timeout_for_ticks(2), Duration::from_secs(40));
        assert_eq!(timeout_for_ticks(4), Duration::from_secs(80));
        assert_eq!(timeout_for_ticks(6), Duration::from_secs(120));
        assert_eq!(timeout_for_ticks(16), Duration::from_secs(120));
        assert_eq!(
            BoundedWaitConfig::default().timeout,
            Duration::from_secs(30)
        );
    }

    #[test]
    fn for_ticks_wait_covers_four_ticks_at_15s_per_tick_without_premature_max_reads() {
        let config = BoundedWaitConfig::for_ticks(4);
        assert_eq!(config.timeout, Duration::from_secs(80));
        assert!(config.validate().is_ok());

        // Case 1: World advances 1 tick every 15s (~60s for 4 ticks) -> TargetReached.
        struct SharedClock(Arc<AtomicU64>);
        impl WaitClock for SharedClock {
            fn now_elapsed(&self) -> Duration {
                Duration::from_millis(self.0.load(Ordering::Relaxed))
            }
            fn sleep(&mut self, duration: Duration) {
                self.0
                    .fetch_add(duration.as_millis() as u64, Ordering::Relaxed);
            }
        }
        let elapsed_ms = Arc::new(AtomicU64::new(0));
        let mut clock = SharedClock(Arc::clone(&elapsed_ms));
        let outcome = run_bounded_wait_with_clock(
            4,
            &config,
            None,
            &mut clock,
            || {
                let elapsed_secs = elapsed_ms.load(Ordering::Relaxed) / 1_000;
                Ok(BoundedWaitSnapshot {
                    logical_tick: 100 + (elapsed_secs / 15),
                    fence: None,
                    task_active: true,
                })
            },
            || false,
        )
        .expect("4-tick wait at 15s/tick should succeed");
        assert!(outcome.reached);
        assert_eq!(outcome.stop_reason, BoundedWaitStopReason::TargetReached);
        assert_eq!(outcome.start_tick, 100);
        assert_eq!(outcome.target_tick, 104);
        assert!(outcome.reads_used < config.max_reads);

        // Case 2: World completely stalled -> hits TimeoutReached at 80s (not MaxReadsReached).
        let mut stalled_clock = FakeClock::default();
        let stalled = run_bounded_wait_with_clock(
            4,
            &config,
            None,
            &mut stalled_clock,
            || {
                Ok(BoundedWaitSnapshot {
                    logical_tick: 100,
                    fence: None,
                    task_active: true,
                })
            },
            || false,
        )
        .expect("stalled 4-tick wait should terminate cleanly");
        assert!(!stalled.reached);
        assert_eq!(stalled.stop_reason, BoundedWaitStopReason::TimeoutReached);
        assert_eq!(stalled_clock.now_elapsed(), Duration::from_secs(80));
        assert!(stalled.reads_used < config.max_reads);
    }
}
