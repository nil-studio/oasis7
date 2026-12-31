use super::core_tests::*;
use crate::test_support::DeadLetterReplayTestHarness;

fn audit_record(
    audited_at_ms: i64,
    governance_level: MembershipRevocationDeadLetterReplayRollbackGovernanceLevel,
    rollback_streak: usize,
    max_replay_per_run: usize,
    max_retry_limit_exceeded_streak: usize,
    alert_emitted: bool,
) -> MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord {
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        audited_at_ms,
        governance_level,
        rollback_streak,
        rolled_back: rollback_streak > 0,
        applied_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run,
            max_retry_limit_exceeded_streak,
        },
        alert_emitted,
    }
}

fn run_governed_replay_step(
    h: &DeadLetterReplayTestHarness,
    now_ms: i64,
    seeded_last_rollback_at_ms: i64,
    max_rollbacks_per_window: usize,
    governance_policy: &MembershipRevocationDeadLetterReplayRollbackGovernancePolicy,
) -> (
    MembershipRevocationDeadLetterReplayPolicy,
    bool,
    bool,
    MembershipRevocationDeadLetterReplayRollbackGovernanceLevel,
) {
    h.replay_policy_store
        .save_policy_state(
            "w1",
            "node-a",
            &unstable_policy_state(Some(seeded_last_rollback_at_ms)),
        )
        .expect("seed unstable policy state");
    h.append_dead_letters(
        "node-a",
        now_ms,
        1,
        4,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
    );
    h.append_metrics("node-a", now_ms, unhealthy_metrics());
    let fallback_policy = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 2,
    };
    let rollback_guard = MembershipRevocationDeadLetterReplayRollbackGuard {
        min_attempted: 4,
        failure_ratio_per_mille: 500,
        dead_letter_ratio_per_mille: 350,
        rollback_cooldown_ms: 100,
    };
    let rollback_alert_policy = MembershipRevocationDeadLetterReplayRollbackAlertPolicy {
        rollback_window_ms: 5_000,
        max_rollbacks_per_window,
        min_attempted: 4,
        alert_cooldown_ms: 500,
    };
    let (_, policy, rolled_back, alert_emitted, level) = h
        .client
        .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_persisted_guarded_policy_with_audit_alert_store_and_governance(
            "w1",
            "node-a",
            "coordinator-1",
            now_ms,
            1,
            &fallback_policy,
            &h.replay_state_store,
            &h.replay_policy_store,
            &h.replay_policy_audit_store,
            &h.rollback_alert_state_store,
            &h.rollback_governance_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            &h.coordinator,
            500,
            4,
            2,
            16,
            4,
            20,
            4,
            2,
            &rollback_guard,
            &rollback_alert_policy,
            governance_policy,
            &h.alert_sink,
        )
        .expect("run with governance");
    (policy, rolled_back, alert_emitted, level)
}

#[test]
fn rollback_governance_recovery_drill_reports_recent_audits_and_emergency_history() {
    let h = DeadLetterReplayTestHarness::new();
    let alert_state = MembershipRevocationDeadLetterReplayRollbackAlertState {
        last_alert_at_ms: Some(1400),
    };
    h.rollback_alert_state_store
        .save_alert_state("w1", "node-a", &alert_state)
        .expect("save alert state");
    let governance_state = MembershipRevocationDeadLetterReplayRollbackGovernanceState {
        rollback_streak: 3,
        last_level: MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Emergency,
        last_level_updated_at_ms: Some(1500),
    };
    h.rollback_governance_state_store
        .save_governance_state("w1", "node-a", &governance_state)
        .expect("save governance state");

    let normal = audit_record(
        1200,
        MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Normal,
        0,
        6,
        3,
        false,
    );
    let emergency = audit_record(
        1300,
        MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Emergency,
        2,
        1,
        1,
        true,
    );
    let stable = audit_record(
        1400,
        MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Stable,
        1,
        4,
        2,
        false,
    );
    for record in [&normal, &emergency, &stable] {
        h.rollback_governance_audit_store
            .append("w1", "node-a", record)
            .expect("append governance record");
    }

    let report = h
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill(
            "w1",
            "node-a",
            1600,
            2,
            &h.rollback_alert_state_store,
            &h.rollback_governance_state_store,
            &h.rollback_governance_audit_store,
        )
        .expect("run governance recovery drill");
    assert_eq!(report.world_id, "w1");
    assert_eq!(report.node_id, "node-a");
    assert_eq!(report.drill_at_ms, 1600);
    assert_eq!(report.alert_state, alert_state);
    assert_eq!(report.governance_state, governance_state);
    assert_eq!(report.recent_audits, vec![emergency, stable]);
    assert!(report.has_emergency_history);
}

