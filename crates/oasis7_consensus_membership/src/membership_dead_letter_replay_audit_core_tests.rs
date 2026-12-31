pub(super) use std::fs;

pub(super) use crate::{
    FileMembershipRevocationDeadLetterReplayPolicyAuditStore,
    FileMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    InMemoryMembershipRevocationAlertDeadLetterStore,
    InMemoryMembershipRevocationAlertRecoveryStore, InMemoryMembershipRevocationAlertSink,
    InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore,
    InMemoryMembershipRevocationDeadLetterReplayPolicyStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    InMemoryMembershipRevocationDeadLetterReplayStateStore,
    InMemoryMembershipRevocationScheduleCoordinator, MembershipRevocationAlertDeadLetterReason,
    MembershipRevocationAlertDeadLetterStore, MembershipRevocationAlertDeliveryMetrics,
    MembershipRevocationDeadLetterReplayPolicy,
    MembershipRevocationDeadLetterReplayPolicyAdoptionAuditDecision,
    MembershipRevocationDeadLetterReplayPolicyAdoptionAuditRecord,
    MembershipRevocationDeadLetterReplayPolicyAuditStore,
    MembershipRevocationDeadLetterReplayPolicyState,
    MembershipRevocationDeadLetterReplayPolicyStore,
    MembershipRevocationDeadLetterReplayRollbackAlertPolicy,
    MembershipRevocationDeadLetterReplayRollbackAlertState,
    MembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceLevel,
    MembershipRevocationDeadLetterReplayRollbackGovernancePolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceState,
    MembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    MembershipRevocationDeadLetterReplayRollbackGuard,
};

pub(super) use crate::test_support::sample_client;

pub(super) use crate::test_support::temp_membership_dir;

pub(super) use crate::test_support::sample_dead_letter;

pub(super) fn unhealthy_metrics() -> MembershipRevocationAlertDeliveryMetrics {
    MembershipRevocationAlertDeliveryMetrics {
        attempted: 10,
        succeeded: 2,
        failed: 6,
        deferred: 0,
        buffered: 2,
        dropped_capacity: 0,
        dropped_retry_limit: 2,
        dead_lettered: 4,
    }
}

pub(super) fn unstable_policy_state(
    last_rollback_at_ms: Option<i64>,
) -> MembershipRevocationDeadLetterReplayPolicyState {
    MembershipRevocationDeadLetterReplayPolicyState {
        active_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 8,
            max_retry_limit_exceeded_streak: 1,
        },
        last_stable_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 4,
            max_retry_limit_exceeded_streak: 2,
        },
        last_policy_update_at_ms: Some(1_000),
        last_stable_at_ms: Some(900),
        last_rollback_at_ms,
    }
}

#[test]
fn replay_policy_audit_store_file_round_trip() {
    let root = temp_membership_dir("dead-letter-replay-policy-audit-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileMembershipRevocationDeadLetterReplayPolicyAuditStore::new(&root)
        .expect("create replay policy audit store");

    let record = MembershipRevocationDeadLetterReplayPolicyAdoptionAuditRecord {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        audited_at_ms: 1200,
        decision: MembershipRevocationDeadLetterReplayPolicyAdoptionAuditDecision::Adopted,
        recommended_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 6,
            max_retry_limit_exceeded_streak: 2,
        },
        applied_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 6,
            max_retry_limit_exceeded_streak: 2,
        },
        stable_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 4,
            max_retry_limit_exceeded_streak: 2,
        },
        backlog_dead_letters: 2,
        backlog_pending: 1,
        metrics: MembershipRevocationAlertDeliveryMetrics {
            attempted: 5,
            succeeded: 5,
            failed: 0,
            deferred: 0,
            buffered: 0,
            dropped_capacity: 0,
            dropped_retry_limit: 0,
            dead_lettered: 0,
        },
        rollback_triggered: false,
    };
    store
        .append("w1", "node-a", &record)
        .expect("append audit record");

    let loaded = store.list("w1", "node-a").expect("list audit records");
    assert_eq!(loaded, vec![record]);

    let _ = fs::remove_dir_all(root);
}

struct AuditReplayHarness {
    client: crate::MembershipSyncClient,
    replay_state_store: InMemoryMembershipRevocationDeadLetterReplayStateStore,
    replay_policy_store: InMemoryMembershipRevocationDeadLetterReplayPolicyStore,
    replay_policy_audit_store: InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore,
    rollback_alert_state_store: InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    rollback_governance_state_store:
        InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    rollback_governance_audit_store:
        InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    recovery_store: InMemoryMembershipRevocationAlertRecoveryStore,
    dead_letter_store: InMemoryMembershipRevocationAlertDeadLetterStore,
    coordinator: InMemoryMembershipRevocationScheduleCoordinator,
    alert_sink: InMemoryMembershipRevocationAlertSink,
    rollback_alert_state: MembershipRevocationDeadLetterReplayRollbackAlertState,
    fallback_policy: MembershipRevocationDeadLetterReplayPolicy,
    rollback_guard: MembershipRevocationDeadLetterReplayRollbackGuard,
    rollback_alert_policy: MembershipRevocationDeadLetterReplayRollbackAlertPolicy,
    rollback_governance_policy: MembershipRevocationDeadLetterReplayRollbackGovernancePolicy,
}

