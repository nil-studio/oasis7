use std::collections::BTreeMap;

pub use oasis7_consensus::node_consensus_action::NodeConsensusAction;
use oasis7_consensus::node_consensus_action::{
    compute_consensus_action_root as core_compute_consensus_action_root,
    drain_ordered_consensus_actions as core_drain_ordered_consensus_actions,
    validate_consensus_action_root as core_validate_consensus_action_root,
};
use oasis7_consensus::node_consensus_error::NodeConsensusError;
use oasis7_consensus::node_consensus_signature::{
    NodeConsensusMessageSigner, sign_attestation_message as core_sign_attestation_message,
    sign_commit_message as core_sign_commit_message,
    sign_proposal_message as core_sign_proposal_message,
    verify_attestation_message_signature as core_verify_attestation_message_signature,
    verify_commit_message_signature as core_verify_commit_message_signature,
    verify_proposal_message_signature as core_verify_proposal_message_signature,
};
use oasis7_consensus::node_pos::{
    NodePosDecision, NodePosError, NodePosPendingProposal, NodePosStatusAdapter,
};
use oasis7_proto::distributed::DistributedErrorCode;
use oasis7_proto::world_error::WorldError as ProtoWorldError;

pub mod consensus_support;
pub mod error;
pub mod execution_hook;
pub mod gossip_udp;
pub mod node_bft_v2_transport;
pub mod node_bft_wal;
pub mod node_runtime_batch_retention;
pub mod pos_validation;
pub mod provider_publication_queue;
pub mod replication;
pub mod replication_checkpoint_lineage;
pub mod replication_commit_payload;
pub mod replication_fetch_handler_support;
pub mod types;
pub mod types_action_budgets;
pub mod types_consensus;

pub use consensus_support::{compute_consensus_action_root, matches_bft_action_encoding};
pub use error::{NodeConsensusProgressObserverError, NodeError};
pub use execution_hook::*;
pub use gossip_udp::{
    GossipAttestationMessage, GossipCommitMessage, GossipEndpoint, GossipMessage,
    GossipProposalMessage, GossipTrafficDirectionMetricsSnapshot, GossipTrafficLaneMetricsSnapshot,
    GossipTrafficMetricsSnapshot,
};
pub use replication::{
    FetchBlobRequest, FetchBlobResponse, FetchCommitRequest, FetchCommitResponse, FetchHeadRequest,
    FetchHeadResponse, NodeReplicationConfig, REPLICATION_FETCH_BLOB_PROTOCOL,
    REPLICATION_FETCH_COMMIT_PROTOCOL, REPLICATION_GET_HEAD_PROTOCOL, ReplicationHeadSummary,
    ReplicationRuntime, load_commit_message_from_root, load_latest_commit_message_from_root,
};
pub use types::{
    NodeAutoNatStatus, NodeCommittedActionBatch, NodeConfig, NodeConsensusMode,
    NodeConsensusSnapshot, NodeFeedbackP2pConfig, NodeFinalityLatencySnapshot, NodeGossipConfig,
    NodeHolePunchViability, NodeMainTokenControllerBindingConfig,
    NodeMainTokenControllerSignerPolicy, NodeNetworkPolicy, NodePeerCommittedHead,
    NodePendingConsensusActionsSnapshot, NodePendingProposalSnapshot, NodePosConfig,
    NodePublicPortReachability, NodeReachabilityAutoDetection, NodeReplicaMaintenanceConfig,
    NodeReplicationGapSyncRouteSnapshot, NodeRole, NodeSnapshot, NodeUserMode,
    NodeUserModeRecommendation, PosConsensusStatus, PosValidator,
};
pub use types_consensus::{
    NodeConsensusMisbehaviorEvidenceSnapshot, NodeConsensusSlashingIntentSnapshot,
    NodeConsensusSlashingReceiptSnapshot, NodeValidatorStakeProofSnapshot,
    NodeValidatorStakeProofStepSnapshot,
};

pub type PendingProposal = NodePosPendingProposal<NodeConsensusAction, PosConsensusStatus>;
pub type PosDecision = NodePosDecision<NodeConsensusAction, PosConsensusStatus>;

impl NodePosStatusAdapter for PosConsensusStatus {
    fn pending() -> Self {
        PosConsensusStatus::Pending
    }

    fn committed() -> Self {
        PosConsensusStatus::Committed
    }

    fn rejected() -> Self {
        PosConsensusStatus::Rejected
    }
}

pub const REPLICATION_GAP_SYNC_MAX_HEIGHTS_PER_POLL: u64 = 64;

pub fn slice_fetch_blob_response(
    blob: &[u8],
    offset_bytes: u64,
    max_bytes: Option<u64>,
    default_limit: u64,
) -> Result<(Vec<u8>, u64, Option<u64>), ProtoWorldError> {
    let total_size_bytes = u64::try_from(blob.len())
        .map_err(|_| network_bad_request("blob size exceeds u64 range"))?;
    if offset_bytes > total_size_bytes {
        return Err(network_bad_request(format!(
            "fetch-blob offset_bytes={} exceeds total_size_bytes={total_size_bytes}",
            offset_bytes
        )));
    }
    let effective_limit = match max_bytes {
        Some(0) => {
            return Err(network_bad_request(
                "fetch-blob max_bytes must be greater than zero",
            ));
        }
        Some(requested) => requested.min(default_limit),
        None => default_limit,
    };
    let start = usize::try_from(offset_bytes)
        .map_err(|_| network_bad_request("fetch-blob offset_bytes exceeds usize"))?;
    let max_chunk_len = usize::try_from(effective_limit).unwrap_or(usize::MAX);
    let remaining = blob.len().saturating_sub(start);
    let chunk_len = remaining.min(max_chunk_len);
    let end = start.saturating_add(chunk_len);
    let next_offset_bytes = if end < blob.len() {
        Some(
            u64::try_from(end)
                .map_err(|_| network_bad_request("fetch-blob next_offset_bytes exceeds u64"))?,
        )
    } else {
        None
    };
    Ok((
        blob[start..end].to_vec(),
        total_size_bytes,
        next_offset_bytes,
    ))
}

pub fn network_bad_request(message: impl Into<String>) -> ProtoWorldError {
    ProtoWorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrBadRequest,
        message: message.into(),
        retryable: false,
    }
}

pub fn network_internal_error(err: NodeError) -> ProtoWorldError {
    ProtoWorldError::NetworkRequestFailed {
        code: DistributedErrorCode::ErrNotAvailable,
        message: err.to_string(),
        retryable: true,
    }
}
