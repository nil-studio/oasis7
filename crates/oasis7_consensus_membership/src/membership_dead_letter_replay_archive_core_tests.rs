pub(super) use std::fs;

pub(super) use crate::error::WorldError;
pub(super) use crate::test_support::{sample_client, temp_membership_dir};
pub(super) use crate::*;

pub(super) type AuditLevel = MembershipRevocationDeadLetterReplayRollbackGovernanceLevel;
pub(super) type AuditRecord = MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord;
pub(super) type AuditRetentionPolicy =
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionPolicy;
pub(super) type TieredOffloadPolicy =
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditTieredOffloadPolicy;
pub(super) type AggregateQueryPolicy =
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditAggregateQueryPolicy;
pub(super) type ArchiveTier =
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditArchiveTier;
pub(super) type InMemoryAuditStore =
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore;
pub(super) type FileAuditStore =
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore;
pub(super) type DrillSchedulePolicy =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillSchedulePolicy;
pub(super) type DrillScheduleState =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleState;
pub(super) type InMemoryDrillScheduleStore =
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleStateStore;
pub(super) type FileDrillScheduleStore =
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleStateStore;
pub(super) type DrillScheduledRunReport =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduledRunReport;
pub(super) type DrillReport =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillReport;
pub(super) type DrillAlertPolicy =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertPolicy;
pub(super) type DrillAlertState =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertState;
pub(super) type InMemoryDrillAlertStore =
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertStateStore;
pub(super) type DrillAlertEvent =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent;
pub(super) type DrillAlertOutcome =
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome;
pub(super) type InMemoryDrillAlertEventBus =
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus;
pub(super) type FileDrillAlertEventBus =
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus;
pub(super) type RollbackAlertState = MembershipRevocationDeadLetterReplayRollbackAlertState;
pub(super) type InMemoryRollbackAlertStore =
    InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore;
pub(super) type RollbackGovernanceState =
    MembershipRevocationDeadLetterReplayRollbackGovernanceState;
pub(super) type InMemoryRollbackGovernanceStore =
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore;

pub(super) fn sample_governance_audit_record(
    world_id: &str,
    node_id: &str,
    audited_at_ms: i64,
    governance_level: AuditLevel,
    rollback_streak: usize,
) -> AuditRecord {
    AuditRecord {
        world_id: world_id.to_string(),
        node_id: node_id.to_string(),
        audited_at_ms,
        governance_level,
        rollback_streak,
        rolled_back: rollback_streak > 0,
        applied_policy: MembershipRevocationDeadLetterReplayPolicy {
            max_replay_per_run: 4,
            max_retry_limit_exceeded_streak: 2,
        },
        alert_emitted: false,
    }
}

pub(super) fn append_audits(
    store: &impl MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore,
    node_id: &str,
    entries: &[(i64, AuditLevel, usize)],
) {
    for &(audited_at_ms, level, streak) in entries {
        MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore::append(
            store,
            "w1",
            node_id,
            &sample_governance_audit_record("w1", node_id, audited_at_ms, level, streak),
        )
        .expect("append governance audit record");
    }
}

pub(super) fn list_audits(
    store: &impl MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore,
    node_id: &str,
) -> Vec<AuditRecord> {
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore::list(
        store, "w1", node_id,
    )
    .expect("list governance audit records")
}

pub(super) fn default_drill_alert_policy(alert_cooldown_ms: i64) -> DrillAlertPolicy {
    DrillAlertPolicy {
        max_alert_silence_ms: 100,
        rollback_streak_threshold: 2,
        alert_cooldown_ms,
    }
}

pub(super) fn sample_scheduled_emergency_drill_report(
    last_alert_at_ms: Option<i64>,
) -> DrillScheduledRunReport {
    DrillScheduledRunReport {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        scheduled_at_ms: 1_000,
        drill_due: true,
        drill_executed: true,
        next_due_at_ms: Some(1_100),
        drill_report: Some(DrillReport {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            drill_at_ms: 1_000,
            alert_state: RollbackAlertState { last_alert_at_ms },
            governance_state: RollbackGovernanceState {
                rollback_streak: 3,
                last_level: AuditLevel::Emergency,
                last_level_updated_at_ms: Some(980),
            },
            recent_audits: vec![sample_governance_audit_record(
                "w1",
                "node-a",
                990,
                AuditLevel::Emergency,
                3,
            )],
            has_emergency_history: true,
        }),
    }
}

