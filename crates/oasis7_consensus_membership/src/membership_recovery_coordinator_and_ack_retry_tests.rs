use super::core_tests::*;

#[test]
fn store_backed_schedule_coordinator_blocks_until_expired_or_released() {
    let store: Arc<dyn MembershipRevocationCoordinatorStateStore + Send + Sync> =
        Arc::new(InMemoryMembershipRevocationCoordinatorStateStore::new());
    let coordinator_a = StoreBackedMembershipRevocationScheduleCoordinator::new(Arc::clone(&store));
    let coordinator_b = StoreBackedMembershipRevocationScheduleCoordinator::new(Arc::clone(&store));

    assert!(
        coordinator_a
            .acquire("w1", "node-a", 1000, 500)
            .expect("acquire node-a")
    );
    assert!(
        !coordinator_b
            .acquire("w1", "node-b", 1200, 500)
            .expect("acquire node-b while held")
    );
    assert!(
        coordinator_b
            .acquire("w1", "node-b", 1601, 500)
            .expect("acquire node-b after expiry")
    );

    coordinator_b
        .release("w1", "node-b")
        .expect("release node-b");
    assert!(
        coordinator_a
            .acquire("w1", "node-a", 1602, 500)
            .expect("acquire node-a after release")
    );
}

#[test]
fn store_backed_schedule_coordinator_rejects_expiry_overflow_without_mutation() {
    let store: Arc<dyn MembershipRevocationCoordinatorStateStore + Send + Sync> =
        Arc::new(InMemoryMembershipRevocationCoordinatorStateStore::new());
    let coordinator = StoreBackedMembershipRevocationScheduleCoordinator::new(Arc::clone(&store));

    assert!(
        coordinator
            .acquire("w1", "node-a", 1000, 500)
            .expect("seed lease")
    );
    let seeded = store
        .load("w1")
        .expect("load seeded lease")
        .expect("seeded lease state");

    let err = coordinator
        .acquire("w1", "node-a", i64::MAX, 1)
        .expect_err("overflow should fail");
    match err {
        WorldError::DistributedValidationFailed { reason } => {
            assert!(reason.contains("lease expiry overflow"), "{reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let after = store
        .load("w1")
        .expect("load lease after overflow")
        .expect("lease should remain");
    assert_eq!(after, seeded);
}

#[test]
fn emit_revocation_reconcile_alerts_with_recovery_buffers_and_recovers() {
    let client = sample_client();
    let sink = FailOnceAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();

    let first = client
        .emit_revocation_reconcile_alerts_with_recovery(
            "w1",
            "node-a",
            &sink,
            &recovery_store,
            vec![
                sample_alert("w1", "node-a", 1000),
                sample_alert("w1", "node-a", 1001),
            ],
        )
        .expect("first emit with recovery");
    assert_eq!(first.recovered, 0);
    assert_eq!(first.emitted_new, 0);
    assert_eq!(first.buffered, 2);
    assert_eq!(first.deferred, 0);
    assert_eq!(first.dropped_capacity, 0);
    assert_eq!(first.dropped_retry_limit, 0);
    assert_eq!(first.delivery_metrics.attempted, 1);
    assert_eq!(first.delivery_metrics.failed, 1);
    assert_eq!(first.delivery_metrics.dead_lettered, 0);

    let pending_after_first = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after first");
    assert_eq!(pending_after_first.len(), 2);

    let second = client
        .emit_revocation_reconcile_alerts_with_recovery(
            "w1",
            "node-a",
            &sink,
            &recovery_store,
            Vec::new(),
        )
        .expect("second emit with recovery");
    assert_eq!(second.recovered, 2);
    assert_eq!(second.emitted_new, 0);
    assert_eq!(second.buffered, 0);
    assert_eq!(second.deferred, 0);
    assert_eq!(second.dropped_capacity, 0);
    assert_eq!(second.dropped_retry_limit, 0);
    assert_eq!(second.delivery_metrics.attempted, 2);
    assert_eq!(second.delivery_metrics.succeeded, 2);
    assert_eq!(second.delivery_metrics.dead_lettered, 0);

    let pending_after_second = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after second");
    assert!(pending_after_second.is_empty());
    assert_eq!(sink.emitted().len(), 2);
}

#[test]
fn emit_revocation_reconcile_alerts_with_ack_retry_defers_until_backoff_elapsed() {
    let client = sample_client();
    let sink = FailOnceAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 3,
        retry_backoff_ms: 100,
    };

    let first = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            1000,
            &sink,
            &recovery_store,
            vec![sample_alert("w1", "node-a", 1000)],
            &policy,
        )
        .expect("first emit");
    assert_eq!(first.recovered, 0);
    assert_eq!(first.emitted_new, 0);
    assert_eq!(first.buffered, 1);
    assert_eq!(first.deferred, 0);

    let pending_after_first = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after first");
    assert_eq!(pending_after_first[0].attempt, 1);
    assert_eq!(pending_after_first[0].next_retry_at_ms, 1100);

    let second = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            1050,
            &sink,
            &recovery_store,
            Vec::new(),
            &policy,
        )
        .expect("second emit");
    assert_eq!(second.recovered, 0);
    assert_eq!(second.emitted_new, 0);
    assert_eq!(second.buffered, 1);
    assert_eq!(second.deferred, 1);
    assert_eq!(sink.emitted().len(), 0);

    let third = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            1100,
            &sink,
            &recovery_store,
            Vec::new(),
            &policy,
        )
        .expect("third emit");
    assert_eq!(third.recovered, 1);
    assert_eq!(third.emitted_new, 0);
    assert_eq!(third.buffered, 0);
    assert_eq!(third.deferred, 0);
    assert_eq!(sink.emitted().len(), 1);
}

