//! Opt-in, audit-only bounded worker spawn, wire-byte, stage-duration, and
//! Linux RSS observation counters for full-tick `RulePlan` benchmarking (#9170).
//!
//! Strictly off all consensus, determinism, and metering settlement paths:
//! - When zero `BoundedWorkerObservationGuardV1` guards are active anywhere in
//!   the process, every record helper short-circuits on a single `Relaxed`
//!   atomic load (`GLOBAL_ACTIVE_GUARDS == 0`) with zero syscalls and zero TLS reads.
//! - When active, counters accumulate in `thread_local!` storage on the calling
//!   host thread so concurrent `cargo test` threads never cross-contaminate
//!   observation snapshots or zero-call assertions.

use std::{
    cell::Cell,
    io::Read,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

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
            spawns_attempted: self
                .spawns_attempted
                .saturating_sub(baseline.spawns_attempted),
            spawns_succeeded: self
                .spawns_succeeded
                .saturating_sub(baseline.spawns_succeeded),
            parallel_spawns_succeeded: self
                .parallel_spawns_succeeded
                .saturating_sub(baseline.parallel_spawns_succeeded),
            completed_calls: self
                .completed_calls
                .saturating_sub(baseline.completed_calls),
            failed_calls: self.failed_calls.saturating_sub(baseline.failed_calls),
            aborted_calls: self.aborted_calls.saturating_sub(baseline.aborted_calls),
            request_wire_bytes: self
                .request_wire_bytes
                .saturating_sub(baseline.request_wire_bytes),
            response_wire_bytes: self
                .response_wire_bytes
                .saturating_sub(baseline.response_wire_bytes),
            fuel_used_total: self
                .fuel_used_total
                .saturating_sub(baseline.fuel_used_total),
            prepare_stage_ns: self
                .prepare_stage_ns
                .saturating_sub(baseline.prepare_stage_ns),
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

static GLOBAL_ACTIVE_GUARDS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Default)]
struct ThreadObservationState {
    active_guards: usize,
    snap: BoundedWorkerObservationSnapshotV1,
}

thread_local! {
    static THREAD_OBS: Cell<ThreadObservationState> = const {
        Cell::new(ThreadObservationState {
            active_guards: 0,
            snap: BoundedWorkerObservationSnapshotV1 {
                spawns_attempted: 0,
                spawns_succeeded: 0,
                parallel_spawns_succeeded: 0,
                completed_calls: 0,
                failed_calls: 0,
                aborted_calls: 0,
                request_wire_bytes: 0,
                response_wire_bytes: 0,
                fuel_used_total: 0,
                prepare_stage_ns: 0,
                wait_and_verify_stage_ns: 0,
            },
        })
    };
}

/// Thread-scoped observation guard (`!Send + !Sync` so `Drop` always decrements
/// the same thread's `active_guards`).
pub struct BoundedWorkerObservationGuardV1 {
    baseline: BoundedWorkerObservationSnapshotV1,
    _not_send_sync: std::marker::PhantomData<*mut ()>,
}

impl BoundedWorkerObservationGuardV1 {
    pub fn delta(&self) -> BoundedWorkerObservationSnapshotV1 {
        snapshot_bounded_worker_observation_v1().saturating_delta_since(&self.baseline)
    }
}