pub(super) struct ArchiveDrillHarness {
    pub(super) client: MembershipSyncClient,
    pub(super) hot_store: InMemoryAuditStore,
    pub(super) cold_store: InMemoryAuditStore,
    pub(super) schedule_store: InMemoryDrillScheduleStore,
    pub(super) drill_alert_store: InMemoryDrillAlertStore,
    pub(super) rollback_alert_store: InMemoryRollbackAlertStore,
    pub(super) rollback_governance_store: InMemoryRollbackGovernanceStore,
    pub(super) alert_sink: InMemoryMembershipRevocationAlertSink,
    pub(super) event_bus: InMemoryDrillAlertEventBus,
}

impl ArchiveDrillHarness {
    pub(super) fn new() -> Self {
        Self {
            client: sample_client(),
            hot_store: InMemoryAuditStore::new(),
            cold_store: InMemoryAuditStore::new(),
            schedule_store: InMemoryDrillScheduleStore::new(),
            drill_alert_store: InMemoryDrillAlertStore::new(),
            rollback_alert_store: InMemoryRollbackAlertStore::new(),
            rollback_governance_store: InMemoryRollbackGovernanceStore::new(),
            alert_sink: InMemoryMembershipRevocationAlertSink::new(),
            event_bus: InMemoryDrillAlertEventBus::new(),
        }
    }

    pub(super) fn seed_rollback_state(
        &self,
        last_alert_at_ms: Option<i64>,
        rollback_streak: usize,
        last_level: AuditLevel,
        last_level_updated_at_ms: Option<i64>,
    ) {
        self.rollback_alert_store
            .save_alert_state("w1", "node-a", &RollbackAlertState { last_alert_at_ms })
            .expect("save rollback alert state");
        self.rollback_governance_store
            .save_governance_state(
                "w1",
                "node-a",
                &RollbackGovernanceState {
                    rollback_streak,
                    last_level,
                    last_level_updated_at_ms,
                },
            )
            .expect("save rollback governance state");
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct ReplaceFailingGovernanceAuditRetentionStore {
    pub(super) inner: InMemoryAuditStore,
}

impl ReplaceFailingGovernanceAuditRetentionStore {
    pub(super) fn new() -> Self {
        Self {
            inner: InMemoryAuditStore::new(),
        }
    }
}

impl MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore
    for ReplaceFailingGovernanceAuditRetentionStore
{
    fn append(
        &self,
        world_id: &str,
        node_id: &str,
        record: &AuditRecord,
    ) -> Result<(), WorldError> {
        MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore::append(
            &self.inner,
            world_id,
            node_id,
            record,
        )
    }

    fn list(&self, world_id: &str, node_id: &str) -> Result<Vec<AuditRecord>, WorldError> {
        MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore::list(
            &self.inner,
            world_id,
            node_id,
        )
    }

    fn replace(
        &self,
        _world_id: &str,
        _node_id: &str,
        _records: &[AuditRecord],
    ) -> Result<(), WorldError> {
        Err(WorldError::Io(
            "injected failure for governance audit retention replace".into(),
        ))
    }
}

#[test]
fn governance_audit_archive_prune_rewrites_file_store() {
    let client = sample_client();
    let root = temp_membership_dir("governance-audit-retention-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileAuditStore::new(&root).expect("create governance audit retention file store");
    append_audits(
        &store,
        "node-a",
        &[
            (1_000, AuditLevel::Normal, 0),
            (1_100, AuditLevel::Stable, 1),
            (1_200, AuditLevel::Emergency, 2),
        ],
    );

    let report = client
        .prune_revocation_dead_letter_replay_rollback_governance_audit_archive(
            "w1",
            "node-a",
            1_400,
            &AuditRetentionPolicy {
                max_records: 1,
                max_age_ms: 250,
            },
            &store,
        )
        .expect("prune governance audits");
    assert_eq!(report.before, 3);
    assert_eq!(report.after, 1);
    assert_eq!(report.pruned_by_age, 2);
    assert_eq!(report.pruned_by_capacity, 0);

    let kept = list_audits(&store, "node-a");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].audited_at_ms, 1_200);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn governance_recovery_drill_schedule_state_store_file_round_trip() {
    let root = temp_membership_dir("governance-recovery-drill-schedule-state-store");
    fs::create_dir_all(&root).expect("create temp dir");
    let store = FileDrillScheduleStore::new(&root).expect("create schedule state store");
    let state = DrillScheduleState {
        last_drill_at_ms: Some(1_234),
    };
    store
        .save_state("w1", "node-a", &state)
        .expect("save schedule state");
    assert_eq!(
        store
            .load_state("w1", "node-a")
            .expect("load schedule state"),
        state
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn governance_audit_archive_prune_rejects_age_overflow_without_mutation() {
    let harness = ArchiveDrillHarness::new();
    append_audits(
        &harness.hot_store,
        "node-a",
        &[(i64::MAX, AuditLevel::Normal, 0)],
    );

    let err = harness
        .client
        .prune_revocation_dead_letter_replay_rollback_governance_audit_archive(
            "w1",
            "node-a",
            i64::MIN,
            &AuditRetentionPolicy {
                max_records: 8,
                max_age_ms: 1_000,
            },
            &harness.hot_store,
        )
        .expect_err("age overflow should fail");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.contains("audit age overflow")
    ));

    let records = list_audits(&harness.hot_store, "node-a");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].audited_at_ms, i64::MAX);
}

