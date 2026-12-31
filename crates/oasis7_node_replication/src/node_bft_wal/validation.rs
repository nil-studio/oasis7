use std::path::Path;

use oasis7_bft_protocol::{BftProposalV1, BftScopeV1, BftVoteV1};
use oasis7_consensus::tendermint_v1::{
    BFT_MAX_ROUNDS_PER_HEIGHT_V1, BftHeightProposerScheduleV1, BftProposalIntentV1,
    BftSigningJournalV1, BftVoteIntentV1,
};
use serde::{Deserialize, Serialize};

use crate::NodeError;

use super::{
    BFT_WAL_ANCHOR_FILE, BFT_WAL_SCHEMA_VERSION, BftWalEventV1, BftWalStateV1, persist_bytes,
    read_bounded_file, wal_invalid,
};

pub(super) fn state_for_schedule(
    schedule: &BftHeightProposerScheduleV1,
    local_validator_id: &str,
    local_signing_public_key: &str,
) -> BftWalStateV1 {
    BftSigningJournalV1::for_schedule(schedule, local_validator_id, local_signing_public_key)
}

pub(super) fn local_proposal_event<'a>(
    event: &'a BftWalEventV1,
    local_validator_id: &str,
) -> Option<&'a BftProposalV1> {
    match event {
        BftWalEventV1::Proposal {
            proposal, local, ..
        } if *local || proposal.header.proposer_id == local_validator_id => Some(proposal.as_ref()),
        _ => None,
    }
}

pub(super) fn local_vote_event<'a>(
    event: &'a BftWalEventV1,
    local_validator_id: &str,
) -> Option<&'a BftVoteV1> {
    match event {
        BftWalEventV1::Vote { vote, local, .. }
            if *local || vote.validator_id == local_validator_id =>
        {
            Some(vote.as_ref())
        }
        _ => None,
    }
}

pub(super) fn proposal_matches_intent(
    proposal: &BftProposalV1,
    intent: &BftProposalIntentV1,
) -> bool {
    let mut header = proposal.header.clone();
    header.signature_hex.clear();
    header == intent.header
        && proposal.block == intent.block
        && proposal.valid_round_evidence == intent.valid_round_evidence
}

pub(super) fn vote_matches_intent(vote: &BftVoteV1, intent: &BftVoteIntentV1) -> bool {
    vote.height == intent.height
        && vote.round == intent.round
        && vote.phase == intent.phase
        && vote.value == intent.value
        && vote.validator_id == intent.validator_id
}

pub(super) fn validate_proposal_intent_for_state(
    state: &BftWalStateV1,
    intent: &BftProposalIntentV1,
    local_validator_id: &str,
    local_signing_public_key: &str,
) -> Result<(), NodeError> {
    if intent.header.scope != state.scope
        || intent.header.height != state.height
        || intent.header.round > BFT_MAX_ROUNDS_PER_HEIGHT_V1
        || intent.header.validator_set_hash != state.validator_set_hash
        || intent.header.proposer_id != local_validator_id
        || intent.header.public_key_hex != local_signing_public_key
        || !intent.header.signature_hex.is_empty()
        || intent.block.scope != state.scope
        || intent.block.height != state.height
        || intent.block.parent_commit_ref != state.parent_commit_ref
        || intent.block.authority_epoch != state.authority_epoch
    {
        return Err(NodeError::Consensus {
            reason: "BFT proposal intent differs from the pinned height, scope, or local signer"
                .into(),
        });
    }
    let proposal = BftProposalV1 {
        header: intent.header.clone(),
        block: intent.block.clone(),
        valid_round_evidence: intent.valid_round_evidence.clone(),
    };
    proposal.header.signing_payload().map_err(wal_invalid)?;
    proposal.validate_binding().map_err(wal_invalid)
}

