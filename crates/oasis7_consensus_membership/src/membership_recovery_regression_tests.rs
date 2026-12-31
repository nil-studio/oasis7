use super::core_tests::*;
use crate::test_support::new_store_backed_coordinator;

struct ReconcileAckRetryFixture {
    client: crate::MembershipSyncClient,
    subscription: crate::MembershipSyncSubscription,
    local_keyring: MembershipDirectorySignerKeyring,
    reconcile_policy: MembershipRevocationReconcilePolicy,
    schedule_policy: MembershipRevocationReconcileSchedulePolicy,
    alert_policy: MembershipRevocationAlertPolicy,
    schedule_store: InMemoryMembershipRevocationScheduleStateStore,
    recovery_store: InMemoryMembershipRevocationAlertRecoveryStore,
    dead_letter_store: InMemoryMembershipRevocationAlertDeadLetterStore,
    coordinator: StoreBackedMembershipRevocationScheduleCoordinator,
}

impl ReconcileAckRetryFixture {
    fn new() -> Self {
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
        let (_, coordinator) = new_store_backed_coordinator();
        Self {
            client,
            subscription,
            local_keyring,
            reconcile_policy: MembershipRevocationReconcilePolicy {
                trusted_nodes: vec!["node-a".to_string()],
                auto_revoke_missing_keys: false,
            },
            schedule_policy: MembershipRevocationReconcileSchedulePolicy {
                checkpoint_interval_ms: 1000,
                reconcile_interval_ms: 300,
            },
            alert_policy: MembershipRevocationAlertPolicy {
                warn_diverged_threshold: 1,
                critical_rejected_threshold: 1,
            },
            schedule_store,
            recovery_store: InMemoryMembershipRevocationAlertRecoveryStore::new(),
            dead_letter_store: InMemoryMembershipRevocationAlertDeadLetterStore::new(),
            coordinator,
        }
    }
}

#[test]
fn run_revocation_reconcile_coordinated_with_ack_retry_handles_defer_and_drop() {
    let mut f = ReconcileAckRetryFixture::new();
    let alert_sink = AlwaysFailAlertSink::new();
    let retry_policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 4,
        max_retry_attempts: 2,
        retry_backoff_ms: 100,
    };

    for (now_ms, expected_buffered, expected_deferred, expected_dropped) in
        [(1305, 1, 0, 0), (1310, 1, 1, 0), (1405, 0, 0, 1)]
    {
        let report = f
            .client
            .run_revocation_reconcile_coordinated_with_recovery_and_ack_retry(
                "w1",
                "node-b",
                now_ms,
                &f.subscription,
                &mut f.local_keyring,
                &f.reconcile_policy,
                &f.schedule_policy,
                &f.alert_policy,
                None,
                None,
                &f.schedule_store,
                &alert_sink,
                &f.recovery_store,
                &retry_policy,
                &f.coordinator,
                1000,
            )
            .expect("run coordinated reconcile with ack retry");
        assert!(report.acquired);
        assert_eq!(report.buffered_alerts, expected_buffered);
        assert_eq!(report.deferred_alerts, expected_deferred);
        assert_eq!(report.dropped_alerts_retry_limit, expected_dropped);
    }
    assert!(
        f.recovery_store
            .load_pending("w1", "node-b")
            .expect("load pending")
            .is_empty()
    );
}

#[test]
fn run_revocation_reconcile_coordinated_with_dead_letter_archives_retry_drop() {
    let mut f = ReconcileAckRetryFixture::new();
    let alert_sink = AlwaysFailAlertSink::new();
    let retry_policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 1,
        retry_backoff_ms: 0,
    };
    let report = f
        .client
        .run_revocation_reconcile_coordinated_with_recovery_and_ack_retry_with_dead_letter(
            "w1",
            "node-b",
            1305,
            &f.subscription,
            &mut f.local_keyring,
            &f.reconcile_policy,
            &f.schedule_policy,
            &f.alert_policy,
            None,
            None,
            &f.schedule_store,
            &alert_sink,
            &f.recovery_store,
            &retry_policy,
            &f.dead_letter_store,
            &f.coordinator,
            1000,
        )
        .expect("run with dead letter");
    assert!(report.acquired);
    assert_eq!(report.buffered_alerts, 0);
    assert_eq!(report.dropped_alerts_retry_limit, 1);
    assert_eq!(report.delivery_metrics.attempted, 1);
    assert_eq!(report.delivery_metrics.failed, 1);
    assert_eq!(report.delivery_metrics.dead_lettered, 1);
    assert!(
        f.recovery_store
            .load_pending("w1", "node-b")
            .expect("load pending")
            .is_empty()
    );
    let dead_letters = f
        .dead_letter_store
        .list("w1", "node-b")
        .expect("list dead letters");
    assert_eq!(dead_letters.len(), 1);
    assert_eq!(
        dead_letters[0].reason,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded
    );
}

#[test]
fn run_revocation_reconcile_with_metrics_export_appends_metric_line() {
    let mut f = ReconcileAckRetryFixture::new();
    let alert_sink = FailOnceAlertSink::new();
    let retry_policy = MembershipRevocationAlertAckRetryPolicy {
        max_pending_alerts: 8,
        max_retry_attempts: 2,
        retry_backoff_ms: 100,
    };
    let report = f
        .client
        .run_revocation_reconcile_coordinated_with_recovery_and_ack_retry_with_dead_letter_and_metrics_export(
            "w1",
            "node-b",
            1305,
            &f.subscription,
            &mut f.local_keyring,
            &f.reconcile_policy,
            &f.schedule_policy,
            &f.alert_policy,
            None,
            None,
            &f.schedule_store,
            &alert_sink,
            &f.recovery_store,
            &retry_policy,
            &f.dead_letter_store,
            &f.coordinator,
            1000,
        )
        .expect("run with metrics export");
    assert!(report.acquired);
    let metrics_lines = f
        .dead_letter_store
        .list_delivery_metrics("w1", "node-b")
        .expect("list exported metrics");
    assert_eq!(metrics_lines.len(), 1);
    assert_eq!(metrics_lines[0].0, 1305);
    assert_eq!(metrics_lines[0].1, report.delivery_metrics);
}