#[test]
fn governance_recovery_drill_schedule_executes_when_due_and_persists_state() {
    let harness = ArchiveDrillHarness::new();
    harness.seed_rollback_state(Some(900), 2, AuditLevel::Emergency, Some(900));
    append_audits(
        &harness.hot_store,
        "node-a",
        &[
            (800, AuditLevel::Normal, 0),
            (900, AuditLevel::Stable, 1),
            (1_000, AuditLevel::Emergency, 2),
        ],
    );

    let policy = DrillSchedulePolicy {
        drill_interval_ms: 100,
        recent_audit_limit: 2,
    };
    let first = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill_schedule(
            "w1",
            "node-a",
            1_100,
            &policy,
            &harness.schedule_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
        )
        .expect("first drill schedule run");
    assert!(first.drill_due);
    assert!(first.drill_executed);
    assert_eq!(first.next_due_at_ms, Some(1_200));
    assert_eq!(
        first
            .drill_report
            .as_ref()
            .expect("first drill report")
            .recent_audits
            .len(),
        2
    );

    let second = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill_schedule(
            "w1",
            "node-a",
            1_150,
            &policy,
            &harness.schedule_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
        )
        .expect("second drill schedule run");
    assert!(!second.drill_due);
    assert!(!second.drill_executed);
    assert!(second.drill_report.is_none());
    assert_eq!(second.next_due_at_ms, Some(1_200));
    assert_eq!(
        harness
            .schedule_store
            .load_state("w1", "node-a")
            .expect("load schedule state")
            .last_drill_at_ms,
        Some(1_100)
    );
}

#[test]
fn governance_recovery_drill_schedule_rejects_next_due_overflow_without_mutation() {
    let harness = ArchiveDrillHarness::new();
    harness
        .schedule_store
        .save_state(
            "w1",
            "node-a",
            &DrillScheduleState {
                last_drill_at_ms: Some(i64::MAX - 1),
            },
        )
        .expect("seed schedule state");

    let err = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill_schedule(
            "w1",
            "node-a",
            i64::MAX - 1,
            &DrillSchedulePolicy {
                drill_interval_ms: 100,
                recent_audit_limit: 1,
            },
            &harness.schedule_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
        )
        .expect_err("next due overflow should fail");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.contains("next_due_at_ms overflow")
    ));
    assert_eq!(
        harness
            .schedule_store
            .load_state("w1", "node-a")
            .expect("load schedule state after overflow")
            .last_drill_at_ms,
        Some(i64::MAX - 1)
    );
}

