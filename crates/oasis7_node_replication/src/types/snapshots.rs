use std::collections::BTreeMap;

use super::{NodeConsensusMode, NodeRole, PosConsensusStatus};
use crate::types_consensus::{
    NodeConsensusMisbehaviorEvidenceSnapshot, NodeConsensusSlashingIntentSnapshot,
    NodeConsensusSlashingReceiptSnapshot, NodeValidatorStakeProofSnapshot,
};
use crate::{NodeConsensusAction, NodeConsensusProgressObserverError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeCommittedActionBatch {
    pub height: u64,
    pub slot: u64,
    pub epoch: u64,
    pub block_hash: String,
    pub action_root: String,
    pub committed_at_unix_ms: i64,
    pub actions: Vec<NodeConsensusAction>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePendingProposalSnapshot {
    pub height: u64,
    pub slot: u64,
    pub epoch: u64,
    pub proposer_id: String,
    pub opened_at_ms: i64,
    pub action_count: usize,
    pub action_payload_bytes: usize,
    pub attestation_count: usize,
    pub approved_stake: u64,
    pub rejected_stake: u64,
    pub required_stake: u64,
    pub total_stake: u64,
    pub approval_progress_bps: u16,
    pub rejection_progress_bps: u16,
    pub remaining_approval_stake: u64,
    pub status: PosConsensusStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NodePendingConsensusActionsSnapshot {
    pub queued_action_count: usize,
    pub queued_payload_bytes: usize,
    pub reserved_requeue_action_count: usize,
    pub reserved_requeue_payload_bytes: usize,
    pub available_capacity: usize,
    pub max_capacity: usize,
    pub submit_buffer_action_count: usize,
    pub submit_buffer_payload_bytes: usize,
    pub submit_buffer_max_capacity: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NodeFinalityLatencySnapshot {
    pub sample_count: usize,
    pub avg_latency_ms: Option<i64>,
    pub max_latency_ms: Option<i64>,
    pub p50_latency_ms: Option<i64>,
    pub p95_latency_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct NodeReplicationGapSyncRouteSnapshot {
    pub elapsed_ms: u64,
    pub route_attempt_count: u64,
    pub synced_route_count: u64,
    pub not_found_route_count: u64,
    pub error_route_count: u64,
    pub generic_route_count: u64,
    pub provider_route_count: u64,
    pub generic_retry_route_count: u64,
    pub budget_exhausted_count: u64,
    pub last_slow_route_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeConsensusSnapshot {
    pub mode: NodeConsensusMode,
    pub slot: u64,
    pub epoch: u64,
    pub ticks_per_slot: u64,
    pub tick_phase: u64,
    pub proposal_tick_phase: u64,
    pub last_observed_slot: u64,
    pub missed_slot_count: u64,
    pub last_observed_tick: u64,
    pub missed_tick_count: u64,
    pub adaptive_tick_scheduler_enabled: bool,
    pub latest_height: u64,
    pub committed_height: u64,
    pub last_committed_at_ms: Option<i64>,
    pub network_committed_height: u64,
    pub replication_persisted_height: u64,
    pub replication_gap_sync_blocked_height: Option<u64>,
    pub replication_gap_sync_blocked_reason: Option<String>,
    pub replication_gap_sync_repair_attempt_height: Option<u64>,
    pub replication_gap_sync_repair_attempt_summary: Option<String>,
    pub replication_gap_sync_repair_attempt_route_snapshot:
        Option<NodeReplicationGapSyncRouteSnapshot>,
    pub storage_challenge_network_degraded_height: Option<u64>,
    pub storage_challenge_network_degraded_reason: Option<String>,
    pub storage_challenge_network_last_probe_at_ms: Option<i64>,
    pub storage_challenge_network_next_probe_after_ms: Option<i64>,
    pub known_peer_heads: usize,
    pub peer_heads: Vec<NodePeerCommittedHead>,
    pub inbound_rejected_proposal_future_slot: u64,
    pub inbound_rejected_proposal_stale_slot: u64,
    pub inbound_rejected_attestation_future_slot: u64,
    pub inbound_rejected_attestation_stale_slot: u64,
    pub inbound_rejected_attestation_epoch_mismatch: u64,
    pub last_inbound_timing_reject_reason: Option<String>,
    pub pending_proposal: Option<NodePendingProposalSnapshot>,
    pub pending_consensus_actions: NodePendingConsensusActionsSnapshot,
    pub recent_finality_latency: NodeFinalityLatencySnapshot,
    pub last_status: Option<PosConsensusStatus>,
    pub last_block_hash: Option<String>,
    pub last_execution_height: u64,
    pub last_execution_block_hash: Option<String>,
    pub last_execution_state_root: Option<String>,
    pub validator_stakes: BTreeMap<String, u64>,
    pub required_stake: u64,
    pub total_stake: u64,
    pub validator_set_hash: String,
    pub validator_stake_root: String,
    pub validator_stake_proofs: Vec<NodeValidatorStakeProofSnapshot>,
    pub misbehavior_evidence: Vec<NodeConsensusMisbehaviorEvidenceSnapshot>,
    pub slashing_intents: Vec<NodeConsensusSlashingIntentSnapshot>,
    pub slashing_receipts: Vec<NodeConsensusSlashingReceiptSnapshot>,
    pub quarantined_validators: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NodePeerCommittedHead {
    pub node_id: String,
    pub validator_id: Option<String>,
    pub height: u64,
    pub block_hash: String,
    pub committed_at_ms: i64,
    pub observed_at_ms: i64,
    pub execution_block_hash: Option<String>,
    pub execution_state_root: Option<String>,
}

impl Default for NodeConsensusSnapshot {
    fn default() -> Self {
        Self {
            mode: NodeConsensusMode::Pos,
            slot: 0,
            epoch: 0,
            ticks_per_slot: 1,
            tick_phase: 0,
            proposal_tick_phase: 0,
            last_observed_slot: 0,
            missed_slot_count: 0,
            last_observed_tick: 0,
            missed_tick_count: 0,
            adaptive_tick_scheduler_enabled: false,
            latest_height: 0,
            committed_height: 0,
            last_committed_at_ms: None,
            network_committed_height: 0,
            replication_persisted_height: 0,
            replication_gap_sync_blocked_height: None,
            replication_gap_sync_blocked_reason: None,
            replication_gap_sync_repair_attempt_height: None,
            replication_gap_sync_repair_attempt_summary: None,
            replication_gap_sync_repair_attempt_route_snapshot: None,
            storage_challenge_network_degraded_height: None,
            storage_challenge_network_degraded_reason: None,
            storage_challenge_network_last_probe_at_ms: None,
            storage_challenge_network_next_probe_after_ms: None,
            known_peer_heads: 0,
            peer_heads: Vec::new(),
            inbound_rejected_proposal_future_slot: 0,
            inbound_rejected_proposal_stale_slot: 0,
            inbound_rejected_attestation_future_slot: 0,
            inbound_rejected_attestation_stale_slot: 0,
            inbound_rejected_attestation_epoch_mismatch: 0,
            last_inbound_timing_reject_reason: None,
            pending_proposal: None,
            pending_consensus_actions: NodePendingConsensusActionsSnapshot::default(),
            recent_finality_latency: NodeFinalityLatencySnapshot::default(),
            last_status: None,
            last_block_hash: None,
            last_execution_height: 0,
            last_execution_block_hash: None,
            last_execution_state_root: None,
            validator_stakes: BTreeMap::new(),
            required_stake: 0,
            total_stake: 0,
            validator_set_hash: String::new(),
            validator_stake_root: String::new(),
            validator_stake_proofs: Vec::new(),
            misbehavior_evidence: Vec::new(),
            slashing_intents: Vec::new(),
            slashing_receipts: Vec::new(),
            quarantined_validators: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeSnapshot {
    pub node_id: String,
    pub player_id: String,
    pub world_id: String,
    pub role: NodeRole,
    pub replication_enabled: bool,
    pub running: bool,
    pub tick_count: u64,
    pub last_tick_unix_ms: Option<i64>,
    pub consensus: NodeConsensusSnapshot,
    pub consensus_progress_observer_error: Option<NodeConsensusProgressObserverError>,
    pub last_error: Option<String>,
}
