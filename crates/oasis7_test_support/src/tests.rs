use std::collections::HashSet;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::{StepGate, TestLatch, TestTempDir, poll_until, try_poll_until};

#[test]
fn concurrent_1000_temp_dirs_have_zero_collisions_and_clean_up_on_drop() {
    let outer = TestTempDir::new("oasis7_bulk_parent").with_keep_on_drop(false);
    let base = outer.path().to_path_buf();
    let workers = 8_usize;
    let per_worker = 125_usize;
    let expected_total = workers * per_worker;

    let recorded_paths = Arc::new(Mutex::new(Vec::with_capacity(expected_total)));
    thread::scope(|scope| {
        for worker_idx in 0..workers {
            let base_ref = &base;
            let paths_ref = Arc::clone(&recorded_paths);
            scope.spawn(move || {
                let mut local_guards = Vec::with_capacity(per_worker);
                for item_idx in 0..per_worker {
                    let guard = TestTempDir::try_new_in(base_ref, "cas/shard:worker")
                        .expect("create unique TestTempDir")
                        .with_keep_on_drop(false);
                    let marker = guard.join(format!("payload_{worker_idx}_{item_idx}.txt"));
                    fs::write(&marker, b"ok").expect("write temp marker");
                    assert!(marker.is_file());
                    local_guards.push(guard);
                }
                let local_paths: Vec<_> = local_guards
                    .iter()
                    .map(|g| g.path().to_path_buf())
                    .collect();
                drop(local_guards);
                for p in &local_paths {
                    assert!(!p.exists(), "TestTempDir was not cleaned up on drop: {p:?}");
                }
                paths_ref.lock().expect("record paths").extend(local_paths);
            });
        }
    });

    let all_paths = recorded_paths.lock().expect("read recorded paths");
    assert_eq!(all_paths.len(), expected_total);
    let unique: HashSet<_> = all_paths.iter().collect();
    assert_eq!(
        unique.len(),
        expected_total,
        "expected 0 path collisions across 1,000 dirs"
    );
}

#[test]
fn temp_dir_cleans_up_readonly_trees_and_panic_unwinds_while_honoring_keep() {
    let mut unwound_path = None;
    let unwind_res = panic::catch_unwind(AssertUnwindSafe(|| {
        let dir = TestTempDir::new("unwind_cleanup_probe").with_keep_on_drop(false);
        let deref_path: &std::path::Path = &dir;
        assert_eq!(deref_path, dir.path());
        let nested = dir.join("a/b/c");
        fs::create_dir_all(&nested).expect("create nested dirs");
        let locked_file = nested.join("state.bin");
        fs::write(&locked_file, [1_u8, 2, 3, 4]).expect("write nested state");
        let mut perms = fs::metadata(&nested).expect("dir metadata").permissions();
        perms.set_readonly(true);
        fs::set_permissions(&nested, perms).expect("set readonly nested dir");
        unwound_path = Some(dir.path().to_path_buf());
        panic!("simulated test failure unwind");
    }));
    assert!(unwind_res.is_err());
    let cleaned_path = unwound_path.expect("captured unwound path");
    assert!(
        !cleaned_path.exists(),
        "TestTempDir must clean up recursively during panic unwind: {cleaned_path:?}"
    );

    let retained = TestTempDir::new("explicit_keep_probe").into_path();
    assert!(
        retained.is_dir(),
        "into_path() must preserve directory on disk"
    );
    fs::remove_dir_all(&retained).expect("manual cleanup of retained TestTempDir");
}

