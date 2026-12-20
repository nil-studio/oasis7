//! Opt-in, audit-only bounded worker spawn, wire-byte, stage-duration, and
//! Linux RSS observation counters for full-tick `RulePlan` benchmarking (#9170).
//!
//! Strictly off all consensus, determinism, and metering settlement paths:
//! when zero `BoundedWorkerObservationGuardV1` guards are active, every record
//! helper short-circuits on a single `Relaxed` atomic load.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const CGROUP_PEAK_ENV: &str = "OASIS7_WORKER_CGROUP_PEAK_PATH";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BoundedWorkerObservationSnapshotV1 {
    pub spawns_attempted: u64,
    pub spawns_succeeded: u64,
    pub parallel_spawns_succeeded: u64,
    pub completed_calls: u64,
    pub failed_calls: u64,
    pub aborted_calls: u64,
    pub request_wire_bytes: u64,
    pub response_wire_bytes: u64,
    pub fuel_used_total: u64,
    pub prepare_stage_ns: u64,
    pub wait_and_verify_stage_ns: u64,
}

impl BoundedWorkerObservationSnapshotV1 {
    pub fn saturating_delta_since(&self, baseline: &Self) -> Self {
        Self {
            spawns_attempted: self.spawns_attempted.saturating_sub(baseline.spawns_attempted),
            spawns_succeeded: self.spawns_succeeded.saturating_sub(baseline.spawns_succeeded),
            parallel_spawns_succeeded: self
                .parallel_spawns_succeeded
                .saturating_sub(baseline.parallel_spawns_succeeded),
            completed_calls: self.completed_calls.saturating_sub(baseline.completed_calls),
            failed_calls: self.failed_calls.saturating_sub(baseline.failed_calls),
            aborted_calls: self.aborted_calls.saturating_sub(baseline.aborted_calls),
            request_wire_bytes: self
                .request_wire_bytes
                .saturating_sub(baseline.request_wire_bytes),
            response_wire_bytes: self
                .response_wire_bytes
                .saturating_sub(baseline.response_wire_bytes),
            fuel_used_total: self.fuel_used_total.saturating_sub(baseline.fuel_used_total),
            prepare_stage_ns: self.prepare_stage_ns.saturating_sub(baseline.prepare_stage_ns),
            wait_and_verify_stage_ns: self
                .wait_and_verify_stage_ns
                .saturating_sub(baseline.wait_and_verify_stage_ns),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinuxWorkerRssObservationV1 {
    pub parent_vm_rss_kib: u64,
    pub parent_vm_hwm_kib: u64,
    pub waited_child_max_rss_kib: u64,
    pub cgroup_memory_peak_bytes: Option<u64>,
    pub exact_tree_peak: bool,
}

struct AtomicCounters {
    active_guards: AtomicUsize,
    spawns_attempted: AtomicU64,
    spawns_succeeded: AtomicU64,
    parallel_spawns_succeeded: AtomicU64,
    completed_calls: AtomicU64,
    failed_calls: AtomicU64,
    aborted_calls: AtomicU64,
    request_wire_bytes: AtomicU64,
    response_wire_bytes: AtomicU64,
    fuel_used_total: AtomicU64,
    prepare_stage_ns: AtomicU64,
    wait_and_verify_stage_ns: AtomicU64,
}

static COUNTERS: AtomicCounters = AtomicCounters {
    active_guards: AtomicUsize::new(0),
    spawns_attempted: AtomicU64::new(0),
    spawns_succeeded: AtomicU64::new(0),
    parallel_spawns_succeeded: AtomicU64::new(0),
    completed_calls: AtomicU64::new(0),
    failed_calls: AtomicU64::new(0),
    aborted_calls: AtomicU64::new(0),
    request_wire_bytes: AtomicU64::new(0),
    response_wire_bytes: AtomicU64::new(0),
    fuel_used_total: AtomicU64::new(0),
    prepare_stage_ns: AtomicU64::new(0),
    wait_and_verify_stage_ns: AtomicU64::new(0),
};

pub struct BoundedWorkerObservationGuardV1 {
    baseline: BoundedWorkerObservationSnapshotV1,
}

impl BoundedWorkerObservationGuardV1 {
    pub fn delta(&self) -> BoundedWorkerObservationSnapshotV1 {
        snapshot_bounded_worker_observation_v1().saturating_delta_since(&self.baseline)
    }
}

impl Drop for BoundedWorkerObservationGuardV1 {
    fn drop(&mut self) {
        COUNTERS.active_guards.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn enable_bounded_worker_observation_v1() -> BoundedWorkerObservationGuardV1 {
    COUNTERS.active_guards.fetch_add(1, Ordering::AcqRel);
    BoundedWorkerObservationGuardV1 {
        baseline: snapshot_bounded_worker_observation_v1(),
    }
}

pub fn snapshot_bounded_worker_observation_v1() -> BoundedWorkerObservationSnapshotV1 {
    BoundedWorkerObservationSnapshotV1 {
        spawns_attempted: COUNTERS.spawns_attempted.load(Ordering::Acquire),
        spawns_succeeded: COUNTERS.spawns_succeeded.load(Ordering::Acquire),
        parallel_spawns_succeeded: COUNTERS.parallel_spawns_succeeded.load(Ordering::Acquire),
        completed_calls: COUNTERS.completed_calls.load(Ordering::Acquire),
        failed_calls: COUNTERS.failed_calls.load(Ordering::Acquire),
        aborted_calls: COUNTERS.aborted_calls.load(Ordering::Acquire),
        request_wire_bytes: COUNTERS.request_wire_bytes.load(Ordering::Acquire),
        response_wire_bytes: COUNTERS.response_wire_bytes.load(Ordering::Acquire),
        fuel_used_total: COUNTERS.fuel_used_total.load(Ordering::Acquire),
        prepare_stage_ns: COUNTERS.prepare_stage_ns.load(Ordering::Acquire),
        wait_and_verify_stage_ns: COUNTERS.wait_and_verify_stage_ns.load(Ordering::Acquire),
    }
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[inline]
pub(crate) fn is_enabled() -> bool {
    COUNTERS.active_guards.load(Ordering::Relaxed) > 0
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[inline]
pub(crate) fn record_spawn(
    parallel: bool,
    succeeded: bool,
    request_wire_bytes: u64,
    prepare_ns: u64,
) {
    if !is_enabled() {
        return;
    }
    COUNTERS.spawns_attempted.fetch_add(1, Ordering::Relaxed);
    COUNTERS
        .request_wire_bytes
        .fetch_add(request_wire_bytes, Ordering::Relaxed);
    COUNTERS
        .prepare_stage_ns
        .fetch_add(prepare_ns, Ordering::Relaxed);
    if succeeded {
        COUNTERS.spawns_succeeded.fetch_add(1, Ordering::Relaxed);
        if parallel {
            COUNTERS
                .parallel_spawns_succeeded
                .fetch_add(1, Ordering::Relaxed);
        }
    } else {
        COUNTERS.failed_calls.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[inline]
pub(crate) fn record_completion(
    succeeded: bool,
    response_wire_bytes: u64,
    fuel_used: u64,
    wait_and_verify_ns: u64,
) {
    if !is_enabled() {
        return;
    }
    COUNTERS
        .response_wire_bytes
        .fetch_add(response_wire_bytes, Ordering::Relaxed);
    COUNTERS
        .wait_and_verify_stage_ns
        .fetch_add(wait_and_verify_ns, Ordering::Relaxed);
    if succeeded {
        COUNTERS.completed_calls.fetch_add(1, Ordering::Relaxed);
        COUNTERS
            .fuel_used_total
            .fetch_add(fuel_used, Ordering::Relaxed);
    } else {
        COUNTERS.failed_calls.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[inline]
pub(crate) fn record_abort() {
    if !is_enabled() {
        return;
    }
    COUNTERS.aborted_calls.fetch_add(1, Ordering::Relaxed);
}

#[cfg(all(
    feature = "wasmtime",
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[inline]
pub(crate) fn record_fuel(fuel_used: u64) {
    if !is_enabled() {
        return;
    }
    COUNTERS
        .fuel_used_total
        .fetch_add(fuel_used, Ordering::Relaxed);
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn parse_proc_status_kib(status: &str, field: &str) -> u64 {
    for line in status.lines() {
        let Some(rest) = line.strip_prefix(field) else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        if let (Some(val), Some("kB")) = (parts.next(), parts.next())
            && let Ok(parsed) = val.parse::<u64>()
        {
            return parsed;
        }
    }
    0
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn waited_children_max_rss_kib() -> u64 {
    #[repr(C)]
    #[derive(Default)]
    struct Usage {
        user: [i64; 2],
        system: [i64; 2],
        max_rss: i64,
        other: [i64; 13],
        reserved: [i64; 16],
    }
    unsafe extern "C" {
        fn getrusage(who: i32, usage: *mut Usage) -> i32;
    }
    const RUSAGE_CHILDREN: i32 = -1;
    let mut usage = Usage::default();
    // SAFETY: restricted to Linux x86_64/aarch64 LP64 with aligned, oversized buffer.
    if unsafe { getrusage(RUSAGE_CHILDREN, &mut usage) } == 0 {
        u64::try_from(usage.max_rss).unwrap_or(0)
    } else {
        0
    }
}

pub fn try_reset_self_vm_hwm_v1() -> bool {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        std::fs::write("/proc/self/clear_refs", b"5\n").is_ok()
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        false
    }
}

pub fn sample_linux_process_rss_v1() -> LinuxWorkerRssObservationV1 {
    let cgroup_memory_peak_bytes = std::env::var_os(CGROUP_PEAK_ENV)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| raw.trim().parse::<u64>().ok());
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        let (parent_vm_rss_kib, parent_vm_hwm_kib) = std::fs::read_to_string("/proc/self/status")
            .map(|s| {
                (
                    parse_proc_status_kib(&s, "VmRSS:"),
                    parse_proc_status_kib(&s, "VmHWM:"),
                )
            })
            .unwrap_or((0, 0));
        LinuxWorkerRssObservationV1 {
            parent_vm_rss_kib,
            parent_vm_hwm_kib,
            waited_child_max_rss_kib: waited_children_max_rss_kib(),
            cgroup_memory_peak_bytes,
            exact_tree_peak: cgroup_memory_peak_bytes.is_some(),
        }
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        LinuxWorkerRssObservationV1 {
            cgroup_memory_peak_bytes,
            exact_tree_peak: cgroup_memory_peak_bytes.is_some(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observation_guard_stays_zero_when_disabled_and_records_scoped_deltas() {
        let before = snapshot_bounded_worker_observation_v1();
        record_spawn(false, true, 128, 1_000);
        assert_eq!(snapshot_bounded_worker_observation_v1(), before);

        let guard = enable_bounded_worker_observation_v1();
        record_spawn(true, true, 512, 2_500);
        record_completion(true, 108, 4_200, 3_500);
        let delta = guard.delta();
        assert_eq!(delta.spawns_attempted, 1);
        assert_eq!(delta.spawns_succeeded, 1);
        assert_eq!(delta.parallel_spawns_succeeded, 1);
        assert_eq!(delta.completed_calls, 1);
        assert_eq!(delta.request_wire_bytes, 512);
        assert_eq!(delta.response_wire_bytes, 108);
        assert_eq!(delta.fuel_used_total, 4_200);
        drop(guard);

        let after_drop = snapshot_bounded_worker_observation_v1();
        record_spawn(false, true, 256, 1_000);
        assert_eq!(snapshot_bounded_worker_observation_v1(), after_drop);

        let rss = sample_linux_process_rss_v1();
        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        assert!(rss.parent_vm_rss_kib > 0);
    }
}
