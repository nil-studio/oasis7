//! A control-only segment consumes one authenticated Node action per event.
//! Both private staging and receipt recovery use the same command decoder.
use super::*;
use oasis7_consensus::replicated_execution_input::{
    REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER,
};
use oasis7_node::{NodeConsensusAction, compute_consensus_action_root};
use oasis7_world_service::correlation::participant_control;
use oasis7_world_state::service_admission::participant_control::transaction::{
    ControlTransactionV1, MAX_TRANSACTION_BYTES,
};

// Canonical CBOR stores Vec<u8> as a sequence of unsigned integers. Bound
// the outer artifact too, independently of the per-service frame limit.
const MAX_INPUT_BYTES: usize = MAX_OPERATIONS * 36 * 1024;

pub(super) struct Batch {
    pub(super) commands: Vec<ControlProofV1>,
    pub(super) action_root: String,
    pub(super) payload_digest: String,
}

pub(super) fn verify(
    parent: &VerifiedFormalCommitV1,
    actions: &[NodeConsensusAction],
) -> Result<Batch, String> {
    if !(1..=MAX_OPERATIONS).contains(&actions.len()) {
        return Err("participant control command count outside bound".into());
    }
    let mut commands = Vec::with_capacity(actions.len());
    for action in actions {
        let relay = &action.submitter_player_id;
        if action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
            || relay == REPLICATED_EXECUTION_INPUT_SUBMITTER
            || relay.len() > 256
            || relay.trim() != relay
            || action.payload_hash.len() != 64
        {
            return Err("invalid participant control action metadata".into());
        }
        commands.push(participant_control::decode(
            parent,
            action.action_id,
            &action.payload_cbor,
        )?);
    }
    // Validates the exact payload hash, submitter, strictly increasing
    // action IDs and the current root version. Never sort a signed decision.
    let action_root = compute_consensus_action_root(actions).map_err(|e| format!("{e:?}"))?;
    let payload_digest = blake3_hex(&to_cbor(actions)?);
    Ok(Batch {
        commands,
        action_root,
        payload_digest,
    })
}

/// Check the qualified Input independently of the journal. An authentic
/// signed event written for an unrelated consensus action is not a receipt.
pub(super) fn check_publication(
    parent: &VerifiedFormalCommitV1,
    candidate: &FormalCandidateMaterialV1,
    record: &CanonicalRecordV1,
    suffix: &[WorldEvent],
) -> Result<(), String> {
    let reference = &record.payload_digest;
    if candidate.material.payload_digest != *reference
        || record.artifact_roots.get(&ArtifactRole::Input) != Some(reference)
        || candidate.material.roots.get(&ArtifactRole::Input) != Some(reference)
        || !(1..=MAX_OPERATIONS).contains(&suffix.len())
    {
        return Err("participant control input root mismatch".into());
    }
    let bytes = capture::object(&candidate.material, reference)?;
    // The only canonical top-level representation for 1..=16 actions is
    // the single-byte definite array header. Reject count hints before decode.
    if bytes.len() > MAX_INPUT_BYTES
        || bytes.first() != Some(&(0x80 + suffix.len() as u8))
        || blake3_hex(bytes) != *reference
    {
        return Err("participant control input absent or invalid".into());
    }
    let actions: Vec<NodeConsensusAction> =
        serde_cbor::from_slice(bytes).map_err(|_| "participant control input encoding")?;
    let batch = verify(parent, &actions)?;
    if batch.action_root != record.action_root
        || batch.payload_digest != *reference
        || batch.commands.len() != suffix.len()
    {
        return Err("participant control consensus commitment mismatch".into());
    }
    for (proof, event) in batch.commands.iter().zip(suffix) {
        let WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::ParticipantControlCommittedV1 {
                account_key,
                transaction_bytes,
            },
        ) = &event.body
        else {
            return Err("participant control event expected".into());
        };
        if account_key != &proof.signer.request.account_key
            || transaction_bytes.len() > MAX_TRANSACTION_BYTES
        {
            return Err("participant control event input mismatch".into());
        }
        let transaction: ControlTransactionV1 = serde_cbor::from_slice(transaction_bytes)
            .map_err(|_| "participant control transaction encoding")?;
        if !matches!(transaction.transitions.as_slice(), [change] if &change.proof == proof) {
            return Err("participant control event differs from consensus action".into());
        }
    }
    // DetachedControlJournal::recover now checks the exact original's
    // signatures, authority, execution order, event bytes and resulting state.
    Ok(())
}
