use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::{Signature, VerifyingKey};
use oasis7_proto::distributed_checkpoint_lineage::{
    CheckpointLineageEnvelopeV1, CheckpointLineageHeadV1, CheckpointLineageValidatorV1,
    CheckpointLineageVoteV1, checkpoint_lineage_descriptor_digest,
    checkpoint_lineage_vote_signing_payload,
};
use serde_json::Value;

use crate::NodeError;
use crate::execution_hook::NodeExecutionCheckpointDescriptor;
use crate::gossip_udp::GossipCommitMessage;
use crate::replication_commit_payload::ReplicationCommitPayload;

#[derive(Debug, Clone, Default)]
pub struct CheckpointLineageState {
    pub votes: BTreeMap<String, BTreeMap<String, CheckpointLineageVoteV1>>,
    pub envelopes: BTreeMap<String, CheckpointLineageEnvelopeV1>,
}

pub fn checkpoint_lineage_cache_key(
    envelope: &CheckpointLineageEnvelopeV1,
) -> Result<String, String> {
    let bytes = serde_cbor::to_vec(&(
        envelope.schema_version,
        envelope.claim_boundary.as_str(),
        envelope.world_id.as_str(),
        (
            envelope.checkpoint.height,
            envelope.checkpoint.block_hash.as_str(),
            envelope.checkpoint.state_root.as_str(),
            envelope.checkpoint.execution_block_hash.as_str(),
            envelope.checkpoint.execution_state_root.as_str(),
            envelope.checkpoint.descriptor_digest.as_str(),
            envelope.checkpoint.manifest_size,
        ),
        (
            envelope.head.height,
            envelope.head.block_hash.as_str(),
            envelope.head.state_root.as_str(),
            envelope.head.execution_block_hash.as_str(),
            envelope.head.execution_state_root.as_str(),
        ),
        envelope.validator_set_hash.as_str(),
        envelope.total_stake,
        envelope.required_stake,
        envelope.round_id.as_str(),
    ))
    .map_err(|err| format!("encode checkpoint lineage cache key: {err}"))?;
    Ok(oasis7_cas::blake3_hex(bytes.as_slice()))
}

pub fn checkpoint_lineage_authority(
    validators: &BTreeMap<String, u64>,
    validator_signers: &BTreeMap<String, String>,
) -> Result<Vec<CheckpointLineageValidatorV1>, String> {
    validators
        .iter()
        .map(|(validator_id, stake_weight)| {
            let public_key_hex = validator_signers
                .get(validator_id)
                .filter(|key| !key.trim().is_empty())
                .ok_or_else(|| format!("validator signer binding missing: {validator_id}"))?;
            Ok(CheckpointLineageValidatorV1 {
                validator_id: validator_id.clone(),
                stake_weight: *stake_weight,
                public_key_hex: public_key_hex.clone(),
            })
        })
        .collect()
}

pub fn verify_checkpoint_lineage_vote(
    envelope: &CheckpointLineageEnvelopeV1,
    vote: &CheckpointLineageVoteV1,
    authority: &[CheckpointLineageValidatorV1],
) -> Result<u64, String> {
    envelope.validate_contract()?;
    if vote.signature_scheme != "ed25519" {
        return Err(format!(
            "unsupported checkpoint lineage vote signature scheme: {}",
            vote.signature_scheme
        ));
    }
    let validator = authority
        .iter()
        .find(|candidate| candidate.validator_id == vote.validator_id)
        .ok_or_else(|| {
            format!(
                "checkpoint lineage vote validator is not configured: {}",
                vote.validator_id
            )
        })?;
    let payload = checkpoint_lineage_vote_signing_payload(envelope)?;
    let evidence_hash = oasis7_cas::blake3_hex(payload.as_slice());
    if vote.signature_evidence_hash != evidence_hash {
        return Err(format!(
            "checkpoint lineage vote evidence hash mismatch for {}",
            vote.validator_id
        ));
    }
    let public_key_bytes = hex::decode(validator.public_key_hex.as_str()).map_err(|err| {
        format!(
            "decode checkpoint lineage signer {}: {err}",
            vote.validator_id
        )
    })?;
    let public_key_bytes: [u8; 32] = public_key_bytes.try_into().map_err(|_| {
        format!(
            "checkpoint lineage signer {} key must be 32 bytes",
            vote.validator_id
        )
    })?;
    let signature_bytes = hex::decode(vote.signature_hex.as_str()).map_err(|err| {
        format!(
            "decode checkpoint lineage signature {}: {err}",
            vote.validator_id
        )
    })?;
    let signature = Signature::from_slice(signature_bytes.as_slice()).map_err(|err| {
        format!(
            "decode checkpoint lineage signature {}: {err}",
            vote.validator_id
        )
    })?;
    let verifying_key = VerifyingKey::from_bytes(&public_key_bytes)
        .map_err(|err| format!("decode checkpoint lineage verifier: {err}"))?;
    if verifying_key.is_weak() {
        return Err(format!(
            "checkpoint lineage signer {} key is weak",
            vote.validator_id
        ));
    }
    verifying_key
        .verify_strict(payload.as_slice(), &signature)
        .map_err(|err| {
            format!(
                "verify checkpoint lineage vote {}: {err}",
                vote.validator_id
            )
        })?;
    Ok(validator.stake_weight)
}

