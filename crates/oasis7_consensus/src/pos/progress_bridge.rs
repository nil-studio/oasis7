use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::Serialize;

use oasis7_proto::distributed_pos::{
    PosDecisionStatus as SharedPosDecisionStatus, decide_pos_status as shared_decide_pos_status,
    required_supermajority_stake as shared_required_supermajority_stake,
};

use super::super::distributed::WorldHeadAnnounce;
use super::super::distributed_dht::DistributedDht;
use super::super::error::WorldError;
use super::super::node_pos_core::{
    NodePosAttestation, NodePosError, decision_from_proposal as node_decision_from_proposal,
    insert_attestation as node_insert_attestation,
};
use super::{
    PosAttestation, PosConsensus, PosConsensusDecision, PosConsensusStatus, PosHeadRecord,
    PosProgressProposal,
};

pub fn propose_world_head_with_pos(
    dht: &impl DistributedDht,
    consensus: &mut PosConsensus,
    head: &WorldHeadAnnounce,
    proposer_id: &str,
    slot: u64,
    proposed_at_ms: i64,
) -> Result<PosConsensusDecision, WorldError> {
    let decision = consensus.propose_head(head, proposer_id, slot, proposed_at_ms)?;
    if matches!(decision.status, PosConsensusStatus::Committed) {
        dht.put_world_head(&head.world_id, head)?;
    }
    Ok(decision)
}

#[allow(clippy::too_many_arguments)]
pub fn attest_world_head_with_pos(
    dht: &impl DistributedDht,
    consensus: &mut PosConsensus,
    world_id: &str,
    height: u64,
    block_hash: &str,
    validator_id: &str,
    approve: bool,
    voted_at_ms: i64,
    source_epoch: u64,
    target_epoch: u64,
    reason: Option<String>,
) -> Result<PosConsensusDecision, WorldError> {
    let decision = consensus.attest_head(
        world_id,
        height,
        block_hash,
        validator_id,
        approve,
        voted_at_ms,
        source_epoch,
        target_epoch,
        reason,
    )?;
    if matches!(decision.status, PosConsensusStatus::Committed) {
        let record = consensus.record(world_id, height).ok_or_else(|| {
            WorldError::DistributedValidationFailed {
                reason: format!(
                    "committed pos record missing for {} at height {}",
                    world_id, height
                ),
            }
        })?;
        dht.put_world_head(world_id, &record.head)?;
    }
    Ok(decision)
}

pub(super) fn required_supermajority_stake(
    total_stake: u64,
    numerator: u64,
    denominator: u64,
) -> Result<u64, WorldError> {
    shared_required_supermajority_stake(total_stake, numerator, denominator).map_err(|reason| {
        WorldError::DistributedValidationFailed {
            reason: format!("invalid pos supermajority: {}", reason),
        }
    })
}

pub fn decide_pos_status(
    total_stake: u64,
    required_stake: u64,
    approved_stake: u64,
    rejected_stake: u64,
) -> PosConsensusStatus {
    match shared_decide_pos_status(total_stake, required_stake, approved_stake, rejected_stake) {
        SharedPosDecisionStatus::Pending => PosConsensusStatus::Pending,
        SharedPosDecisionStatus::Committed => PosConsensusStatus::Committed,
        SharedPosDecisionStatus::Rejected => PosConsensusStatus::Rejected,
    }
}

pub(super) fn decision_from_record(
    record: &PosHeadRecord,
    total_stake: u64,
) -> PosConsensusDecision {
    let proposal = progress_proposal_from_record(record);
    let decision = node_decision_from_proposal(&proposal, record.required_stake, total_stake);
    PosConsensusDecision {
        world_id: record.head.world_id.clone(),
        height: decision.height,
        block_hash: decision.block_hash,
        slot: decision.slot,
        epoch: decision.epoch,
        status: decision.status,
        approved_stake: decision.approved_stake,
        rejected_stake: decision.rejected_stake,
        total_stake: decision.total_stake,
        required_stake: decision.required_stake,
    }
}

fn node_pos_error(err: NodePosError) -> WorldError {
    WorldError::DistributedValidationFailed { reason: err.reason }
}

pub(super) fn progress_proposal_from_record(record: &PosHeadRecord) -> PosProgressProposal {
    let mut attestations = BTreeMap::new();
    for (validator_id, attestation) in &record.attestations {
        attestations.insert(
            validator_id.clone(),
            NodePosAttestation {
                validator_id: attestation.validator_id.clone(),
                approve: attestation.approve,
                source_epoch: attestation.source_epoch,
                target_epoch: attestation.target_epoch,
                voted_at_ms: attestation.voted_at_ms,
                reason: attestation.reason.clone(),
            },
        );
    }
    PosProgressProposal {
        height: record.head.height,
        slot: record.slot,
        epoch: record.epoch,
        opened_at_ms: record.proposed_at_ms,
        proposer_id: record.proposer_id.clone(),
        block_hash: record.head.block_hash.clone(),
        action_root: record.head.state_root.clone(),
        committed_actions: Vec::new(),
        attestations,
        approved_stake: record.approved_stake,
        rejected_stake: record.rejected_stake,
        status: record.status,
    }
}

pub(super) fn empty_progress_proposal(record: &PosHeadRecord) -> PosProgressProposal {
    PosProgressProposal {
        approved_stake: 0,
        rejected_stake: 0,
        status: PosConsensusStatus::Pending,
        attestations: BTreeMap::new(),
        ..progress_proposal_from_record(record)
    }
}

pub(super) fn apply_progress_proposal_to_record(
    record: &mut PosHeadRecord,
    proposal: PosProgressProposal,
) {
    record.attestations = proposal
        .attestations
        .into_values()
        .map(|attestation| {
            (
                attestation.validator_id.clone(),
                PosAttestation {
                    validator_id: attestation.validator_id,
                    approve: attestation.approve,
                    source_epoch: attestation.source_epoch,
                    target_epoch: attestation.target_epoch,
                    voted_at_ms: attestation.voted_at_ms,
                    reason: attestation.reason,
                },
            )
        })
        .collect();
    record.approved_stake = proposal.approved_stake;
    record.rejected_stake = proposal.rejected_stake;
    record.status = proposal.status;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn insert_pos_attestation(
    validators: &BTreeMap<String, u64>,
    total_stake: u64,
    required_stake: u64,
    proposal: &mut PosProgressProposal,
    validator_id: &str,
    approve: bool,
    voted_at_ms: i64,
    source_epoch: u64,
    target_epoch: u64,
    reason: Option<String>,
) -> Result<(), WorldError> {
    node_insert_attestation(
        validators,
        total_stake,
        required_stake,
        proposal,
        validator_id,
        approve,
        voted_at_ms,
        source_epoch,
        target_epoch,
        reason,
    )
    .map_err(node_pos_error)
}

pub(super) fn write_json_atomic<T: Serialize>(value: &T, path: &Path) -> Result<(), WorldError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    oasis7_cas::write_json_pretty_atomic(value, path)
}
