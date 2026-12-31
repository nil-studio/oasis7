use std::fs;
use std::sync::Arc;

use crate::error::WorldError;
use crate::test_support::{
    DeadLetterReplayTestHarness, new_store_backed_coordinator, temp_membership_dir,
};
use crate::{
    FileMembershipRevocationDeadLetterReplayStateStore, MembershipRevocationAlertDeadLetterReason,
    MembershipRevocationAlertDeliveryMetrics, MembershipRevocationAlertRecoveryStore,
    MembershipRevocationDeadLetterReplayPolicy, MembershipRevocationDeadLetterReplayScheduleState,
    MembershipRevocationDeadLetterReplayStateStore, MembershipRevocationScheduleCoordinator,
    StoreBackedMembershipRevocationScheduleCoordinator,
};

fn replay_policy(
    max_replay_per_run: usize,
    max_retry_limit_exceeded_streak: usize,
) -> MembershipRevocationDeadLetterReplayPolicy {
    MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run,
        max_retry_limit_exceeded_streak,
    }
}

#[test]
fn replay_revocation_dead_letters_with_policy_rotates_capacity_evicted() {
    let h = DeadLetterReplayTestHarness::new();
    let policy = replay_policy(1, 8);
    let mut state = MembershipRevocationDeadLetterReplayScheduleState::default();
    h.append_dead_letters(
        "node-a",
        1000,
        2,
        2,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    h.append_dead_letters(
        "node-a",
        1002,
        2,
        2,
        MembershipRevocationAlertDeadLetterReason::CapacityEvicted,
    );

    let first = h
        .client
        .replay_revocation_dead_letters_with_policy(
            "w1",
            "node-a",
            &policy,
            &mut state,
            &h.recovery_store,
            &h.dead_letter_store,
        )
        .expect("first policy replay");
    assert_eq!(first, 1);
    let first_pending = h
        .recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after first replay");
    assert_eq!(first_pending.len(), 1);
    assert_eq!(first_pending[0].alert.detected_at_ms, 1000);
    assert!(state.prefer_capacity_evicted);

    let second = h
        .client
        .replay_revocation_dead_letters_with_policy(
            "w1",
            "node-a",
            &policy,
            &mut state,
            &h.recovery_store,
            &h.dead_letter_store,
        )
        .expect("second policy replay");
    assert_eq!(second, 1);
    let second_pending = h
        .recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after second replay");
    assert_eq!(second_pending.len(), 2);
    assert_eq!(second_pending[1].alert.detected_at_ms, 1002);
}

#[test]
fn run_replay_schedule_with_state_store_persists_interval_gate() {
    let root = temp_membership_dir("dead-letter-replay-state-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let h = DeadLetterReplayTestHarness::new();
    let file_state_store =
        FileMembershipRevocationDeadLetterReplayStateStore::new(&root).expect("create state store");
    let policy = replay_policy(1, 2);
    h.append_dead_letters(
        "node-a",
        1000,
        2,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );

    let run_at = |now_ms: i64| {
        h.client
            .run_revocation_dead_letter_replay_schedule_with_state_store(
                "w1",
                "node-a",
                now_ms,
                100,
                &policy,
                &h.recovery_store,
                &h.dead_letter_store,
                &file_state_store,
            )
            .expect("run replay schedule")
    };
    assert_eq!(run_at(2000), 1);
    assert_eq!(
        file_state_store
            .load_state("w1", "node-a")
            .expect("load state after first")
            .last_replay_at_ms,
        Some(2000)
    );
    assert_eq!(run_at(2050), 0);
    assert_eq!(run_at(2105), 1);
    assert_eq!(
        h.recovery_store
            .load_pending("w1", "node-a")
            .expect("load pending")
            .len(),
        2
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn run_replay_schedule_with_state_store_rejects_interval_overflow_without_mutation() {
    let h = DeadLetterReplayTestHarness::new();
    h.seed_replay_state("node-a", Some(i64::MIN), false);
    h.append_dead_letters(
        "node-a",
        1000,
        1,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );

    let error = h
        .client
        .run_revocation_dead_letter_replay_schedule_with_state_store(
            "w1",
            "node-a",
            1000,
            100,
            &replay_policy(1, 2),
            &h.recovery_store,
            &h.dead_letter_store,
            &h.replay_state_store,
        )
        .expect_err("interval overflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("replay schedule elapsed overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(
        h.replay_state_store
            .load_state("w1", "node-a")
            .expect("load replay state after overflow")
            .last_replay_at_ms,
        Some(i64::MIN)
    );
    assert!(
        h.recovery_store
            .load_pending("w1", "node-a")
            .expect("load pending after overflow")
            .is_empty()
    );
}

#[test]
fn run_replay_schedule_coordinated_with_state_store_respects_lease() {
    let h = DeadLetterReplayTestHarness::new();
    let (coordinator_store, coordinator_a) = new_store_backed_coordinator();
    let coordinator_b =
        StoreBackedMembershipRevocationScheduleCoordinator::new(Arc::clone(&coordinator_store));
    let policy = replay_policy(2, 2);
    h.append_dead_letters(
        "node-target",
        1000,
        1,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );

    let coordination_world_id = "w1::revocation-dead-letter-replay::node-target";
    assert!(
        coordinator_a
            .acquire(coordination_world_id, "node-a", 1000, 500)
            .expect("acquire lease with node-a")
    );
    let run_coord = |now_ms: i64| {
        h.client
            .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store(
                "w1",
                "node-target",
                "node-b",
                now_ms,
                100,
                &policy,
                &h.recovery_store,
                &h.dead_letter_store,
                &h.replay_state_store,
                &coordinator_b,
                500,
            )
            .expect("run coordinated replay")
    };
    assert_eq!(run_coord(1001), 0);
    coordinator_a
        .release(coordination_world_id, "node-a")
        .expect("release node-a lease");
    assert_eq!(run_coord(1105), 1);
    assert_eq!(
        h.replay_state_store
            .load_state("w1", "node-target")
            .expect("load replay state")
            .last_replay_at_ms,
        Some(1105)
    );
}

#[test]
fn run_replay_schedule_with_state_store_rejects_invalid_policy() {
    let h = DeadLetterReplayTestHarness::new();
    let error = h
        .client
        .run_revocation_dead_letter_replay_schedule_with_state_store(
            "w1",
            "node-a",
            1000,
            100,
            &replay_policy(0, 1),
            &h.recovery_store,
            &h.dead_letter_store,
            &h.replay_state_store,
        )
        .expect_err("invalid policy should fail");
    let WorldError::DistributedValidationFailed { reason } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert!(reason.contains("max_replay_per_run"));
}

#[test]
fn recommend_replay_policy_increases_max_replay_for_high_backlog() {
    let h = DeadLetterReplayTestHarness::new();
    h.append_dead_letters(
        "node-a",
        1000,
        8,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let current_policy = replay_policy(2, 3);
    let recommendation = h
        .client
        .recommend_revocation_dead_letter_replay_policy(
            "w1",
            "node-a",
            &current_policy,
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            16,
            8,
        )
        .expect("recommend policy");
    assert!(recommendation.max_replay_per_run > current_policy.max_replay_per_run);
}

#[test]
fn recommend_replay_policy_decreases_max_replay_for_low_backlog_and_healthy_metrics() {
    let h = DeadLetterReplayTestHarness::new();
    for (ts, count) in [(1000, 6), (1100, 5)] {
        h.append_metrics(
            "node-a",
            ts,
            MembershipRevocationAlertDeliveryMetrics {
                attempted: count,
                succeeded: count,
                ..Default::default()
            },
        );
    }
    let recommendation = h
        .client
        .recommend_revocation_dead_letter_replay_policy(
            "w1",
            "node-a",
            &replay_policy(5, 3),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            4,
            1,
            16,
            8,
        )
        .expect("recommend policy");
    assert_eq!(recommendation.max_replay_per_run, 4);
}

#[test]
fn recommend_replay_policy_reduces_retry_streak_when_capacity_preferred() {
    let h = DeadLetterReplayTestHarness::new();
    h.seed_replay_state("node-a", Some(900), true);
    h.append_dead_letters(
        "node-a",
        1000,
        1,
        1,
        MembershipRevocationAlertDeadLetterReason::CapacityEvicted,
    );
    h.append_dead_letters(
        "node-a",
        1001,
        1,
        2,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let recommendation = h
        .client
        .recommend_revocation_dead_letter_replay_policy(
            "w1",
            "node-a",
            &replay_policy(4, 4),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            4,
            1,
            16,
            8,
        )
        .expect("recommend policy");
    assert_eq!(recommendation.max_retry_limit_exceeded_streak, 3);
}

#[test]
fn recommend_replay_policy_uses_large_ratio_without_saturation_distortion() {
    let h = DeadLetterReplayTestHarness::new();
    h.append_dead_letters(
        "node-a",
        1000,
        1,
        1,
        MembershipRevocationAlertDeadLetterReason::CapacityEvicted,
    );
    h.append_metrics(
        "node-a",
        1200,
        MembershipRevocationAlertDeliveryMetrics {
            attempted: usize::MAX,
            succeeded: usize::MAX / 2,
            dead_lettered: usize::MAX / 2 + 1,
            ..Default::default()
        },
    );
    let recommendation = h
        .client
        .recommend_revocation_dead_letter_replay_policy(
            "w1",
            "node-a",
            &replay_policy(4, 6),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            1,
            1,
            16,
            8,
        )
        .expect("recommend policy");
    assert_eq!(recommendation.max_retry_limit_exceeded_streak, 5);
}

#[test]
fn run_coordinated_replay_with_adaptive_policy_returns_updated_policy() {
    let h = DeadLetterReplayTestHarness::new();
    let (_, coordinator) = new_store_backed_coordinator();
    h.append_dead_letters(
        "node-target",
        1000,
        6,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let current_policy = replay_policy(2, 2);
    let (replayed, updated_policy) = h
        .client
        .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_adaptive_policy(
            "w1",
            "node-target",
            "node-runner",
            1200,
            50,
            &current_policy,
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            &coordinator,
            500,
            8,
            1,
            16,
            8,
        )
        .expect("run adaptive coordinated replay");
    assert!(updated_policy.max_replay_per_run >= current_policy.max_replay_per_run);
    assert_eq!(replayed, updated_policy.max_replay_per_run.min(6));
}

#[test]
fn recommend_guarded_policy_respects_cooldown_window() {
    let h = DeadLetterReplayTestHarness::new();
    h.seed_replay_state("node-a", Some(1000), false);
    h.append_dead_letters(
        "node-a",
        2000,
        12,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let current_policy = replay_policy(3, 3);
    let guarded = h
        .client
        .recommend_revocation_dead_letter_replay_policy_with_adaptive_guard(
            "w1",
            "node-a",
            1200,
            &current_policy,
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            32,
            8,
            500,
            4,
            2,
        )
        .expect("recommend guarded policy");
    assert_eq!(guarded, current_policy);
}

#[test]
fn recommend_guarded_policy_rejects_cooldown_overflow_without_mutation() {
    let h = DeadLetterReplayTestHarness::new();
    h.seed_replay_state("node-a", Some(i64::MIN), false);
    let error = h
        .client
        .recommend_revocation_dead_letter_replay_policy_with_adaptive_guard(
            "w1",
            "node-a",
            1000,
            &replay_policy(3, 3),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            32,
            8,
            500,
            4,
            2,
        )
        .expect_err("cooldown overflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("policy cooldown elapsed overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(
        h.replay_state_store
            .load_state("w1", "node-a")
            .expect("load replay state after overflow")
            .last_replay_at_ms,
        Some(i64::MIN)
    );
}

#[test]
fn recommend_guarded_policy_clamps_step_change() {
    let h = DeadLetterReplayTestHarness::new();
    h.append_dead_letters(
        "node-a",
        3000,
        40,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let guarded = h
        .client
        .recommend_revocation_dead_letter_replay_policy_with_adaptive_guard(
            "w1",
            "node-a",
            5000,
            &replay_policy(12, 4),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            64,
            8,
            100,
            2,
            1,
        )
        .expect("recommend guarded policy");
    assert_eq!(guarded.max_replay_per_run, 14);
    assert_eq!(guarded.max_retry_limit_exceeded_streak, 5);
}

#[test]
fn recommend_guarded_policy_rejects_invalid_guard_bounds() {
    let h = DeadLetterReplayTestHarness::new();
    let error = h
        .client
        .recommend_revocation_dead_letter_replay_policy_with_adaptive_guard(
            "w1",
            "node-a",
            1000,
            &MembershipRevocationDeadLetterReplayPolicy::default(),
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            64,
            8,
            0,
            2,
            1,
        )
        .expect_err("invalid guard bounds should fail");
    let WorldError::DistributedValidationFailed { reason } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert!(reason.contains("policy_cooldown_ms"));
}

#[test]
fn run_coordinated_replay_with_guarded_adaptive_policy_uses_guarded_policy() {
    let h = DeadLetterReplayTestHarness::new();
    h.seed_replay_state("node-target", Some(1000), false);
    let (_, coordinator) = new_store_backed_coordinator();
    h.append_dead_letters(
        "node-target",
        4000,
        6,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let current_policy = replay_policy(2, 2);
    let (replayed, guarded_policy) = h
        .client
        .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_guarded_adaptive_policy(
            "w1",
            "node-target",
            "node-runner",
            1200,
            50,
            &current_policy,
            &h.replay_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            &coordinator,
            500,
            8,
            1,
            16,
            8,
            500,
            4,
            2,
        )
        .expect("run guarded adaptive replay");
    assert_eq!(guarded_policy, current_policy);
    assert_eq!(replayed, 2);
}