/// Extract the source-authored lineage sidecar from an already validated
/// replication payload.  This helper never creates or changes the envelope;
/// malformed or absent sidecars are reported so callers can fail closed.
pub fn lineage_envelope_from_payload(
    payload: &[u8],
) -> Result<Option<CheckpointLineageEnvelopeV1>, NodeError> {
    let value: Value = serde_json::from_slice(payload).map_err(|err| NodeError::Replication {
        reason: format!("decode replication payload for lineage sidecar: {err}"),
    })?;
    let Some(sidecar) = value.get("lineage_envelope") else {
        return Ok(None);
    };
    if sidecar.is_null() {
        return Ok(None);
    }
    serde_json::from_value(sidecar.clone())
        .map(Some)
        .map_err(|err| NodeError::Replication {
            reason: format!("decode checkpoint lineage sidecar: {err}"),
        })
}

/// Build the exact H identity that was authenticated by the consensus commit
/// signature.  A lineage envelope must name this H; callers must not derive H
/// from transport connectivity or an unsigned world-head response.
pub fn lineage_head_from_commit(commit: &GossipCommitMessage) -> Option<CheckpointLineageHeadV1> {
    Some(CheckpointLineageHeadV1 {
        height: commit.height,
        block_hash: commit.block_hash.clone(),
        state_root: commit.execution_state_root.clone()?,
        execution_block_hash: commit.execution_block_hash.clone()?,
        execution_state_root: commit.execution_state_root.clone()?,
    })
}