#[test]
fn governance_recovery_drill_schedule_rejects_invalid_policy() {
    let harness = ArchiveDrillHarness::new();
    let error = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_recovery_drill_schedule(
            "w1",
            "node-a",
            1_200,
            &DrillSchedulePolicy {
                drill_interval_ms: 0,
                recent_audit_limit: 1,
            },
            &harness.schedule_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
        )
        .expect_err("invalid schedule policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("drill_interval_ms must be positive"),
        "unexpected error: {message}"
    );
}

#[test]
fn governance_archive_and_drill_schedule_orchestration_runs_prune_then_drill() {
    let harness = ArchiveDrillHarness::new();
    harness.seed_rollback_state(Some(950), 1, AuditLevel::Stable, Some(950));
    append_audits(
        &harness.hot_store,
        "node-a",
        &[(700, AuditLevel::Normal, 0), (900, AuditLevel::Stable, 1)],
    );

    let run_report = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_archive_retention_and_recovery_drill_schedule(
            "w1",
            "node-a",
            1_000,
            &AuditRetentionPolicy {
                max_records: 1,
                max_age_ms: 10_000,
            },
            &DrillSchedulePolicy {
                drill_interval_ms: 100,
                recent_audit_limit: 5,
            },
            &harness.hot_store,
            &harness.schedule_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
        )
        .expect("run archive and drill schedule orchestration");
    assert_eq!(run_report.prune_report.before, 2);
    assert_eq!(run_report.prune_report.after, 1);
    assert!(run_report.drill_run_report.drill_executed);
    assert_eq!(
        run_report
            .drill_run_report
            .drill_report
            .expect("drill report")
            .recent_audits
            .len(),
        1
    );
}

