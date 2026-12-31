use std::fs;

use crate::error::WorldError;
use crate::test_support::{
    DeadLetterReplayTestHarness, new_store_backed_coordinator, temp_membership_dir,
};
use crate::{
    FileMembershipRevocationDeadLetterReplayPolicyStore, MembershipRevocationAlertDeadLetterReason,
    MembershipRevocationAlertDeliveryMetrics, MembershipRevocationDeadLetterReplayPolicy,
    MembershipRevocationDeadLetterReplayPolicyState,
    MembershipRevocationDeadLetterReplayPolicyStore,
    MembershipRevocationDeadLetterReplayRollbackGuard,
};

fn policy_state(
    active: (usize, usize),
    stable: (usize, usize),
    last_rollback_at_ms: Option<i64>,
) -> MembershipRevocationDeadLetterReplayPolicyState {
    MembershipRevocationDeadLetterReplayPolicyState {
        active_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: active.0,
            max_retry_limit_exceeded_streak: active.1,
        },
        last_stable_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: stable.0,
            max_retry_limit_exceeded_streak: stable.1,
        },
        last_policy_update_at_ms: Some(1000),
        last_stable_at_ms: Some(900),
        last_rollback_at_ms,
    }
}

fn recommend_persisted(
    h: &DeadLetterReplayTestHarness,
    now_ms: i64,
    fallback: &MembershipRevocationDeadLetterReplayPolicy,
    guard: &MembershipRevocationDeadLetterReplayRollbackGuard,
) -> Result<(MembershipRevocationDeadLetterReplayPolicy, bool), WorldError> {
    h.client
        .recommend_revocation_dead_letter_replay_policy_with_persistence_and_rollback_guard(
            "w1",
            "node-a",
            now_ms,
            fallback,
            &h.replay_state_store,
            &h.replay_policy_store,
            &h.recovery_store,
            &h.dead_letter_store,
            8,
            1,
            16,
            8,
            100,
            3,
            2,
            guard,
        )
}

#[test]
fn replay_policy_store_file_round_trip() {
    let root = temp_membership_dir("dead-letter-replay-policy-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileMembershipRevocationDeadLetterReplayPolicyStore::new(&root)
        .expect("create replay policy store");
    let mut state = policy_state((6, 2), (4, 3), Some(1_100));
    state.last_policy_update_at_ms = Some(1_200);
    state.last_stable_at_ms = Some(1_000);
    store
        .save_policy_state("w1", "node-a", &state)
        .expect("save policy state");
    assert_eq!(
        store
            .load_policy_state("w1", "node-a")
            .expect("load policy state"),
        state
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn recommend_with_persistence_promotes_stable_policy_when_healthy() {
    let h = DeadLetterReplayTestHarness::new();
    h.append_metrics(
        "node-a",
        1000,
        MembershipRevocationAlertDeliveryMetrics {
            attempted: 6,
            succeeded: 6,
            ..Default::default()
        },
    );
    let fallback = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 3,
    };
    let guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 4,
        failure_ratio_per_mille: 500,
        dead_letter_ratio_per_mille: 500,
        rollback_cooldown_ms: 200,
    };
    let (recommended, rolled_back) =
        recommend_persisted(&h, 1500, &fallback, &guard).expect("recommend persisted policy");
    assert!(!rolled_back);
    assert_eq!(recommended.max_replay_per_run, 3);
    let stored = h
        .replay_policy_store
        .load_policy_state("w1", "node-a")
        .expect("load persisted policy state");
    assert_eq!(stored.active_policy, recommended);
    assert_eq!(stored.last_stable_policy, recommended);
    assert_eq!(stored.last_policy_update_at_ms, Some(1500));
    assert_eq!(stored.last_stable_at_ms, Some(1500));
}

#[test]
fn recommend_with_persistence_rolls_back_when_metrics_unhealthy() {
    let h = DeadLetterReplayTestHarness::new();
    h.replay_policy_store
        .save_policy_state("w1", "node-a", &policy_state((9, 1), (3, 3), None))
        .expect("seed policy state");
    h.append_metrics(
        "node-a",
        1200,
        MembershipRevocationAlertDeliveryMetrics {
            attempted: 12,
            succeeded: 1,
            failed: 8,
            dropped_capacity: 1,
            dropped_retry_limit: 1,
            dead_lettered: 2,
            ..Default::default()
        },
    );
    let guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 8,
        failure_ratio_per_mille: 500,
        dead_letter_ratio_per_mille: 120,
        rollback_cooldown_ms: 100,
    };
    let fallback = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 3,
    };
    let (recommended, rolled_back) =
        recommend_persisted(&h, 1300, &fallback, &guard).expect("recommend persisted policy");
    assert!(rolled_back);
    assert_eq!(
        recommended,
        MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 3,
            max_retry_limit_exceeded_streak: 3,
        }
    );
    let state = h
        .replay_policy_store
        .load_policy_state("w1", "node-a")
        .expect("load policy state after rollback");
    assert_eq!(state.active_policy, recommended);
    assert_eq!(state.last_rollback_at_ms, Some(1300));
}

