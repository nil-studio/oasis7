use crate::{NodeConsensusAction, execution_hook::NodeExecutionCheckpointDescriptor};
use oasis7_proto::distributed_checkpoint_lineage::CheckpointLineageEnvelopeV1;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ReplicationCommitPayloadView {
    pub height: u64,
    pub block_hash: String,
    pub committed_at_ms: i64,
    #[serde(default)]
    pub execution_block_hash: Option<String>,
    #[serde(default)]
    pub execution_state_root: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReplicationCommitPayload {
    pub world_id: String,
    pub node_id: String,
    #[serde(default)]
    pub proposer_id: Option<String>,
    pub height: u64,
    pub slot: u64,
    pub epoch: u64,
    pub block_hash: String,
    pub action_root: String,
    pub actions: Vec<NodeConsensusAction>,
    pub committed_at_ms: i64,
    #[serde(default)]
    pub execution_block_hash: Option<String>,
    #[serde(default)]
    pub execution_state_root: Option<String>,
    #[serde(default)]
    pub execution_checkpoint: Option<NodeExecutionCheckpointDescriptor>,
    #[serde(default)]
    pub lineage_envelope: Option<CheckpointLineageEnvelopeV1>,
}

pub fn parse_replication_commit_payload_view(
    payload: &[u8],
) -> Option<ReplicationCommitPayloadView> {
    serde_json::from_slice::<ReplicationCommitPayloadView>(payload).ok()
}

pub fn parse_replication_commit_payload(payload: &[u8]) -> Option<ReplicationCommitPayload> {
    serde_json::from_slice::<ReplicationCommitPayload>(payload).ok()
}
