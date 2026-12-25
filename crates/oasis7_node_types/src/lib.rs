//! Bottom-closed zero-feature L2 node domain types, BFT v1/v2/v3 status & successor rotation
//! machines, transport capacity checks, wire-3 membership install logic, and consensus action
//! payload authentication (#10940). Completely free of `libp2p`, `oasis7_net`,
//! `oasis7_node_network`, `NodeRuntime`, and `PosNodeEngine`.

use std::sync::{Arc, Condvar, Mutex};

pub use oasis7_consensus::node_consensus_action::NodeConsensusAction;
pub use oasis7_node_replication::consensus_support::{
    compute_consensus_action_root, matches_bft_action_encoding,
};
pub use oasis7_node_replication::error::NodeError;
pub use oasis7_node_replication::execution_hook::NodeBftPrivateCandidatePackageV3;
pub use oasis7_node_replication::gossip_udp::{
    GossipTrafficDirectionMetricsSnapshot, GossipTrafficLaneMetricsSnapshot,
    GossipTrafficMetricsSnapshot,
};
pub use oasis7_node_replication::replication::NodeReplicationConfig;
pub use oasis7_node_replication::types::{
    NodeAutoNatStatus, NodeCommittedActionBatch, NodeConfig, NodeConsensusMode,
    NodeConsensusSnapshot, NodeFeedbackP2pConfig, NodeFinalityLatencySnapshot, NodeGossipConfig,
    NodeHolePunchViability, NodeMainTokenControllerBindingConfig,
    NodeMainTokenControllerSignerPolicy, NodeNetworkPolicy, NodePeerCommittedHead,
    NodePendingConsensusActionsSnapshot, NodePendingProposalSnapshot, NodePosConfig,
    NodePublicPortReachability, NodeReachabilityAutoDetection, NodeReplicaMaintenanceConfig,
    NodeReplicationGapSyncRouteSnapshot, NodeRole, NodeSnapshot, NodeUserMode,
    NodeUserModeRecommendation, PosConsensusStatus, PosValidator,
};
pub use oasis7_node_replication::types_consensus::{
    NodeConsensusMisbehaviorEvidenceSnapshot, NodeConsensusSlashingIntentSnapshot,
    NodeConsensusSlashingReceiptSnapshot, NodeValidatorStakeProofSnapshot,
    NodeValidatorStakeProofStepSnapshot,
};
pub use oasis7_node_replication::{
    NodeConsensusProgressObserverError, consensus_support, error, execution_hook, gossip_udp,
    node_bft_v2_transport, node_bft_wal, node_runtime_batch_retention, pos_validation,
    provider_publication_queue, replication, replication_checkpoint_lineage,
    replication_commit_payload, replication_fetch_handler_support, types, types_action_budgets,
    types_consensus,
};

#[derive(Clone)]
pub struct NodeCommittedActionBatchesHandle {
    state: Arc<(Mutex<Vec<NodeCommittedActionBatch>>, Condvar)>,
}

pub mod consensus_action_payload;
pub mod node_bft_exports;
pub mod node_bft_transport_capacity;
pub mod node_bft_types;
pub mod node_bft_v3_completions;
pub mod node_bft_v3_membership;
pub mod node_bft_v3_observation_validation;
pub mod node_bft_v3_successor_rotation;
pub mod node_engine_gap_sync_outcome;
pub mod node_engine_peer_types;
pub mod node_engine_transfer_filter;
mod node_runtime_committed_batches;
pub mod replication_commit_types;
pub mod runtime_util;

pub use node_bft_exports::*;
pub use node_bft_v3_observation_validation::{
    BftNodeObservedCutV1, BftNodeObservedIdentityPinsV1, validate_bft_node_observation_v1,
};