#[test]
fn recommend_with_persistence_rejects_rollback_cooldown_overflow_without_partial_update() {
    let h = DeadLetterReplayTestHarness::new();
    let seeded_state = policy_state((9, 1), (3, 3), Some(i64::MIN));
    h.replay_policy_store
        .save_policy_state("w1", "node-a", &seeded_state)
        .expect("seed policy state");
    h.append_metrics(
        "node-a",
        1200,
        MembershipRevocationAlertDeliveryMetrics {
            attempted: 12,
            succeeded: 1,
            failed: 8,
            dropped_capacity: 1,
            dropped_retry_limit: 1,
            dead_lettered: 2,
            ..Default::default()
        },
    );
    let guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 8,
        failure_ratio_per_mille: 500,
        dead_letter_ratio_per_mille: 120,
        rollback_cooldown_ms: 100,
    };
    let fallback = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 3,
    };
    let error = recommend_persisted(&h, 1300, &fallback, &guard)
        .expect_err("rollback cooldown overflow should fail");
    let WorldError::DistributedValidationFailed { reason } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert!(
        reason.contains("rollback cooldown elapsed overflow"),
        "unexpected error: {reason}"
    );
    assert_eq!(
        h.replay_policy_store
            .load_policy_state("w1", "node-a")
            .expect("load policy state after overflow"),
        seeded_state
    );
}

#[test]
fn run_coordinated_replay_with_persisted_guarded_policy_reports_rollback() {
    let h = DeadLetterReplayTestHarness::new();
    let (_, coordinator) = new_store_backed_coordinator();
    h.replay_policy_store
        .save_policy_state("w1", "node-target", &policy_state((6, 1), (2, 3), None))
        .expect("seed policy state");
    h.append_metrics(
        "node-target",
        2000,
        MembershipRevocationAlertDeliveryMetrics {
            attempted: 10,
            succeeded: 2,
            failed: 6,
            dropped_capacity: 1,
            dead_lettered: 2,
            ..Default::default()
        },
    );
    h.append_dead_letters(
        "node-target",
        3000,
        4,
        1,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    let fallback = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 3,
    };
    let guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 8,
        failure_ratio_per_mille: 500,
        dead_letter_ratio_per_mille: 150,
        rollback_cooldown_ms: 100,
    };
    let (replayed, policy, rolled_back) = h
        .client
        .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_persisted_guarded_policy(
            "w1",
            "node-target",
            "node-runner",
            2100,
            50,
            &fallback,
            &h.replay_state_store,
            &h.replay_policy_store,
            &h.recovery_store,
            &h.dead_letter_store,
            &coordinator,
            500,
            8,
            1,
            16,
            8,
            100,
            3,
            2,
            &guard,
        )
        .expect("run persisted guarded replay");
    assert!(rolled_back);
    assert_eq!(policy.max_replay_per_run, 2);
    assert_eq!(replayed, 2);
}

#[test]
fn recommend_with_persistence_rejects_invalid_rollback_guard() {
    let h = DeadLetterReplayTestHarness::new();
    let invalid_guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 0,
        ..Default::default()
    };
    let error = recommend_persisted(
        &h,
        1000,
        &MembershipRevocationDeadLetterReplayPolicy::default(),
        &invalid_guard,
    )
    .expect_err("invalid rollback guard should fail");
    let WorldError::DistributedValidationFailed { reason } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert!(reason.contains("min_attempted"));
}