impl AuditReplayHarness {
    fn new(max_rollbacks_per_window: usize, alert_cooldown_ms: i64) -> Self {
        Self {
            client: sample_client(),
            replay_state_store: InMemoryMembershipRevocationDeadLetterReplayStateStore::new(),
            replay_policy_store: InMemoryMembershipRevocationDeadLetterReplayPolicyStore::new(),
            replay_policy_audit_store:
                InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore::new(),
            rollback_alert_state_store:
                InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore::new(),
            rollback_governance_state_store:
                InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore::new(),
            rollback_governance_audit_store:
                InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore::new(),
            recovery_store: InMemoryMembershipRevocationAlertRecoveryStore::new(),
            dead_letter_store: InMemoryMembershipRevocationAlertDeadLetterStore::new(),
            coordinator: InMemoryMembershipRevocationScheduleCoordinator::new(),
            alert_sink: InMemoryMembershipRevocationAlertSink::new(),
            rollback_alert_state: MembershipRevocationDeadLetterReplayRollbackAlertState::default(),
            fallback_policy: MembershipRevocationDeadLetterReplayPolicy {
                max_replay_per_run: 4,
                max_retry_limit_exceeded_streak: 2,
            },
            rollback_guard: MembershipRevocationDeadLetterReplayRollbackGuard {
                min_attempted: 4,
                failure_ratio_per_mille: 500,
                dead_letter_ratio_per_mille: 350,
                rollback_cooldown_ms: 100,
            },
            rollback_alert_policy: MembershipRevocationDeadLetterReplayRollbackAlertPolicy {
                rollback_window_ms: 5_000,
                max_rollbacks_per_window,
                min_attempted: 4,
                alert_cooldown_ms,
            },
            rollback_governance_policy:
                MembershipRevocationDeadLetterReplayRollbackGovernancePolicy {
                    level_one_rollback_streak: 1,
                    level_two_rollback_streak: 3,
                    level_two_emergency_policy: MembershipRevocationDeadLetterReplayPolicy {
                        max_replay_per_run: 1,
                        max_retry_limit_exceeded_streak: 1,
                    },
                },
        }
    }

    fn seed_unhealthy(&self, dead_letter_at_ms: i64, last_rollback_at_ms: i64) {
        self.replay_policy_store
            .save_policy_state(
                "w1",
                "node-a",
                &unstable_policy_state(Some(last_rollback_at_ms)),
            )
            .expect("seed unstable policy state");
        self.dead_letter_store
            .append(&sample_dead_letter(
                "w1",
                "node-a",
                dead_letter_at_ms,
                4,
                MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
            ))
            .expect("append dead letter");
        self.dead_letter_store
            .append_delivery_metrics("w1", "node-a", dead_letter_at_ms, &unhealthy_metrics())
            .expect("append metrics");
    }

    fn run_audit_and_alert(
        &mut self,
        now_ms: i64,
        min_streak: usize,
    ) -> Result<
        (
            usize,
            MembershipRevocationDeadLetterReplayPolicy,
            bool,
            bool,
        ),
        crate::error::WorldError,
    > {
        self.client
            .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_persisted_guarded_policy_with_audit_and_alert(
                "w1",
                "node-a",
                "coordinator-1",
                now_ms,
                1,
                &self.fallback_policy,
                &self.replay_state_store,
                &self.replay_policy_store,
                &self.replay_policy_audit_store,
                &self.recovery_store,
                &self.dead_letter_store,
                &self.coordinator,
                500,
                4,
                min_streak,
                16,
                4,
                20,
                4,
                2,
                &self.rollback_guard,
                &self.rollback_alert_policy,
                &mut self.rollback_alert_state,
                &self.alert_sink,
            )
    }