impl Drop for BoundedWorkerObservationGuardV1 {
    fn drop(&mut self) {
        THREAD_OBS.with(|cell| {
            let mut st = cell.get();
            st.active_guards = st.active_guards.saturating_sub(1);
            cell.set(st);
        });
        GLOBAL_ACTIVE_GUARDS.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn enable_bounded_worker_observation_v1() -> BoundedWorkerObservationGuardV1 {
    GLOBAL_ACTIVE_GUARDS.fetch_add(1, Ordering::AcqRel);
    let baseline = THREAD_OBS.with(|cell| {
        let mut st = cell.get();
        st.active_guards = st.active_guards.saturating_add(1);
        cell.set(st);
        st.snap
    });
    BoundedWorkerObservationGuardV1 {
        baseline,
        _not_send_sync: std::marker::PhantomData,
    }
}

pub fn snapshot_bounded_worker_observation_v1() -> BoundedWorkerObservationSnapshotV1 {
    THREAD_OBS.with(|cell| cell.get().snap)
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
    GLOBAL_ACTIVE_GUARDS.load(Ordering::Relaxed) > 0
        && THREAD_OBS.with(|cell| cell.get().active_guards > 0)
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
    THREAD_OBS.with(|cell| {
        let mut st = cell.get();
        st.snap.spawns_attempted = st.snap.spawns_attempted.saturating_add(1);
        st.snap.request_wire_bytes = st
            .snap
            .request_wire_bytes
            .saturating_add(request_wire_bytes);
        st.snap.prepare_stage_ns = st.snap.prepare_stage_ns.saturating_add(prepare_ns);
        if succeeded {
            st.snap.spawns_succeeded = st.snap.spawns_succeeded.saturating_add(1);
            if parallel {
                st.snap.parallel_spawns_succeeded =
                    st.snap.parallel_spawns_succeeded.saturating_add(1);
            }
        } else {
            st.snap.failed_calls = st.snap.failed_calls.saturating_add(1);
        }
        cell.set(st);
    });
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
    THREAD_OBS.with(|cell| {
        let mut st = cell.get();
        st.snap.response_wire_bytes = st
            .snap
            .response_wire_bytes
            .saturating_add(response_wire_bytes);
        st.snap.wait_and_verify_stage_ns = st
            .snap
            .wait_and_verify_stage_ns
            .saturating_add(wait_and_verify_ns);
        if succeeded {
            st.snap.completed_calls = st.snap.completed_calls.saturating_add(1);
            st.snap.fuel_used_total = st.snap.fuel_used_total.saturating_add(fuel_used);
        } else {
            st.snap.failed_calls = st.snap.failed_calls.saturating_add(1);
        }
        cell.set(st);
    });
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
    THREAD_OBS.with(|cell| {
        let mut st = cell.get();
        st.snap.aborted_calls = st.snap.aborted_calls.saturating_add(1);
        cell.set(st);
    });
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
    THREAD_OBS.with(|cell| {
        let mut st = cell.get();
        st.snap.fuel_used_total = st.snap.fuel_used_total.saturating_add(fuel_used);
        cell.set(st);
    });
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

fn read_bounded_cgroup_peak_bytes(path: &Path) -> Option<u64> {
    if !path.starts_with("/sys/fs/cgroup")
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return None;
    }
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW (0o400000 on x86_64, 0o100000 on aarch64) | O_NONBLOCK (0o4000).
        #[cfg(target_arch = "aarch64")]
        const FLAGS: i32 = 0o104000;
        #[cfg(not(target_arch = "aarch64"))]
        const FLAGS: i32 = 0o404000;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FLAGS)
            .open(path)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(path).ok()?;
    let mut raw = String::new();
    file.take(64).read_to_string(&mut raw).ok()?;
    raw.trim().parse::<u64>().ok()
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
        .and_then(|p| read_bounded_cgroup_peak_bytes(Path::new(&p)));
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
    fn observation_guard_stays_zero_when_disabled_and_isolates_concurrent_threads() {
        let before = snapshot_bounded_worker_observation_v1();
        record_spawn(false, true, 128, 1_000);
        assert_eq!(snapshot_bounded_worker_observation_v1(), before);

        let guard = enable_bounded_worker_observation_v1();
        std::thread::spawn(|| {
            // Activity on a sibling test thread must not contaminate `guard` on this thread.
            record_spawn(true, true, 9_999, 5_000);
            record_completion(true, 8_888, 7_777, 6_000);
            let other_guard = enable_bounded_worker_observation_v1();
            record_spawn(false, true, 4_444, 2_000);
            assert_eq!(other_guard.delta().spawns_succeeded, 1);
        })
        .join()
        .unwrap();

        assert_eq!(guard.delta().spawns_attempted, 0);
        assert_eq!(guard.delta().completed_calls, 0);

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
        assert_eq!(
            read_bounded_cgroup_peak_bytes(Path::new("/tmp/not_cgroup")),
            None
        );

        let rss = sample_linux_process_rss_v1();
        #[cfg(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ))]
        assert!(rss.parent_vm_rss_kib > 0);
    }
}