#[test]
fn rollback_governance_recovery_drill_rejects_zero_recent_audit_limit() {
    let h = DeadLetterReplayTestHarness::new();
    let error = h
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill(
            "w1",
            "node-a",
            1600,
            0,
            &h.rollback_alert_state_store,
            &h.rollback_governance_state_store,
            &h.rollback_governance_audit_store,
        )
        .expect_err("zero recent_audit_limit should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("recent_audit_limit must be positive"),
        "unexpected error: {message}"
    );
}

#[test]
fn run_with_alert_state_store_persists_cooldown_between_runs() {
    let h = DeadLetterReplayTestHarness::new();
    let governance_policy = MembershipRevocationDeadLetterReplayRollbackGovernancePolicy {
        level_one_rollback_streak: 10,
        level_two_rollback_streak: 20,
        level_two_emergency_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 1,
            max_retry_limit_exceeded_streak: 1,
        },
    };
    let (_, rolled_1, alert_1, _) = run_governed_replay_step(&h, 1200, 1000, 1, &governance_policy);
    assert_eq!((rolled_1, alert_1), (true, true));
    let (_, rolled_2, alert_2, _) = run_governed_replay_step(&h, 1300, 1100, 1, &governance_policy);
    assert_eq!((rolled_2, alert_2), (true, false));
    assert_eq!(
        h.rollback_alert_state_store
            .load_alert_state("w1", "node-a")
            .expect("load stored rollback alert state")
            .last_alert_at_ms,
        Some(1200)
    );
}

#[test]
fn run_with_governance_escalates_level_and_overrides_policy() {
    let h = DeadLetterReplayTestHarness::new();
    let emergency_policy = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 1,
        max_retry_limit_exceeded_streak: 1,
    };
    let governance_policy = MembershipRevocationDeadLetterReplayRollbackGovernancePolicy {
        level_one_rollback_streak: 1,
        level_two_rollback_streak: 2,
        level_two_emergency_policy: emergency_policy.clone(),
    };
    let (p1, rolled_1, _, l1) = run_governed_replay_step(&h, 1200, 1000, 10, &governance_policy);
    assert!(rolled_1);
    assert_eq!(
        (p1, l1),
        (
            MembershipRevocationDeadLetterReplayPolicy {
                max_replay_per_run: 4,
                max_retry_limit_exceeded_streak: 2,
            },
            MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Stable,
        )
    );

    let (p2, rolled_2, _, l2) = run_governed_replay_step(&h, 1400, 1200, 10, &governance_policy);
    assert!(rolled_2);
    assert_eq!(
        (p2, l2),
        (
            emergency_policy.clone(),
            MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Emergency,
        )
    );
    assert_eq!(
        h.replay_policy_store
            .load_policy_state("w1", "node-a")
            .expect("load policy state")
            .active_policy,
        emergency_policy
    );
    let gov_state = h
        .rollback_governance_state_store
        .load_governance_state("w1", "node-a")
        .expect("load governance state");
    assert_eq!(gov_state.rollback_streak, 2);
    assert_eq!(
        gov_state.last_level,
        MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Emergency
    );
}

#[test]
fn run_with_governance_rejects_invalid_policy() {
    let h = DeadLetterReplayTestHarness::new();
    let invalid_governance_policy = MembershipRevocationDeadLetterReplayRollbackGovernancePolicy {
        level_one_rollback_streak: 2,
        level_two_rollback_streak: 1,
        level_two_emergency_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 1,
            max_retry_limit_exceeded_streak: 1,
        },
    };
    let error = h
        .client
        .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_persisted_guarded_policy_with_audit_alert_store_and_governance(
            "w1",
            "node-a",
            "coordinator-1",
            1200,
            1,
            &MembershipRevocationDeadLetterReplayPolicy::default(),
            &h.replay_state_store,
            &h.replay_policy_store,
            &h.replay_policy_audit_store,
            &h.rollback_alert_state_store,
            &h.rollback_governance_state_store,
            &h.recovery_store,
            &h.dead_letter_store,
            &h.coordinator,
            500,
            4,
            1,
            16,
            4,
            20,
            4,
            2,
            &MembershipRevocationDeadLetterReplayRollbackGuard::default(),
            &MembershipRevocationDeadLetterReplayRollbackAlertPolicy::default(),
            &invalid_governance_policy,
            &h.alert_sink,
        )
        .expect_err("invalid governance policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("thresholds are invalid"),
        "unexpected error: {message}"
    );
}