/// Verify a source-authored C->H certificate against the local validator
/// authority and the exact checkpoint descriptor carried by a replication
/// payload.  This helper intentionally does not read manifests or create
/// votes: the envelope must already be present in the signed payload.
#[expect(
    clippy::too_many_arguments,
    reason = "Stable checkpoint authority seam mirrors the signed lineage descriptor and validator context"
)]
pub fn verify_checkpoint_lineage_for_descriptor(
    envelope: &CheckpointLineageEnvelopeV1,
    world_id: &str,
    payload: &ReplicationCommitPayload,
    descriptor: &NodeExecutionCheckpointDescriptor,
    expected_head: &CheckpointLineageHeadV1,
    validators: &BTreeMap<String, u64>,
    validator_signers: &BTreeMap<String, String>,
    validator_set_hash: &str,
    total_stake: u64,
    required_stake: u64,
    quarantined_validators: &BTreeSet<String>,
) -> Result<(), String> {
    let execution_block_hash = payload
        .execution_block_hash
        .as_deref()
        .ok_or_else(|| "lineage payload execution block hash is missing".to_string())?;
    let execution_state_root = payload
        .execution_state_root
        .as_deref()
        .ok_or_else(|| "lineage payload execution state root is missing".to_string())?;
    if descriptor.height != payload.height
        || descriptor.execution_block_hash != execution_block_hash
        || descriptor.execution_state_root != execution_state_root
    {
        return Err(
            "lineage checkpoint descriptor does not match payload execution binding".into(),
        );
    }

    let blobs = descriptor
        .blobs
        .iter()
        .map(|blob| (blob.content_hash.clone(), blob.size_bytes))
        .collect::<Vec<_>>();
    let descriptor_digest = checkpoint_lineage_descriptor_digest(
        world_id,
        descriptor.height,
        payload.block_hash.as_str(),
        descriptor.execution_block_hash.as_str(),
        descriptor.execution_state_root.as_str(),
        descriptor.manifest_ref.as_str(),
        descriptor.manifest_size_bytes,
        blobs.as_slice(),
    )?;
    let checkpoint = &envelope.checkpoint;
    if checkpoint.height != descriptor.height
        || checkpoint.block_hash != payload.block_hash
        || checkpoint.state_root != execution_state_root
        || checkpoint.execution_block_hash != descriptor.execution_block_hash
        || checkpoint.execution_state_root != descriptor.execution_state_root
        || checkpoint.descriptor_digest != descriptor_digest
        || checkpoint.manifest_size != descriptor.manifest_size_bytes
    {
        return Err("lineage checkpoint C identity or descriptor digest mismatch".into());
    }
    if envelope
        .votes
        .iter()
        .any(|vote| quarantined_validators.contains(vote.validator_id.as_str()))
    {
        return Err("lineage envelope contains a quarantined validator vote".into());
    }

    let authority = checkpoint_lineage_authority(validators, validator_signers)?;
    envelope
        .verify_against_authority(
            world_id,
            expected_head,
            authority.as_slice(),
            validator_set_hash,
            total_stake,
            required_stake,
        )
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_proto::distributed_checkpoint_lineage::{
        CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1, CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
        CheckpointLineageCheckpointV1,
    };

    #[test]
    fn verify_checkpoint_lineage_vote_rejects_weak_ed25519_signer_key() {
        let h = "11".repeat(32);
        let mut envelope = CheckpointLineageEnvelopeV1 {
            schema_version: CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
            claim_boundary: CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1.to_string(),
            world_id: "world-1".to_string(),
            checkpoint: CheckpointLineageCheckpointV1 {
                height: 10,
                block_hash: h.clone(),
                state_root: h.clone(),
                execution_block_hash: h.clone(),
                execution_state_root: h.clone(),
                descriptor_digest: h.clone(),
                manifest_size: 128,
            },
            head: CheckpointLineageHeadV1 {
                height: 10,
                block_hash: h.clone(),
                state_root: h.clone(),
                execution_block_hash: h.clone(),
                execution_state_root: h.clone(),
            },
            validator_set_hash: h,
            total_stake: 10,
            required_stake: 7,
            round_id: "r-10".to_string(),
            votes: Vec::new(),
        };
        let weak_pk_hex = "01".to_string() + &"00".repeat(31);
        let payload = checkpoint_lineage_vote_signing_payload(&envelope).unwrap();
        let vote = CheckpointLineageVoteV1 {
            validator_id: "val-weak".to_string(),
            signature_scheme: "ed25519".to_string(),
            signature_evidence_hash: oasis7_cas::blake3_hex(payload.as_slice()),
            signature_hex: "00".repeat(64),
        };
        envelope.votes.push(vote.clone());
        let authority = vec![CheckpointLineageValidatorV1 {
            validator_id: "val-weak".to_string(),
            stake_weight: 10,
            public_key_hex: weak_pk_hex,
        }];
        let err = verify_checkpoint_lineage_vote(&envelope, &vote, &authority).unwrap_err();
        assert_eq!(err, "checkpoint lineage signer val-weak key is weak");
    }

    #[test]
    fn verify_checkpoint_lineage_vote_enforces_strict_ed25519_against_small_order_r() {
        use ed25519_dalek::{Signer as _, SigningKey};

        let h = "22".repeat(32);
        let mut envelope = CheckpointLineageEnvelopeV1 {
            schema_version: CHECKPOINT_LINEAGE_ENVELOPE_SCHEMA_V1,
            claim_boundary: CHECKPOINT_LINEAGE_CLAIM_BOUNDARY_V1.to_string(),
            world_id: "world-1".to_string(),
            checkpoint: CheckpointLineageCheckpointV1 {
                height: 10,
                block_hash: h.clone(),
                state_root: h.clone(),
                execution_block_hash: h.clone(),
                execution_state_root: h.clone(),
                descriptor_digest: h.clone(),
                manifest_size: 128,
            },
            head: CheckpointLineageHeadV1 {
                height: 10,
                block_hash: h.clone(),
                state_root: h.clone(),
                execution_block_hash: h.clone(),
                execution_state_root: h.clone(),
            },
            validator_set_hash: h,
            total_stake: 10,
            required_stake: 7,
            round_id: "r-10".to_string(),
            votes: Vec::new(),
        };
        let signing_key = SigningKey::from_bytes(&[41_u8; 32]);
        let public_key_hex = hex::encode(signing_key.verifying_key().to_bytes());
        let payload = checkpoint_lineage_vote_signing_payload(&envelope).unwrap();
        let valid_sig = signing_key.sign(payload.as_slice());
        let authority = vec![CheckpointLineageValidatorV1 {
            validator_id: "val-strict".to_string(),
            stake_weight: 10,
            public_key_hex,
        }];
        let valid_vote = CheckpointLineageVoteV1 {
            validator_id: "val-strict".to_string(),
            signature_scheme: "ed25519".to_string(),
            signature_evidence_hash: oasis7_cas::blake3_hex(payload.as_slice()),
            signature_hex: hex::encode(valid_sig.to_bytes()),
        };
        envelope.votes = vec![valid_vote.clone()];
        assert_eq!(
            verify_checkpoint_lineage_vote(&envelope, &valid_vote, &authority).unwrap(),
            10,
        );

        let mut bad_sig = valid_sig.to_bytes();
        bad_sig[..32].fill(0);
        bad_sig[0] = 1;
        let bad_vote = CheckpointLineageVoteV1 {
            signature_hex: hex::encode(bad_sig),
            ..valid_vote
        };
        envelope.votes = vec![bad_vote.clone()];
        let err = verify_checkpoint_lineage_vote(&envelope, &bad_vote, &authority).unwrap_err();
        assert!(
            err.starts_with("verify checkpoint lineage vote val-strict: "),
            "{err}",
        );
    }
}