#[test]
fn emit_revocation_reconcile_alerts_with_ack_retry_rejects_retry_timestamp_overflow_without_mutation()
 {
    let client = sample_client();
    let sink = AlwaysFailAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 3,
        retry_backoff_ms: 1,
    };

    let err = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            i64::MAX,
            &sink,
            &recovery_store,
            vec![sample_alert("w1", "node-a", i64::MAX)],
            &policy,
        )
        .expect_err("retry timestamp overflow should fail");
    assert!(matches!(
        err,
        WorldError::DistributedValidationFailed { ref reason }
            if reason.contains("retry timestamp overflow")
    ));

    let pending = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending after overflow");
    assert!(pending.is_empty());
    assert_eq!(sink.attempts(), 1);
}

#[test]
fn emit_revocation_reconcile_alerts_with_ack_retry_drops_when_retry_limit_reached() {
    let client = sample_client();
    let sink = AlwaysFailAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 2,
        retry_backoff_ms: 0,
    };

    let first = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            1000,
            &sink,
            &recovery_store,
            vec![sample_alert("w1", "node-a", 1000)],
            &policy,
        )
        .expect("first emit");
    assert_eq!(first.buffered, 1);
    assert_eq!(first.dropped_retry_limit, 0);

    let second = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            1001,
            &sink,
            &recovery_store,
            Vec::new(),
            &policy,
        )
        .expect("second emit");
    assert_eq!(second.buffered, 0);
    assert_eq!(second.dropped_retry_limit, 1);
    assert_eq!(sink.attempts(), 2);

    let pending = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending");
    assert!(pending.is_empty());
}

#[test]
fn emit_revocation_reconcile_alerts_with_dead_letter_archives_retry_limit_drop() {
    let client = sample_client();
    let sink = AlwaysFailAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let dead_letter_store = InMemoryMembershipRevocationAlertDeadLetterStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 1,
        retry_backoff_ms: 0,
    };

    let report = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry_with_dead_letter(
            "w1",
            "node-a",
            1000,
            &sink,
            &recovery_store,
            vec![sample_alert("w1", "node-a", 1000)],
            &policy,
            &dead_letter_store,
        )
        .expect("emit with dead-letter retry limit");

    assert_eq!(report.buffered, 0);
    assert_eq!(report.dropped_retry_limit, 1);
    assert_eq!(report.delivery_metrics.attempted, 1);
    assert_eq!(report.delivery_metrics.failed, 1);
    assert_eq!(report.delivery_metrics.dead_lettered, 1);

    let dead_letters = dead_letter_store
        .list("w1", "node-a")
        .expect("list dead letters");
    assert_eq!(dead_letters.len(), 1);
    assert_eq!(
        dead_letters[0].reason,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded
    );
}

#[test]
fn emit_revocation_reconcile_alerts_with_ack_retry_enforces_capacity() {
    let client = sample_client();
    let sink = AlwaysFailAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 2,
        max_retry_attempts: 3,
        retry_backoff_ms: 0,
    };

    let report = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry(
            "w1",
            "node-a",
            2000,
            &sink,
            &recovery_store,
            vec![
                sample_alert("w1", "node-a", 2000),
                sample_alert("w1", "node-a", 2001),
                sample_alert("w1", "node-a", 2002),
            ],
            &policy,
        )
        .expect("emit with capacity policy");

    assert_eq!(report.buffered, 2);
    assert_eq!(report.dropped_capacity, 1);

    let pending = recovery_store
        .load_pending("w1", "node-a")
        .expect("load pending");
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].alert.detected_at_ms, 2000);
    assert_eq!(pending[1].alert.detected_at_ms, 2001);
}

