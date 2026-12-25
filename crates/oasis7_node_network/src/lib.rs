//! Bottom-closed L2 P2P replication network bridge, libp2p transport adapters, typed network error
//! classification, feedback/replica maintenance runtime helpers, and BFT v3 peer transport & private exchange.

pub use oasis7_consensus::node_consensus_action::NodeConsensusAction;
pub use oasis7_node_replication::consensus_support::compute_consensus_action_root;
pub use oasis7_node_replication::error::NodeError;
pub use oasis7_node_replication::execution_hook::{
    NodeBftExecutionContextV3, NodeBftPrivateCandidatePackageV3, NodeBftPrivateCandidateV3,
    NodeExecutionCheckpointDescriptor, NodeExecutionHook,
};
pub use oasis7_node_replication::types::{
    NodeCommittedActionBatch, NodeConfig, NodeFeedbackP2pConfig, NodeNetworkPolicy,
    NodeReplicaMaintenanceConfig, NodeReplicationGapSyncRouteSnapshot, NodeRole,
};
pub use oasis7_node_replication::{gossip_udp, node_runtime_batch_retention, replication};

pub mod feedback_runtime;
#[cfg(feature = "libp2p")]
pub mod libp2p_network_exports;
#[cfg(feature = "libp2p")]
pub use libp2p_network_exports::*;
#[cfg(all(feature = "libp2p", not(target_arch = "wasm32")))]
pub mod libp2p_replication_network;
#[cfg(all(feature = "libp2p", target_arch = "wasm32"))]
pub mod libp2p_replication_network_wasm;
pub mod network_bridge;
pub mod network_bridge_gap_sync_budget;
pub mod network_bridge_gap_sync_observability;
pub mod network_error_classification;
pub mod network_error_legacy;
pub use oasis7_node_types::node_bft_v3_completions;
pub mod node_bft_v3_peer_transport;
pub mod node_bft_v3_private_exchange;
pub use oasis7_node_types::node_bft_v3_successor_rotation;
pub mod replica_maintenance_support;