#[test]
fn test_latch_coordinates_arrival_and_returns_readable_timeout_when_unreleased() {
    let latch = TestLatch::new("wal_flush_barrier");
    let completed = Arc::new(AtomicUsize::new(0));

    thread::scope(|scope| {
        for _ in 0..3 {
            let worker_latch = latch.clone();
            let done = Arc::clone(&completed);
            scope.spawn(move || {
                worker_latch.arrive_and_wait();
                done.fetch_add(1, Ordering::SeqCst);
            });
        }

        latch.wait_arrived(3);
        assert_eq!(latch.arrived_count(), 3);
        assert_eq!(completed.load(Ordering::SeqCst), 0);
        assert!(!latch.is_released());

        latch.release();
    });

    assert!(latch.is_released());
    assert_eq!(completed.load(Ordering::SeqCst), 3);
    assert_eq!(latch.try_wait(Duration::MAX), Ok(()));

    let stuck = TestLatch::new("injected_unreleased_latch");
    stuck.arrive();
    let err = stuck
        .try_wait(Duration::from_millis(12))
        .expect_err("unreleased latch must time out deterministically");
    assert_eq!(err.gate_kind, "TestLatch::wait");
    assert_eq!(err.label, "injected_unreleased_latch");
    assert!(
        err.to_string().contains("arrived=1"),
        "unexpected diagnostic: {err}"
    );

    let arrival_err = stuck
        .try_wait_arrived(2, Duration::from_millis(10))
        .expect_err("insufficient arrivals must time out deterministically");
    assert_eq!(arrival_err.gate_kind, "TestLatch::wait_arrived");
    assert!(arrival_err.to_string().contains("expected at least 2"));
}

#[test]
fn step_gate_sequences_multi_stage_execution_and_reports_stuck_step_on_timeout() {
    let gate = StepGate::new("consensus_round_sequencer");
    let transcript = Arc::new(Mutex::new(Vec::new()));

    thread::scope(|scope| {
        let worker_gate = gate.clone();
        let worker_log = Arc::clone(&transcript);
        scope.spawn(move || {
            worker_gate.wait_for_step(1);
            worker_log.lock().expect("log step 1").push("worker:step1");
            worker_gate.advance_to(2);

            worker_gate.wait_for_step(3);
            worker_log.lock().expect("log step 3").push("worker:step3");
            worker_gate.advance_one();
        });

        transcript.lock().expect("log init").push("coord:init");
        gate.advance_to(1);
        gate.wait_for_step(2);
        transcript.lock().expect("log step 2").push("coord:step2");
        gate.advance_to(3);
        gate.wait_for_step(4);
    });

    let events = transcript.lock().expect("read transcript").clone();
    assert_eq!(
        events,
        vec!["coord:init", "worker:step1", "coord:step2", "worker:step3"]
    );
    assert_eq!(gate.current_step(), 4);
    assert_eq!(gate.try_wait_for_step(4, Duration::MAX), Ok(4));

    let err = gate
        .try_wait_for_step(99, Duration::from_millis(12))
        .expect_err("unreached step must return GateTimeoutError");
    assert_eq!(err.gate_kind, "StepGate::wait_for_step");
    assert!(
        err.to_string()
            .contains("waiting for step >= 99, stuck at step 4"),
        "unexpected diagnostic: {err}"
    );
}

#[test]
fn poll_until_converges_with_backoff_and_surfaces_attempt_count_on_timeout() {
    let counter = AtomicUsize::new(0);
    let reached = poll_until("atomic_convergence", || {
        let next = counter.fetch_add(1, Ordering::SeqCst) + 1;
        (next >= 4).then_some(next)
    });
    assert_eq!(reached, 4);
    assert_eq!(
        try_poll_until(
            "max_timeout_immediate",
            Duration::MAX,
            Duration::ZERO,
            Duration::ZERO,
            || Some(7_u8),
        ),
        Ok(7_u8)
    );

    let err = try_poll_until(
        "never_ready_probe",
        Duration::from_millis(12),
        Duration::from_millis(2),
        Duration::from_millis(4),
        || Option::<()>::None,
    )
    .expect_err("never-ready predicate must fail with PollTimeoutError");
    assert_eq!(err.label, "never_ready_probe");
    assert!(
        err.attempts >= 2,
        "expected multiple poll attempts, got {}",
        err.attempts
    );
    assert!(err.to_string().contains("never_ready_probe"));
}