    fn run_governance_archive(
        &self,
        now_ms: i64,
    ) -> Result<
        (
            usize,
            MembershipRevocationDeadLetterReplayPolicy,
            bool,
            bool,
            MembershipRevocationDeadLetterReplayRollbackGovernanceLevel,
        ),
        crate::error::WorldError,
    > {
        self.client
            .run_revocation_dead_letter_replay_schedule_coordinated_with_state_store_and_persisted_guarded_policy_with_audit_alert_store_governance_and_archive(
                "w1",
                "node-a",
                "coordinator-1",
                now_ms,
                1,
                &self.fallback_policy,
                &self.replay_state_store,
                &self.replay_policy_store,
                &self.replay_policy_audit_store,
                &self.rollback_alert_state_store,
                &self.rollback_governance_state_store,
                &self.rollback_governance_audit_store,
                &self.recovery_store,
                &self.dead_letter_store,
                &self.coordinator,
                500,
                4,
                2,
                16,
                4,
                20,
                4,
                2,
                &self.rollback_guard,
                &self.rollback_alert_policy,
                &self.rollback_governance_policy,
                &self.alert_sink,
            )
    }
}

#[test]
fn run_with_audit_records_rollback_without_emitting_alert_when_below_threshold() {
    let mut h = AuditReplayHarness::new(2, 500);
    h.seed_unhealthy(1000, 900);

    let (replayed, applied_policy, rolled_back, alert_emitted) = h
        .run_audit_and_alert(1200, 2)
        .expect("run with audit and alert");

    assert_eq!(replayed, 1);
    assert!(rolled_back);
    assert!(!alert_emitted);
    assert_eq!(
        applied_policy,
        MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 4,
            max_retry_limit_exceeded_streak: 2,
        }
    );
    let records = h
        .replay_policy_audit_store
        .list("w1", "node-a")
        .expect("list policy audit records");
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].decision,
        MembershipRevocationDeadLetterReplayPolicyAdoptionAuditDecision::RolledBackToStable
    );
    assert!(records[0].rollback_triggered);
    assert_eq!(records[0].metrics.attempted, 10);
    assert!(h.rollback_alert_state.last_alert_at_ms.is_none());
    assert!(h.alert_sink.list().expect("list emitted alerts").is_empty());
}

#[test]
fn run_with_audit_emits_rollback_alert_and_honors_cooldown() {
    let mut h = AuditReplayHarness::new(1, 200);
    let run_once =
        |h: &mut AuditReplayHarness, now_ms: i64, state_last_rollback_at_ms: i64| -> (bool, bool) {
            h.seed_unhealthy(now_ms, state_last_rollback_at_ms);
            let (_, _, rolled_back, alert_emitted) =
                h.run_audit_and_alert(now_ms, 2).expect("run with audit");
            (rolled_back, alert_emitted)
        };

    assert_eq!(run_once(&mut h, 1200, 1000), (true, true));
    assert_eq!(h.rollback_alert_state.last_alert_at_ms, Some(1200));

    assert_eq!(run_once(&mut h, 1300, 1100), (true, false));
    assert_eq!(h.rollback_alert_state.last_alert_at_ms, Some(1200));

    assert_eq!(run_once(&mut h, 1500, 1300), (true, true));
    assert_eq!(h.rollback_alert_state.last_alert_at_ms, Some(1500));

    let alerts = h.alert_sink.list().expect("list alerts");
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts[0].code, "dead_letter_replay_policy_rollback_anomaly");
    assert_eq!(alerts[1].code, "dead_letter_replay_policy_rollback_anomaly");

    let records = h
        .replay_policy_audit_store
        .list("w1", "node-a")
        .expect("list audit records");
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|record| record.rollback_triggered));
}

#[test]
fn run_with_audit_rejects_rollback_window_age_overflow_without_mutating_alert_state() {
    let mut h = AuditReplayHarness::new(1, 500);
    h.seed_unhealthy(1_000, 900);
    let stable = MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: 4,
        max_retry_limit_exceeded_streak: 2,
    };
    h.replay_policy_audit_store
        .append(
            "w1",
            "node-a",
            &MembershipRevocationDeadLetterReplayPolicyAdoptionAuditRecord {
                world_id: "w1".to_string(),
                node_id: "node-a".to_string(),
                audited_at_ms: i64::MIN,
                decision:
                    MembershipRevocationDeadLetterReplayPolicyAdoptionAuditDecision::RolledBackToStable,
                recommended_policy: stable.clone(),
                applied_policy: stable.clone(),
                stable_policy: stable,
                backlog_dead_letters: 1,
                backlog_pending: 0,
                metrics: unhealthy_metrics(),
                rollback_triggered: true,
            },
        )
        .expect("seed historical audit");

    let error = h
        .run_audit_and_alert(1_000, 2)
        .expect_err("rollback window overflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("rollback window age overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(h.rollback_alert_state.last_alert_at_ms, None);
    assert!(
        h.alert_sink.list().expect("list alerts").is_empty(),
        "overflow should not emit alerts"
    );
}