pub(super) fn validate_vote_intent_for_state(
    state: &BftWalStateV1,
    intent: &BftVoteIntentV1,
    local_validator_id: &str,
) -> Result<(), NodeError> {
    if intent.height != state.height
        || intent.round > BFT_MAX_ROUNDS_PER_HEIGHT_V1
        || intent.validator_id != local_validator_id
    {
        return Err(NodeError::Consensus {
            reason: "BFT vote intent differs from the pinned height or local signer".into(),
        });
    }
    intent.value.validate().map_err(wal_invalid)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BftWalAnchorV1 {
    schema_version: u32,
    scope: BftScopeV1,
    authority_epoch: u64,
    validator_set_hash: String,
    local_validator_id: String,
    local_signing_public_key: String,
}

pub(super) fn validate_anchor(
    path: &Path,
    schedule: &BftHeightProposerScheduleV1,
    local_validator_id: &str,
    local_signing_public_key: &str,
) -> Result<(), NodeError> {
    let bytes = read_bounded_file(path, "BFT WAL anchor")?;
    let anchor: BftWalAnchorV1 =
        serde_cbor::from_slice(bytes.as_slice()).map_err(|error| NodeError::Consensus {
            reason: format!("decode BFT WAL anchor; preserve evidence and stop: {error}"),
        })?;
    if anchor.schema_version != BFT_WAL_SCHEMA_VERSION
        || anchor.scope != *schedule.scope()
        || anchor.authority_epoch != schedule.authority_epoch()
        || anchor.validator_set_hash != schedule.validator_set_hash()
        || anchor.local_validator_id != local_validator_id
        || anchor.local_signing_public_key != local_signing_public_key
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL anchor differs from the pinned fixed configuration".into(),
        });
    }
    Ok(())
}

pub(super) fn persist_anchor(
    directory: &Path,
    schedule: &BftHeightProposerScheduleV1,
    local_validator_id: &str,
    local_signing_public_key: &str,
) -> Result<(), NodeError> {
    let anchor = BftWalAnchorV1 {
        schema_version: BFT_WAL_SCHEMA_VERSION,
        scope: schedule.scope().clone(),
        authority_epoch: schedule.authority_epoch(),
        validator_set_hash: schedule.validator_set_hash().to_string(),
        local_validator_id: local_validator_id.to_string(),
        local_signing_public_key: local_signing_public_key.to_string(),
    };
    let bytes = serde_cbor::to_vec(&anchor).map_err(|error| NodeError::Consensus {
        reason: format!("encode BFT WAL anchor: {error}"),
    })?;
    persist_bytes(directory, BFT_WAL_ANCHOR_FILE, bytes.as_slice())
}

pub(super) fn validate_schedule_binding(
    state: &BftWalStateV1,
    schedule: &BftHeightProposerScheduleV1,
) -> Result<(), NodeError> {
    if state.schema_version != BFT_WAL_SCHEMA_VERSION
        || state.scope != *schedule.scope()
        || state.authority_epoch != schedule.authority_epoch()
        || state.validator_set_hash != schedule.validator_set_hash()
        || state.height != schedule.height()
        || state.parent_commit_ref != schedule.parent_commit_ref()
        || &state.starting_priority != schedule.starting_priority().priorities()
    {
        return Err(NodeError::Consensus {
            reason: "BFT signer WAL differs from verified committed schedule; stop and preserve evidence".into(),
        });
    }
    Ok(())
}

pub(super) fn validate_local_identity(
    state: &BftWalStateV1,
    schedule: &BftHeightProposerScheduleV1,
    local_validator_id: &str,
    local_signing_public_key: &str,
) -> Result<(), NodeError> {
    if state.schema_version != BFT_WAL_SCHEMA_VERSION
        || state.scope != *schedule.scope()
        || state.authority_epoch != schedule.authority_epoch()
        || state.validator_set_hash != schedule.validator_set_hash()
        || state.local_validator_id != local_validator_id
        || state.local_signing_public_key != local_signing_public_key
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL state differs from the pinned local signer configuration".into(),
        });
    }
    Ok(())
}

