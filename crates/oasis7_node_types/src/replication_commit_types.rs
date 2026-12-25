//! Pure PoS engine tick outcome and replication commit payload views.

use crate::{NodeCommittedActionBatch, NodeConsensusSnapshot};
pub use oasis7_node_replication::replication_commit_payload::{
    ReplicationCommitPayload, ReplicationCommitPayloadView, parse_replication_commit_payload,
    parse_replication_commit_payload_view,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeEngineTickResult {
    pub consensus_snapshot: NodeConsensusSnapshot,
    pub committed_action_batch: Option<NodeCommittedActionBatch>,
}
