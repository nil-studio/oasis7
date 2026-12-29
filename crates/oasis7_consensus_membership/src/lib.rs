//! Distributed membership directory, revocation reconciliation, dead-letter recovery, quorum, and lease primitives.

mod dht;
pub mod ed25519_signer_policy;
pub mod lease;
mod membership;
mod membership_logic;
mod membership_reconciliation;
mod membership_recovery;
mod network;
mod quorum;
pub mod signature;
mod tiered_file_log;

pub mod distributed {
    pub use oasis7_proto::distributed::*;
}

pub mod distributed_dht {
    pub use super::dht::{DistributedDht, InMemoryDht, MembershipDirectorySnapshot};
}

pub mod distributed_net {
    pub use super::network::{DistributedNetwork, InMemoryNetwork, NetworkSubscription};
}

pub mod distributed_consensus {
    pub use super::quorum::{
        ConsensusMembershipChange, ConsensusMembershipChangeRequest,
        ConsensusMembershipChangeResult, QuorumConsensus,
    };
}

pub mod distributed_lease {
    pub use super::lease::*;
}

pub mod error {
    pub use oasis7_proto::world_error::WorldError;
}

pub mod util {
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use std::fs;
    use std::path::Path;

    use super::error::WorldError;

    pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), WorldError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        oasis7_cas::write_bytes_atomic(path, bytes)
    }

    pub fn write_json_to_path<T: Serialize>(value: &T, path: &Path) -> Result<(), WorldError> {
        let bytes = serde_json::to_vec_pretty(value)?;
        write_bytes_atomic(path, &bytes)
    }

    pub fn read_json_from_path<T: DeserializeOwned>(path: &Path) -> Result<T, WorldError> {
        let bytes = fs::read(path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(crate) fn read_json_or_default<T: DeserializeOwned + Default>(
        path: &Path,
    ) -> Result<T, WorldError> {
        if !path.exists() {
            return Ok(T::default());
        }
        read_json_from_path(path)
    }

    pub(crate) fn write_compact_json_to_path<T: Serialize>(
        value: &T,
        path: &Path,
    ) -> Result<(), WorldError> {
        let bytes = serde_json::to_vec(value)?;
        write_bytes_atomic(path, &bytes)
    }

    pub(crate) fn load_scoped_state<T: Clone + Default>(
        states: &std::sync::Mutex<std::collections::BTreeMap<(String, String), T>>,
        key: (String, String),
        poison_msg: &'static str,
    ) -> Result<T, WorldError> {
        let guard = states
            .lock()
            .map_err(|_| WorldError::Io(poison_msg.into()))?;
        Ok(guard.get(&key).cloned().unwrap_or_default())
    }

    pub(crate) fn save_scoped_state<T: Clone>(
        states: &std::sync::Mutex<std::collections::BTreeMap<(String, String), T>>,
        key: (String, String),
        state: &T,
        poison_msg: &'static str,
    ) -> Result<(), WorldError> {
        let mut guard = states
            .lock()
            .map_err(|_| WorldError::Io(poison_msg.into()))?;
        guard.insert(key, state.clone());
        Ok(())
    }

    pub(crate) fn append_scoped_record<T: Clone>(
        records: &std::sync::Mutex<std::collections::BTreeMap<(String, String), Vec<T>>>,
        key: (String, String),
        record: &T,
        poison_msg: &'static str,
    ) -> Result<(), WorldError> {
        let mut guard = records
            .lock()
            .map_err(|_| WorldError::Io(poison_msg.into()))?;
        guard.entry(key).or_default().push(record.clone());
        Ok(())
    }

    pub(crate) fn list_scoped_records<T: Clone>(
        records: &std::sync::Mutex<std::collections::BTreeMap<(String, String), Vec<T>>>,
        key: (String, String),
        poison_msg: &'static str,
    ) -> Result<Vec<T>, WorldError> {
        let guard = records
            .lock()
            .map_err(|_| WorldError::Io(poison_msg.into()))?;
        Ok(guard.get(&key).cloned().unwrap_or_default())
    }

    pub fn to_canonical_cbor<T: Serialize>(value: &T) -> Result<Vec<u8>, WorldError> {
        let mut buf = Vec::with_capacity(256);
        let canonical_value = serde_cbor::value::to_value(value)?;
        let mut serializer = serde_cbor::ser::Serializer::new(&mut buf);
        serializer.self_describe()?;
        canonical_value.serialize(&mut serializer)?;
        Ok(buf)
    }

    pub fn blake3_hex(bytes: &[u8]) -> String {
        blake3::hash(bytes).to_hex().to_string()
    }
}

pub use lease::{LeaseDecision, LeaseManager, LeaseState, ScopedLeaseManager};
pub use membership::{
    FileMembershipAuditStore, InMemoryMembershipAuditStore, MembershipAuditStore,
    MembershipDirectoryAnnounce, MembershipDirectorySigner, MembershipDirectorySignerKeyring,
    MembershipKeyRevocationAnnounce, MembershipRestoreAuditReport, MembershipRevocationSyncPolicy,
    MembershipRevocationSyncReport, MembershipSnapshotAuditOutcome, MembershipSnapshotAuditRecord,
    MembershipSnapshotRestorePolicy, MembershipSyncClient, MembershipSyncReport,
    MembershipSyncSubscription,
};
pub use membership_reconciliation::{
    FileMembershipRevocationAlertSink, FileMembershipRevocationScheduleStateStore,
    InMemoryMembershipRevocationAlertSink, InMemoryMembershipRevocationScheduleCoordinator,
    InMemoryMembershipRevocationScheduleStateStore, MembershipRevocationAlertDedupPolicy,
    MembershipRevocationAlertDedupState, MembershipRevocationAlertPolicy,
    MembershipRevocationAlertSeverity, MembershipRevocationAlertSink,
    MembershipRevocationAnomalyAlert, MembershipRevocationCheckpointAnnounce,
    MembershipRevocationCoordinatedRunReport, MembershipRevocationReconcilePolicy,
    MembershipRevocationReconcileReport, MembershipRevocationReconcileSchedulePolicy,
    MembershipRevocationReconcileScheduleState, MembershipRevocationScheduleCoordinator,
    MembershipRevocationScheduleStateStore, MembershipRevocationScheduledRunReport,
};
pub use membership_recovery::{
    FileMembershipRevocationAlertDeadLetterStore, FileMembershipRevocationAlertRecoveryStore,
    FileMembershipRevocationCoordinatorStateStore,
    FileMembershipRevocationDeadLetterReplayPolicyAuditStore,
    FileMembershipRevocationDeadLetterReplayPolicyStore,
    FileMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertStateStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleStateStore,
    FileMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    FileMembershipRevocationDeadLetterReplayStateStore,
    InMemoryMembershipRevocationAlertDeadLetterStore,
    InMemoryMembershipRevocationAlertRecoveryStore,
    InMemoryMembershipRevocationCoordinatorStateStore,
    InMemoryMembershipRevocationDeadLetterReplayPolicyAuditStore,
    InMemoryMembershipRevocationDeadLetterReplayPolicyStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertStateStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleStateStore,
    InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    InMemoryMembershipRevocationDeadLetterReplayStateStore,
    MembershipRevocationAlertAckRetryPolicy, MembershipRevocationAlertDeadLetterReason,
    MembershipRevocationAlertDeadLetterRecord, MembershipRevocationAlertDeadLetterStore,
    MembershipRevocationAlertDeliveryMetrics, MembershipRevocationAlertRecoveryReport,
    MembershipRevocationAlertRecoveryStore, MembershipRevocationCoordinatedRecoveryRunReport,
    MembershipRevocationCoordinatorLeaseState, MembershipRevocationCoordinatorStateStore,
    MembershipRevocationDeadLetterReplayPolicy,
    MembershipRevocationDeadLetterReplayPolicyAdoptionAuditDecision,
    MembershipRevocationDeadLetterReplayPolicyAdoptionAuditRecord,
    MembershipRevocationDeadLetterReplayPolicyAuditStore,
    MembershipRevocationDeadLetterReplayPolicyState,
    MembershipRevocationDeadLetterReplayPolicyStore,
    MembershipRevocationDeadLetterReplayRollbackAlertPolicy,
    MembershipRevocationDeadLetterReplayRollbackAlertState,
    MembershipRevocationDeadLetterReplayRollbackAlertStateStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceArchiveDrillScheduledRunReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceArchiveTieredOffloadDrillAlertEventBusRunReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceArchiveTieredOffloadDrillAlertRunReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditAggregateQueryPolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditAggregateQueryRecord,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditAggregateQueryReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditArchiveTier,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditPruneReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRecord,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionPolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditRetentionStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditTieredOffloadPolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceAuditTieredOffloadReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceLevel,
    MembershipRevocationDeadLetterReplayRollbackGovernancePolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertPolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertRunReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertState,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertStateStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillSchedulePolicy,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleState,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduleStateStore,
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillScheduledRunReport,
    MembershipRevocationDeadLetterReplayRollbackGovernanceState,
    MembershipRevocationDeadLetterReplayRollbackGovernanceStateStore,
    MembershipRevocationDeadLetterReplayRollbackGuard,
    MembershipRevocationDeadLetterReplayScheduleState,
    MembershipRevocationDeadLetterReplayStateStore, MembershipRevocationDeadLetterRetention,
    MembershipRevocationPendingAlert, NoopMembershipRevocationAlertDeadLetterStore,
    StoreBackedMembershipRevocationScheduleCoordinator,
};
pub use quorum::{
    CONSENSUS_SNAPSHOT_VERSION, ConsensusConfig, ConsensusDecision, ConsensusMembershipChange,
    ConsensusMembershipChangeRequest, ConsensusMembershipChangeResult, ConsensusStatus,
    ConsensusVote, HeadConsensusRecord, QuorumConsensus, ensure_lease_holder_validator,
    propose_world_head_with_quorum, vote_world_head_with_quorum,
};
pub use signature::{Ed25519SignatureSigner, HmacSha256Signer};

#[cfg(test)]
mod membership_dead_letter_replay_archive_tests;
#[cfg(test)]
mod membership_dead_letter_replay_audit_tests;
#[cfg(test)]
mod membership_dead_letter_replay_persistence_tests;
#[cfg(test)]
mod membership_dead_letter_replay_tests;
#[cfg(test)]
mod membership_reconciliation_tests;
#[cfg(test)]
mod membership_recovery_tests;
#[cfg(test)]
mod membership_restore_auth_tests;
#[cfg(test)]
mod membership_tests;

#[cfg(test)]
mod test_support;