#[test]
fn emit_revocation_reconcile_alerts_with_dead_letter_archives_capacity_eviction() {
    let client = sample_client();
    let sink = FailOnceAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let dead_letter_store = InMemoryMembershipRevocationAlertDeadLetterStore::new();
    let policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 1,
        max_retry_attempts: 3,
        retry_backoff_ms: 100,
    };

    let report = client
        .emit_revocation_reconcile_alerts_with_recovery_and_ack_retry_with_dead_letter(
            "w1",
            "node-a",
            2000,
            &sink,
            &recovery_store,
            vec![
                sample_alert("w1", "node-a", 2000),
                sample_alert("w1", "node-a", 2001),
                sample_alert("w1", "node-a", 2002),
            ],
            &policy,
            &dead_letter_store,
        )
        .expect("emit with dead-letter capacity");

    assert_eq!(report.buffered, 1);
    assert_eq!(report.dropped_capacity, 2);
    assert_eq!(report.delivery_metrics.attempted, 1);
    assert_eq!(report.delivery_metrics.failed, 1);
    assert_eq!(report.delivery_metrics.dead_lettered, 2);

    let dead_letters = dead_letter_store
        .list("w1", "node-a")
        .expect("list dead letters");
    assert_eq!(dead_letters.len(), 2);
    assert!(dead_letters.iter().all(|record| {
        record.reason == MembershipRevocationAlertDeadLetterReason::CapacityEvicted
    }));
}

#[test]
fn run_revocation_reconcile_coordinated_with_recovery_replays_pending_alerts() {
    let client = sample_client();
    let subscription = client.subscribe("w1").expect("subscribe");

    let mut local_keyring = sample_keyring();
    local_keyring
        .add_hmac_sha256_key("k2", "membership-secret-v2")
        .expect("add local k2");

    let mut remote_keyring = MembershipDirectorySignerKeyring::new();
    remote_keyring
        .add_hmac_sha256_key("k2", "membership-secret-v2")
        .expect("add remote k2");
    assert!(remote_keyring.revoke_key("k2").expect("revoke remote k2"));

    client
        .publish_revocation_checkpoint("w1", "node-a", 1300, &remote_keyring)
        .expect("publish remote checkpoint");

    let reconcile_policy = MembershipRevocationReconcilePolicy {
        trusted_nodes: vec!["node-a".to_string()],
        auto_revoke_missing_keys: false,
    };
    let schedule_policy = MembershipRevocationReconcileSchedulePolicy {
        checkpoint_interval_ms: 1000,
        reconcile_interval_ms: 300,
    };
    let alert_policy = MembershipRevocationAlertPolicy {
        warn_diverged_threshold: 1,
        critical_rejected_threshold: 1,
    };

    let schedule_store = InMemoryMembershipRevocationScheduleStateStore::new();
    schedule_store
        .save(
            "w1",
            "node-b",
            &MembershipRevocationReconcileScheduleState {
                last_checkpoint_at_ms: Some(1300),
                last_reconcile_at_ms: Some(1000),
            },
        )
        .expect("seed schedule state");

    let alert_sink = FailOnceAlertSink::new();
    let recovery_store = InMemoryMembershipRevocationAlertRecoveryStore::new();
    let coordinator_store: Arc<dyn MembershipRevocationCoordinatorStateStore + Send + Sync> =
        Arc::new(InMemoryMembershipRevocationCoordinatorStateStore::new());
    let coordinator = StoreBackedMembershipRevocationScheduleCoordinator::new(coordinator_store);

    let first = client
        .run_revocation_reconcile_coordinated_with_recovery(
            "w1",
            "node-b",
            1305,
            &subscription,
            &mut local_keyring,
            &reconcile_policy,
            &schedule_policy,
            &alert_policy,
            None,
            None,
            &schedule_store,
            &alert_sink,
            &recovery_store,
            &coordinator,
            1000,
        )
        .expect("first coordinated recovery run");
    assert!(first.acquired);
    assert_eq!(first.recovered_alerts, 0);
    assert_eq!(first.emitted_alerts, 0);
    assert_eq!(first.buffered_alerts, 1);
    assert_eq!(first.deferred_alerts, 0);
    assert_eq!(first.dropped_alerts_capacity, 0);
    assert_eq!(first.dropped_alerts_retry_limit, 0);
    assert_eq!(first.delivery_metrics.attempted, 1);
    assert_eq!(first.delivery_metrics.failed, 1);

    let second = client
        .run_revocation_reconcile_coordinated_with_recovery(
            "w1",
            "node-b",
            1310,
            &subscription,
            &mut local_keyring,
            &reconcile_policy,
            &schedule_policy,
            &alert_policy,
            None,
            None,
            &schedule_store,
            &alert_sink,
            &recovery_store,
            &coordinator,
            1000,
        )
        .expect("second coordinated recovery run");

    assert!(second.acquired);
    assert_eq!(second.recovered_alerts, 1);
    assert_eq!(second.emitted_alerts, 0);
    assert_eq!(second.buffered_alerts, 0);
    assert_eq!(second.deferred_alerts, 0);
    assert_eq!(second.dropped_alerts_capacity, 0);
    assert_eq!(second.dropped_alerts_retry_limit, 0);
    assert_eq!(second.delivery_metrics.attempted, 1);
    assert_eq!(second.delivery_metrics.succeeded, 1);

    let pending = recovery_store
        .load_pending("w1", "node-b")
        .expect("load pending");
    assert!(pending.is_empty());
    assert_eq!(alert_sink.emitted().len(), 1);
}
