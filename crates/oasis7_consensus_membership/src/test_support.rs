use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::distributed_net::{DistributedNetwork, InMemoryNetwork};
use crate::{
    MembershipRevocationAlertDeadLetterReason, MembershipRevocationAlertDeadLetterRecord,
    MembershipRevocationAlertSeverity, MembershipRevocationAnomalyAlert,
    MembershipRevocationPendingAlert, MembershipSyncClient,
};

pub(crate) fn sample_client() -> MembershipSyncClient {
    let network: Arc<dyn DistributedNetwork + Send + Sync> = Arc::new(InMemoryNetwork::new());
    MembershipSyncClient::new(network)
}

pub(crate) fn temp_membership_dir(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    std::env::temp_dir().join(format!("oasis7-consensus-{prefix}-{nanos}"))
}

pub(crate) fn sample_dead_letter(
    world_id: &str,
    node_id: &str,
    detected_at_ms: i64,
    attempt: usize,
    reason: MembershipRevocationAlertDeadLetterReason,
) -> MembershipRevocationAlertDeadLetterRecord {
    MembershipRevocationAlertDeadLetterRecord {
        world_id: world_id.to_string(),
        node_id: node_id.to_string(),
        dropped_at_ms: detected_at_ms,
        reason,
        pending_alert: MembershipRevocationPendingAlert {
            alert: MembershipRevocationAnomalyAlert {
                world_id: world_id.to_string(),
                node_id: node_id.to_string(),
                detected_at_ms,
                severity: MembershipRevocationAlertSeverity::Warn,
                code: "reconcile_diverged".to_string(),
                message: "membership revocation reconcile diverged".to_string(),
                drained: 1,
                diverged: 1,
                rejected: 0,
            },
            attempt,
            next_retry_at_ms: detected_at_ms,
            last_error: None,
        },
    }
}

pub(crate) struct DeadLetterReplayTestHarness {
    pub(crate) client: MembershipSyncClient,
    pub(crate) replay_state_store: crate::InMemoryMembershipRevocationDeadLetterReplayStateStore,
    pub(crate) replay_policy_store: crate::InMemoryMembershipRevocationDeadLetterReplayPolicyStore,
    pub(crate) replay_policy_audit_store:
        crate::InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore,
    pub(crate) rollback_alert_state_store:
        crate::InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    pub(crate) rollback_governance_state_store:
        crate::InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    pub(crate) rollback_governance_audit_store:
        crate::InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    pub(crate) recovery_store: crate::InMemoryMembershipRevocationAlertRecoveryStore,
    pub(crate) dead_letter_store: crate::InMemoryMembershipRevocationAlertDeadLetterStore,
    pub(crate) coordinator: crate::InMemoryMembershipRevocationScheduleCoordinator,
    pub(crate) alert_sink: crate::InMemoryMembershipRevocationAlertSink,
}

impl DeadLetterReplayTestHarness {
    pub(crate) fn new() -> Self {
        Self {
            client: sample_client(),
            replay_state_store: crate::InMemoryMembershipRevocationDeadLetterReplayStateStore::new(
            ),
            replay_policy_store:
                crate::InMemoryMembershipRevocationDeadLetterReplayPolicyStore::new(),
            replay_policy_audit_store:
                crate::InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore::new(),
            rollback_alert_state_store:
                crate::InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore::new(),
            rollback_governance_state_store:
                crate::InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore::new(
                ),
            rollback_governance_audit_store:
                crate::InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore::new(
                ),
            recovery_store: crate::InMemoryMembershipRevocationAlertRecoveryStore::new(),
            dead_letter_store: crate::InMemoryMembershipRevocationAlertDeadLetterStore::new(),
            coordinator: crate::InMemoryMembershipRevocationScheduleCoordinator::new(),
            alert_sink: crate::InMemoryMembershipRevocationAlertSink::new(),
        }
    }

    pub(crate) fn seed_replay_state(
        &self,
        node_id: &str,
        last_replay_at_ms: Option<i64>,
        prefer_capacity_evicted: bool,
    ) {
        use crate::MembershipRevocationDeadLetterReplayStateStore as _;
        self.replay_state_store
            .save_state(
                "w1",
                node_id,
                &crate::MembershipRevocationDeadLetterReplayScheduleState {
                    last_replay_at_ms,
                    prefer_capacity_evicted,
                },
            )
            .expect("seed replay state");
    }

    pub(crate) fn append_dead_letters(
        &self,
        node_id: &str,
        start_ms: i64,
        count: i64,
        attempt: usize,
        reason: MembershipRevocationAlertDeadLetterReason,
    ) {
        use crate::MembershipRevocationAlertDeadLetterStore as _;
        for offset in 0..count {
            self.dead_letter_store
                .append(&sample_dead_letter(
                    "w1",
                    node_id,
                    start_ms + offset,
                    attempt,
                    reason,
                ))
                .expect("append dead letter");
        }
    }

    pub(crate) fn append_metrics(
        &self,
        node_id: &str,
        recorded_at_ms: i64,
        metrics: crate::MembershipRevocationAlertDeliveryMetrics,
    ) {
        use crate::MembershipRevocationAlertDeadLetterStore as _;
        self.dead_letter_store
            .append_delivery_metrics("w1", node_id, recorded_at_ms, &metrics)
            .expect("append delivery metrics");
    }
}

pub(crate) fn new_store_backed_coordinator() -> (
    Arc<dyn crate::MembershipRevocationCoordinatorStateStore + Send + Sync>,
    crate::StoreBackedMembershipRevocationScheduleCoordinator,
) {
    let store: Arc<dyn crate::MembershipRevocationCoordinatorStateStore + Send + Sync> =
        Arc::new(crate::InMemoryMembershipRevocationCoordinatorStateStore::new());
    let coordinator =
        crate::StoreBackedMembershipRevocationScheduleCoordinator::new(Arc::clone(&store));
    (store, coordinator)
}