#[test]
fn run_with_audit_rejects_cooldown_age_overflow_without_mutating_alert_state() {
    let mut h = AuditReplayHarness::new(1, 500);
    h.rollback_alert_state.last_alert_at_ms = Some(i64::MIN);
    h.seed_unhealthy(1_000, 900);

    let error = h
        .run_audit_and_alert(1_000, 2)
        .expect_err("cooldown overflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("alert cooldown age overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(h.rollback_alert_state.last_alert_at_ms, Some(i64::MIN));
    assert!(
        h.alert_sink.list().expect("list alerts").is_empty(),
        "overflow should not emit alerts"
    );
}

#[test]
fn run_with_audit_rejects_invalid_rollback_alert_policy() {
    let mut h = AuditReplayHarness::new(1, 10);
    h.fallback_policy = MembershipRevocationDeadLetterReplayPolicy::default();
    h.rollback_guard = MembershipRevocationDeadLetterReplayRollbackGuard::default();
    h.rollback_alert_policy.rollback_window_ms = 0;

    let error = h
        .run_audit_and_alert(1200, 1)
        .expect_err("invalid rollback alert policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("rollback_window_ms must be positive"),
        "unexpected error: {message}"
    );
}

#[test]
fn rollback_alert_state_store_file_round_trip() {
    let root = temp_membership_dir("dead-letter-replay-rollback-alert-state-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileMembershipRevocationDeadLetterReplayRollbackAlertStateStore::new(&root)
        .expect("create rollback alert state store");
    let state = MembershipRevocationDeadLetterReplayRollbackAlertState {
        last_alert_at_ms: Some(1234),
    };
    store
        .save_alert_state("w1", "node-a", &state)
        .expect("save rollback alert state");
    let loaded = store
        .load_alert_state("w1", "node-a")
        .expect("load rollback alert state");
    assert_eq!(loaded, state);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rollback_governance_state_store_file_round_trip() {
    let root = temp_membership_dir("dead-letter-replay-rollback-governance-state-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore::new(&root)
        .expect("create rollback governance state store");
    let state = MembershipRevocationDeadLetterReplayRollbackGovernanceState {
        rollback_streak: 3,
        last_level: MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Stable,
        last_level_updated_at_ms: Some(1300),
    };
    store
        .save_governance_state("w1", "node-a", &state)
        .expect("save governance state");
    let loaded = store
        .load_governance_state("w1", "node-a")
        .expect("load governance state");
    assert_eq!(loaded, state);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rollback_governance_audit_store_file_round_trip() {
    let root = temp_membership_dir("dead-letter-replay-rollback-governance-audit-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore::new(&root)
        .expect("create rollback governance audit store");
    let record = MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        audited_at_ms: 1234,
        governance_level: MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Stable,
        rollback_streak: 2,
        rolled_back: true,
        applied_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 4,
            max_retry_limit_exceeded_streak: 2,
        },
        alert_emitted: false,
    };
    store
        .append("w1", "node-a", &record)
        .expect("append governance audit record");
    let loaded = store
        .list("w1", "node-a")
        .expect("list governance audit records");
    assert_eq!(loaded, vec![record]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn run_with_governance_archive_appends_audit_record() {
    let h = AuditReplayHarness::new(10, 500);
    h.seed_unhealthy(1200, 1000);

    let (replayed, policy, rolled_back, alert_emitted, governance_level) = h
        .run_governance_archive(1200)
        .expect("run with governance archive");
    assert_eq!(replayed, 1);
    assert!(rolled_back);
    assert!(!alert_emitted);
    assert_eq!(
        governance_level,
        MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Stable
    );

    let records = h
        .rollback_governance_audit_store
        .list("w1", "node-a")
        .expect("list governance audit records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].governance_level, governance_level);
    assert_eq!(records[0].applied_policy, policy);
    assert!(records[0].rolled_back);
}

#[test]
fn run_with_governance_archive_rejects_rollback_streak_overflow_without_mutation() {
    let h = AuditReplayHarness::new(10, 500);
    h.seed_unhealthy(1200, 1000);
    h.rollback_governance_state_store
        .save_governance_state(
            "w1",
            "node-a",
            &MembershipRevocationDeadLetterReplayRollbackGovernanceState {
                rollback_streak: usize::MAX,
                last_level: MembershipRevocationDeadLetterReplayRollbackGovernanceLevel::Emergency,
                last_level_updated_at_ms: Some(1100),
            },
        )
        .expect("seed governance state");

    let error = h
        .run_governance_archive(1200)
        .expect_err("rollback streak overflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("rollback_streak overflow"),
        "unexpected error: {message}"
    );

    let governance_state = h
        .rollback_governance_state_store
        .load_governance_state("w1", "node-a")
        .expect("load governance state after overflow");
    assert_eq!(governance_state.rollback_streak, usize::MAX);
    let governance_records = h
        .rollback_governance_audit_store
        .list("w1", "node-a")
        .expect("list governance audit records after overflow");
    assert!(governance_records.is_empty());
}