pub(super) fn validate_local_wal_events(state: &BftWalStateV1) -> Result<(), NodeError> {
    let mut previous_event_time = None;
    for event in &state.events {
        let now_ms = match event {
            BftWalEventV1::Proposal { now_ms, .. }
            | BftWalEventV1::Vote { now_ms, .. }
            | BftWalEventV1::Timeout { now_ms } => *now_ms,
        };
        let started_at_ms = state
            .height_started_at_ms
            .ok_or_else(|| NodeError::Consensus {
                reason: "BFT WAL has height events without a durable timer origin".into(),
            })?;
        if now_ms < started_at_ms || previous_event_time.is_some_and(|previous| now_ms < previous) {
            return Err(NodeError::Consensus {
                reason:
                    "BFT WAL event times are not monotonic from the durable height timer origin"
                        .into(),
            });
        }
        previous_event_time = Some(now_ms);
        match event {
            BftWalEventV1::Proposal {
                proposal, local, ..
            } => {
                proposal.validate_binding().map_err(wal_invalid)?;
                proposal.header.verify_signature().map_err(wal_invalid)?;
                let claims_local =
                    *local || proposal.header.proposer_id == state.local_validator_id;
                if claims_local
                    && (proposal.header.proposer_id != state.local_validator_id
                        || proposal.header.public_key_hex != state.local_signing_public_key)
                {
                    return Err(NodeError::Consensus {
                        reason: "BFT WAL proposal has a mismatched local signer identity".into(),
                    });
                }
            }
            BftWalEventV1::Vote { vote, local, .. } => {
                vote.verify_signature().map_err(wal_invalid)?;
                let claims_local = *local || vote.validator_id == state.local_validator_id;
                if claims_local
                    && (vote.validator_id != state.local_validator_id
                        || vote.public_key_hex != state.local_signing_public_key)
                {
                    return Err(NodeError::Consensus {
                        reason: "BFT WAL vote has a mismatched local signer identity".into(),
                    });
                }
            }
            BftWalEventV1::Timeout { .. } => {}
        }
    }
    if (state.pending_proposal_intent.is_some()
        || state.pending_vote_intent.is_some()
        || state.pending_commit.is_some())
        && state.height_started_at_ms.is_none()
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL has a pending decision without a durable height timer origin".into(),
        });
    }
    if let Some(pending_commit) = state.pending_commit.as_ref() {
        pending_commit.validate_wire_bounds().map_err(wal_invalid)?;
    }
    if let Some(intent) = state.pending_proposal_intent.as_ref() {
        validate_proposal_intent_for_state(
            state,
            intent,
            state.local_validator_id.as_str(),
            state.local_signing_public_key.as_str(),
        )?;
    }
    if let Some(intent) = state.pending_vote_intent.as_ref() {
        validate_vote_intent_for_state(state, intent, state.local_validator_id.as_str())?;
    }
    Ok(())
}

pub(super) fn require_height_start_time(state: &BftWalStateV1) -> Result<(), NodeError> {
    if state.height_started_at_ms.is_none() {
        return Err(NodeError::Consensus {
            reason: "BFT height timer origin must be durable before events or signing".into(),
        });
    }
    Ok(())
}

pub(super) fn validate_event_time(
    state: &BftWalStateV1,
    event: &BftWalEventV1,
) -> Result<(), NodeError> {
    let started_at_ms = state
        .height_started_at_ms
        .ok_or_else(|| NodeError::Consensus {
            reason: "BFT height timer origin must be durable before events or signing".into(),
        })?;
    let event_time = match event {
        BftWalEventV1::Proposal { now_ms, .. }
        | BftWalEventV1::Vote { now_ms, .. }
        | BftWalEventV1::Timeout { now_ms } => *now_ms,
    };
    let previous_event_time = state.events.last().map(|existing| match existing {
        BftWalEventV1::Proposal { now_ms, .. }
        | BftWalEventV1::Vote { now_ms, .. }
        | BftWalEventV1::Timeout { now_ms } => *now_ms,
    });
    if event_time < started_at_ms
        || previous_event_time.is_some_and(|previous| event_time < previous)
    {
        return Err(NodeError::Consensus {
            reason: "BFT WAL event time precedes its durable timer origin or prior event".into(),
        });
    }
    Ok(())
}
