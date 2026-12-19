//! Consensus-focused facade for distributed runtime capabilities.

pub mod authority_commit_verifier;
pub mod formal_bft_payload_v3;
mod mempool;
pub mod node_consensus_action;
pub mod node_consensus_error;
pub mod node_consensus_message;
pub mod node_consensus_signature;
#[path = "node_pos.rs"]
mod node_pos_core;
pub mod normal_tick_input;
mod pos;
pub mod private_actions_budget_v3;
pub mod replicated_execution_input;
mod sequencer_mainloop;
pub mod tendermint_v3;

use oasis7_consensus_tendermint::vote_tally;
pub use oasis7_consensus_tendermint::{tendermint_v1, tendermint_v2};

use oasis7_consensus_membership::{ed25519_signer_policy, lease, signature};

pub use oasis7_consensus_membership::{
    CONSENSUS_SNAPSHOT_VERSION, ConsensusConfig, ConsensusDecision, ConsensusMembershipChange,
    ConsensusMembershipChangeRequest, ConsensusMembershipChangeResult, ConsensusStatus,
    ConsensusVote, Ed25519SignatureSigner, FileMembershipAuditStore,
    FileMembershipRevocationAlertDeadLetterStore, FileMembershipRevocationAlertRecoveryStore,
    FileMembershipRevocationAlertSink, FileMembershipRevocationCoordinatorStateStore,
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
    FileMembershipRevocationDeadLetterReplayStateStore, FileMembershipRevocationScheduleStateStore,
    HeadConsensusRecord, HmacSha256Signer, InMemoryMembershipAuditStore,
    InMemoryMembershipRevocationAlertDeadLetterStore,
    InMemoryMembershipRevocationAlertRecoveryStore, InMemoryMembershipRevocationAlertSink,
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
    InMemoryMembershipRevocationScheduleCoordinator,
    InMemoryMembershipRevocationScheduleStateStore, LeaseDecision, LeaseManager, LeaseState,
    MembershipAuditStore, MembershipDirectoryAnnounce, MembershipDirectorySigner,
    MembershipDirectorySignerKeyring, MembershipKeyRevocationAnnounce,
    MembershipRestoreAuditReport, MembershipRevocationAlertAckRetryPolicy,
    MembershipRevocationAlertDeadLetterReason, MembershipRevocationAlertDeadLetterRecord,
    MembershipRevocationAlertDeadLetterStore, MembershipRevocationAlertDedupPolicy,
    MembershipRevocationAlertDedupState, MembershipRevocationAlertDeliveryMetrics,
    MembershipRevocationAlertPolicy, MembershipRevocationAlertRecoveryReport,
    MembershipRevocationAlertRecoveryStore, MembershipRevocationAlertSeverity,
    MembershipRevocationAlertSink, MembershipRevocationAnomalyAlert,
    MembershipRevocationCheckpointAnnounce, MembershipRevocationCoordinatedRecoveryRunReport,
    MembershipRevocationCoordinatedRunReport, MembershipRevocationCoordinatorLeaseState,
    MembershipRevocationCoordinatorStateStore, MembershipRevocationDeadLetterReplayPolicy,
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
    MembershipRevocationPendingAlert, MembershipRevocationReconcilePolicy,
    MembershipRevocationReconcileReport, MembershipRevocationReconcileSchedulePolicy,
    MembershipRevocationReconcileScheduleState, MembershipRevocationScheduleCoordinator,
    MembershipRevocationScheduleStateStore, MembershipRevocationScheduledRunReport,
    MembershipRevocationSyncPolicy, MembershipRevocationSyncReport, MembershipSnapshotAuditOutcome,
    MembershipSnapshotAuditRecord, MembershipSnapshotRestorePolicy, MembershipSyncClient,
    MembershipSyncReport, MembershipSyncSubscription, NoopMembershipRevocationAlertDeadLetterStore,
    QuorumConsensus, ScopedLeaseManager, StoreBackedMembershipRevocationScheduleCoordinator,
    distributed, distributed_consensus, distributed_dht, distributed_lease, distributed_net,
    ensure_lease_holder_validator, error, propose_world_head_with_quorum, util,
    vote_world_head_with_quorum,
};

pub mod distributed_pos_consensus {
    pub use super::pos::{
        POS_CONSENSUS_SNAPSHOT_VERSION, PosAttestation, PosConsensus, PosConsensusConfig,
        PosConsensusDecision, PosConsensusStatus, PosHeadRecord, PosValidator,
        attest_world_head_with_pos, decide_pos_status, propose_world_head_with_pos,
    };
}

pub mod node_pos {
    pub use super::node_pos_core::*;
}

pub use authority_commit_verifier::{
    AuthorityCommitProof, AuthorityCommitReject, AuthorityCommitVerifier,
    BftV3AuthorityCommitVerifier, CommitCandidateRef, CompositeAuthorityCommitVerifier,
    ControlledAuthorityCommitVerifier, TrustedCommitAnchor, VerifiedAuthorityCommit,
};
pub use mempool::{ActionBatchRules, ActionMempool, ActionMempoolConfig};
pub use pos::{
    POS_CONSENSUS_SNAPSHOT_VERSION, PosAttestation, PosConsensus, PosConsensusConfig,
    PosConsensusDecision, PosConsensusStatus, PosHeadRecord, PosValidator,
    attest_world_head_with_pos, decide_pos_status, propose_world_head_with_pos,
};
pub use sequencer_mainloop::{
    SequencerMainloop, SequencerMainloopConfig, SequencerTickReport, SequencerTickState,
};

#[cfg(test)]
mod authority_commit_verifier_tests;
