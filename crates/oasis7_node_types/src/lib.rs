//! Bottom-closed zero-feature L2 node domain types, BFT v1/v2/v3 status & successor rotation
//! machines, transport capacity checks, wire-3 membership install logic, and consensus action
//! payload authentication (#10940). Completely free of `libp2p`, `oasis7_net`,
//! `oasis7_node_network`, `NodeRuntime`, and `PosNodeEngine`.

use std::sync::{Arc, Condvar, Mutex};

pub(crate) use oasis7_node_replication::consensus_support::compute_consensus_action_root;
pub(crate) use oasis7_node_replication::error::NodeError;
pub(crate) use oasis7_node_replication::types::{
    NodeCommittedActionBatch, NodeMainTokenControllerBindingConfig,
    NodeMainTokenControllerSignerPolicy, NodeReplicationGapSyncRouteSnapshot,
};
pub(crate) use oasis7_node_replication::{
    error, execution_hook, gossip_udp, node_runtime_batch_retention, replication,
    replication_commit_payload,
};

pub use oasis7_consensus::node_consensus_action::NodeConsensusAction;
pub use oasis7_node_replication::gossip_udp::GossipTrafficMetricsSnapshot;
pub use oasis7_node_replication::replication::NodeReplicationConfig;
pub use oasis7_node_replication::types::{
    NodeConfig, NodeConsensusSnapshot, NodeNetworkPolicy, NodePosConfig, NodeRole, NodeSnapshot,
    PosConsensusStatus, PosValidator,
};
pub use oasis7_node_replication::types_consensus::NodeConsensusSlashingReceiptSnapshot;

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
