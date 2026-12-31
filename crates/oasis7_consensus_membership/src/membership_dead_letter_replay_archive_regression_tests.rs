use super::core_tests::*;

#[test]
fn governance_recovery_drill_alert_rejects_silence_age_overflow_without_mutation() {
    let harness = ArchiveDrillHarness::new();
    let drill_run_report = sample_scheduled_emergency_drill_report(Some(1));

    let error = harness
        .client
        .emit_revocation_dead_letter_replay_rollback_governance_recovery_drill_alert_if_needed(
            "w1",
            "node-a",
            i64::MIN,
            &drill_run_report,
            &default_drill_alert_policy(200),
            &harness.drill_alert_store,
            &harness.alert_sink,
        )
        .expect_err("silence age underflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("alert silence age overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(
        harness
            .drill_alert_store
            .load_state("w1", "node-a")
            .expect("load drill alert state after overflow")
            .last_alert_at_ms,
        None
    );
    assert!(
        harness
            .alert_sink
            .list()
            .expect("list emitted alerts")
            .is_empty(),
        "overflow should not emit alerts"
    );
}

#[test]
fn governance_recovery_drill_alert_rejects_cooldown_age_overflow_without_mutation() {
    let harness = ArchiveDrillHarness::new();
    harness
        .drill_alert_store
        .save_state(
            "w1",
            "node-a",
            &DrillAlertState {
                last_alert_at_ms: Some(1),
            },
        )
        .expect("seed drill alert state");
    let drill_run_report = sample_scheduled_emergency_drill_report(None);

    let error = harness
        .client
        .emit_revocation_dead_letter_replay_rollback_governance_recovery_drill_alert_if_needed(
            "w1",
            "node-a",
            i64::MIN,
            &drill_run_report,
            &default_drill_alert_policy(200),
            &harness.drill_alert_store,
            &harness.alert_sink,
        )
        .expect_err("cooldown age underflow should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("alert cooldown age overflow"),
        "unexpected error: {message}"
    );
    assert_eq!(
        harness
            .drill_alert_store
            .load_state("w1", "node-a")
            .expect("load drill alert state after overflow")
            .last_alert_at_ms,
        Some(1)
    );
    assert!(
        harness
            .alert_sink
            .list()
            .expect("list emitted alerts")
            .is_empty(),
        "overflow should not emit alerts"
    );
}

#[test]
fn governance_archive_tiered_offload_drill_alert_orchestration_runs_end_to_end() {
    let harness = ArchiveDrillHarness::new();
    harness.seed_rollback_state(None, 3, AuditLevel::Emergency, Some(980));
    append_audits(
        &harness.hot_store,
        "node-a",
        &[
            (700, AuditLevel::Normal, 0),
            (900, AuditLevel::Emergency, 3),
        ],
    );

    let run_report = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_archive_tiered_offload_with_drill_schedule_and_alert(
            "w1",
            "node-a",
            1_000,
            &AuditRetentionPolicy {
                max_records: 2,
                max_age_ms: 10_000,
            },
            &TieredOffloadPolicy {
                hot_max_records: 1,
                offload_min_age_ms: 200,
                max_offload_records: 10,
            },
            &DrillSchedulePolicy {
                drill_interval_ms: 100,
                recent_audit_limit: 5,
            },
            &default_drill_alert_policy(500),
            &harness.hot_store,
            &harness.cold_store,
            &harness.schedule_store,
            &harness.drill_alert_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
            &harness.alert_sink,
        )
        .expect("run orchestration");
    assert_eq!(run_report.prune_report.before, 2);
    assert!(run_report.offload_report.offloaded >= 1);
    assert!(run_report.drill_run_report.drill_executed);
    assert!(run_report.drill_alert_report.alert_emitted);
    assert_eq!(harness.alert_sink.list().expect("list alerts").len(), 1);
}

#[test]
fn governance_tiered_offload_rejects_invalid_policy() {
    let harness = ArchiveDrillHarness::new();
    let error = harness
        .client
        .offload_revocation_dead_letter_replay_rollback_governance_audit_archive_tiered(
            "w1",
            "node-a",
            1_000,
            &TieredOffloadPolicy {
                hot_max_records: 0,
                offload_min_age_ms: 10,
                max_offload_records: 1,
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect_err("invalid offload policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("hot_max_records must be positive"),
        "unexpected error: {message}"
    );
}

#[test]
fn governance_recovery_drill_alert_rejects_invalid_policy() {
    let harness = ArchiveDrillHarness::new();
    let drill_run_report = DrillScheduledRunReport {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        scheduled_at_ms: 1_000,
        drill_due: false,
        drill_executed: false,
        next_due_at_ms: Some(1_100),
        drill_report: None,
    };
    let error = harness
        .client
        .emit_revocation_dead_letter_replay_rollback_governance_recovery_drill_alert_if_needed(
            "w1",
            "node-a",
            1_000,
            &drill_run_report,
            &DrillAlertPolicy {
                max_alert_silence_ms: 100,
                rollback_streak_threshold: 0,
                alert_cooldown_ms: 100,
            },
            &harness.drill_alert_store,
            &harness.alert_sink,
        )
        .expect_err("invalid alert policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("rollback_streak_threshold must be positive"),
        "unexpected error: {message}"
    );
}

#[test]
fn governance_audit_aggregate_query_filters_levels_and_min_time() {
    let harness = ArchiveDrillHarness::new();
    append_audits(
        &harness.hot_store,
        "node-a",
        &[
            (700, AuditLevel::Normal, 0),
            (980, AuditLevel::Emergency, 3),
        ],
    );
    append_audits(
        &harness.hot_store,
        "node-b",
        &[(960, AuditLevel::Stable, 1)],
    );
    append_audits(
        &harness.cold_store,
        "node-a",
        &[(940, AuditLevel::Emergency, 2)],
    );
    append_audits(
        &harness.cold_store,
        "node-b",
        &[(910, AuditLevel::Normal, 0)],
    );

    let report = harness
        .client
        .query_revocation_dead_letter_replay_rollback_governance_audit_archive_aggregated(
            "w1",
            &["node-a".to_string(), "node-b".to_string()],
            &AggregateQueryPolicy {
                include_hot: true,
                include_cold: true,
                max_records: 10,
                min_audited_at_ms: Some(930),
                levels: vec![AuditLevel::Stable, AuditLevel::Emergency],
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect("aggregate query");
    assert_eq!(report.world_id, "w1");
    assert_eq!(report.queried_node_count, 2);
    assert_eq!(report.scanned_hot, 3);
    assert_eq!(report.scanned_cold, 2);
    assert_eq!(report.returned, 3);
    assert_eq!(
        report
            .records
            .iter()
            .map(|r| r.audit.audited_at_ms)
            .collect::<Vec<_>>(),
        vec![980, 960, 940]
    );
    assert_eq!(report.records[0].tier, ArchiveTier::Hot);
}

#[test]
fn governance_audit_aggregate_query_rejects_invalid_policy() {
    let harness = ArchiveDrillHarness::new();
    let error = harness
        .client
        .query_revocation_dead_letter_replay_rollback_governance_audit_archive_aggregated(
            "w1",
            &["node-a".to_string()],
            &AggregateQueryPolicy {
                include_hot: false,
                include_cold: false,
                max_records: 10,
                min_audited_at_ms: None,
                levels: Vec::new(),
            },
            &harness.hot_store,
            &harness.cold_store,
        )
        .expect_err("invalid aggregate query policy should fail");
    let message = format!("{error:?}");
    assert!(
        message.contains("requires include_hot or include_cold"),
        "unexpected error: {message}"
    );
}

#[test]
fn governance_recovery_drill_alert_event_bus_file_round_trip() {
    let root = temp_membership_dir("governance-recovery-drill-alert-event-bus");
    fs::create_dir_all(&root).expect("create temp dir");
    let bus = FileDrillAlertEventBus::new(&root).expect("create event bus");
    let event = DrillAlertEvent {
        world_id: "w1".to_string(),
        node_id: "node-a".to_string(),
        event_at_ms: 1_000,
        outcome: DrillAlertOutcome::Emitted,
        reasons: vec!["emergency_history_detected".to_string()],
        severity: Some(MembershipRevocationAlertSeverity::Critical),
    };
    bus.publish("w1", "node-a", &event).expect("publish event");
    assert_eq!(bus.list("w1", "node-a").expect("list events"), vec![event]);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn governance_recovery_drill_alert_event_bus_file_lists_cold_and_hot_records() {
    let root = temp_membership_dir("governance-recovery-drill-alert-event-bus-tiered");
    fs::create_dir_all(&root).expect("create temp dir");
    let bus = FileDrillAlertEventBus::new(&root).expect("create event bus");

    let total = 4_100_i64;
    for event_at_ms in 0..total {
        bus.publish(
            "w1",
            "node-a",
            &DrillAlertEvent {
                world_id: "w1".to_string(),
                node_id: "node-a".to_string(),
                event_at_ms,
                outcome: DrillAlertOutcome::Emitted,
                reasons: vec![format!("reason-{event_at_ms}")],
                severity: Some(MembershipRevocationAlertSeverity::Warn),
            },
        )
        .expect("publish event");
    }

    let listed = bus.list("w1", "node-a").expect("list events");
    assert_eq!(listed.len(), total as usize);
    assert_eq!(listed.first().map(|event| event.event_at_ms), Some(0));
    assert_eq!(
        listed.last().map(|event| event.event_at_ms),
        Some(total - 1)
    );
    assert!(
        root.join("w1.node-a.revocation-dead-letter-replay-rollback-governance-recovery-drill-alert-event.cold.refs.jsonl")
            .exists(),
        "tiered offload should create cold refs when hot window overflows"
    );
    let _ = fs::remove_dir_all(root);
}

#[test]
fn governance_archive_tiered_offload_drill_alert_event_bus_orchestration_publishes_event() {
    let harness = ArchiveDrillHarness::new();
    harness.seed_rollback_state(None, 3, AuditLevel::Emergency, Some(980));
    append_audits(
        &harness.hot_store,
        "node-a",
        &[(900, AuditLevel::Emergency, 3)],
    );

    let run_report = harness
        .client
        .run_revocation_dead_letter_replay_rollback_governance_archive_tiered_offload_with_drill_schedule_alert_and_event_bus(
            "w1",
            "node-a",
            1_000,
            &AuditRetentionPolicy {
                max_records: 2,
                max_age_ms: 10_000,
            },
            &TieredOffloadPolicy {
                hot_max_records: 1,
                offload_min_age_ms: 200,
                max_offload_records: 10,
            },
            &DrillSchedulePolicy {
                drill_interval_ms: 100,
                recent_audit_limit: 5,
            },
            &default_drill_alert_policy(500),
            &harness.hot_store,
            &harness.cold_store,
            &harness.schedule_store,
            &harness.drill_alert_store,
            &harness.rollback_alert_store,
            &harness.rollback_governance_store,
            &harness.hot_store,
            &harness.alert_sink,
            &harness.event_bus,
        )
        .expect("run orchestration with event bus");
    assert!(run_report.run_report.drill_alert_report.alert_emitted);
    assert_eq!(run_report.alert_event.outcome, DrillAlertOutcome::Emitted);
    let events = harness
        .event_bus
        .list("w1", "node-a")
        .expect("list event bus records");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, DrillAlertOutcome::Emitted);
}
