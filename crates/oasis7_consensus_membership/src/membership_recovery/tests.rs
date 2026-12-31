use super::*;
use crate::membership_reconciliation::MembershipRevocationAlertSeverity;

fn sample_pending_alert() -> MembershipRevocationPendingAlert {
    MembershipRevocationPendingAlert {
        alert: MembershipRevocationAnomalyAlert {
            world_id: "w1".to_string(),
            node_id: "node-a".to_string(),
            detected_at_ms: 1000,
            severity: MembershipRevocationAlertSeverity::Warn,
            code: "reconcile_diverged".to_string(),
            message: "membership revocation reconcile diverged".to_string(),
            drained: 1,
            diverged: 1,
            rejected: 0,
        },
        attempt: 1,
        next_retry_at_ms: 1000,
        last_error: None,
    }
}

#[test]
fn checked_usize_add_rejects_overflow() {
    let err = checked_usize_add(usize::MAX, 1, "test field").expect_err("overflow should fail");
    match err {
        WorldError::DistributedValidationFailed { reason } => {
            assert!(reason.contains("test field overflow"), "{reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn archive_dead_letter_rejects_dead_lettered_overflow_without_mutation() {
    let store = InMemoryMembershipRevocationAlertDeadLetterStore::new();
    let mut metrics = MembershipRevocationAlertDeliveryMetrics {
        dead_lettered: usize::MAX,
        ..Default::default()
    };

    let err = archive_dead_letter(
        &store,
        "w1",
        "node-a",
        1000,
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded,
        sample_pending_alert(),
        &mut metrics,
    )
    .expect_err("dead-letter metric overflow should fail");
    match err {
        WorldError::DistributedValidationFailed { reason } => {
            assert!(reason.contains("dead_lettered"), "{reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    assert_eq!(metrics.dead_lettered, usize::MAX);
    let dead_letters = store
        .list("w1", "node-a")
        .expect("list dead letters after overflow");
    assert!(dead_letters.is_empty());
}