#[test]
fn governance_audit_tiered_offload_moves_records_by_age_and_capacity() {
    let harness = ArchiveDrillHarness::new();
    let entries: Vec<_> = [100, 200, 300, 900, 950]
        .into_iter()
        .enumerate()
        .map(|(index, ts)| (ts, AuditLevel::Stable, index))
        .collect();
    append_audits(&harness.hot_store, "node-a", &entries);

    let report = harness
        .client
        .offload_revocation_dead_letter_replay_rollback_governance_audit_archive_tiered(
            "w1",
            "node-a",
            1_000,
            &TieredOffloadPolicy {
                hot_max_records: 2,
                offload_min_age_ms: 700,
                max_offload_records: 20,
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect("offload tiered archive");
    assert_eq!(report.offloaded, 3);
    assert_eq!(report.offloaded_by_age, 3);
    assert_eq!(report.offloaded_by_capacity, 0);
    assert_eq!(report.kept_due_to_rate_limit, 0);

    let hot_records = list_audits(&harness.hot_store, "node-a");
    assert_eq!(
        hot_records
            .iter()
            .map(|r| r.audited_at_ms)
            .collect::<Vec<_>>(),
        vec![900, 950]
    );
    let cold_records = list_audits(&harness.cold_store, "node-a");
    assert_eq!(
        cold_records
            .iter()
            .map(|r| r.audited_at_ms)
            .collect::<Vec<_>>(),
        vec![100, 200, 300]
    );
}

#[test]
fn governance_audit_tiered_offload_respects_rate_limit() {
    let harness = ArchiveDrillHarness::new();
    let entries: Vec<_> = [900, 910, 920, 930, 940]
        .into_iter()
        .map(|ts| (ts, AuditLevel::Normal, 0))
        .collect();
    append_audits(&harness.hot_store, "node-a", &entries);

    let report = harness
        .client
        .offload_revocation_dead_letter_replay_rollback_governance_audit_archive_tiered(
            "w1",
            "node-a",
            1_000,
            &TieredOffloadPolicy {
                hot_max_records: 2,
                offload_min_age_ms: 10_000,
                max_offload_records: 1,
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect("offload with rate limit");
    assert_eq!(report.offloaded, 1);
    assert_eq!(report.offloaded_by_age, 0);
    assert_eq!(report.offloaded_by_capacity, 1);
    assert_eq!(report.kept_due_to_rate_limit, 2);
    assert_eq!(list_audits(&harness.hot_store, "node-a").len(), 4);
    assert_eq!(list_audits(&harness.cold_store, "node-a").len(), 1);
}

#[test]
fn governance_audit_tiered_offload_rejects_age_overflow_without_mutation() {
    let harness = ArchiveDrillHarness::new();
    append_audits(&harness.hot_store, "node-a", &[(1, AuditLevel::Stable, 1)]);
    append_audits(
        &harness.cold_store,
        "node-a",
        &[(800, AuditLevel::Normal, 0)],
    );

    let error = harness
        .client
        .offload_revocation_dead_letter_replay_rollback_governance_audit_archive_tiered(
            "w1",
            "node-a",
            i64::MIN,
            &TieredOffloadPolicy {
                hot_max_records: 1,
                offload_min_age_ms: 100,
                max_offload_records: 10,
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect_err("offload age underflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("tiered offload audit age overflow"),
        "unexpected error: {message}"
    );

    let hot_records = list_audits(&harness.hot_store, "node-a");
    assert_eq!(hot_records.len(), 1);
    assert_eq!(hot_records[0].audited_at_ms, 1);
    let cold_records = list_audits(&harness.cold_store, "node-a");
    assert_eq!(cold_records.len(), 1);
    assert_eq!(cold_records[0].audited_at_ms, 800);
}

#[test]
fn governance_audit_tiered_offload_rolls_back_cold_layer_when_hot_replace_fails() {
    let client = sample_client();
    let hot_store = ReplaceFailingGovernanceAuditRetentionStore::new();
    let cold_store = InMemoryAuditStore::new();
    append_audits(&hot_store, "node-a", &[(100, AuditLevel::Emergency, 3)]);
    append_audits(&cold_store, "node-a", &[(50, AuditLevel::Normal, 0)]);

    let error = client
        .offload_revocation_dead_letter_replay_rollback_governance_audit_archive_tiered(
            "w1",
            "node-a",
            1_000,
            &TieredOffloadPolicy {
                hot_max_records: 1,
                offload_min_age_ms: 10,
                max_offload_records: 10,
            },
            &hot_store,
            &cold_store,
        )
        .expect_err("hot replace failure should bubble");
    let message = format!("{error:?}");
    assert!(
        message.contains("cold layer rolled back"),
        "unexpected error: {message}"
    );

    let cold_records = list_audits(&cold_store, "node-a");
    assert_eq!(cold_records.len(), 1);
    assert_eq!(cold_records[0].audited_at_ms, 50);
}

#[test]
fn governance_recovery_drill_alert_emits_and_honors_cooldown() {
    let harness = ArchiveDrillHarness::new();
    let alert_policy = default_drill_alert_policy(200);
    let drill_run_report = sample_scheduled_emergency_drill_report(None);

    let first = harness
        .client
        .emit_revocation_dead_letter_replay_rollback_governance_recovery_drill_alert_if_needed(
            "w1",
            "node-a",
            1_000,
            &drill_run_report,
            &alert_policy,
            &harness.drill_alert_store,
            &harness.alert_sink,
        )
        .expect("first alert run");
    assert!(first.anomaly_detected);
    assert!(first.alert_emitted);
    assert!(!first.cooldown_blocked);

    let second = harness
        .client
        .emit_revocation_dead_letter_replay_rollback_governance_recovery_drill_alert_if_needed(
            "w1",
            "node-a",
            1_050,
            &drill_run_report,
            &alert_policy,
            &harness.drill_alert_store,
            &harness.alert_sink,
        )
        .expect("second alert run");
    assert!(second.anomaly_detected);
    assert!(!second.alert_emitted);
    assert!(second.cooldown_blocked);

    let alerts = harness.alert_sink.list().expect("list emitted alerts");
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].code, "rollback_governance_recovery_drill_anomaly");
}
