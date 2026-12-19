//! Narrow distributed proof verification abstraction unifying wire decoding,
//! contract validation, domain-separated hashing, and caller expectation
//! checks across `WorldHeadProofV1`, `WorldStateReceiptProofV1`, and
//! `WorldFinalityProofV1`.

use serde::{Serialize, de::DeserializeOwned};

use crate::distributed::{
    WORLD_FINALITY_PROOF_CLAIM_BOUNDARY_V1, WORLD_FINALITY_PROOF_HASH_DOMAIN_V1,
    WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1, WORLD_HEAD_PROOF_HASH_DOMAIN_V1,
    WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1, WORLD_STATE_RECEIPT_PROOF_HASH_DOMAIN_V1,
    WorldFinalityProofV1, WorldHeadProofV1, WorldStateReceiptProofV1,
};

/// Wire encoding supported by distributed proof verifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofWireFormat {
    Cbor,
    Json,
}

impl ProofWireFormat {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "cbor" => Ok(Self::Cbor),
            "json" => Ok(Self::Json),
            _ => Err(format!("unsupported --format: {raw}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cbor => "cbor",
            Self::Json => "json",
        }
    }
}

/// Optional caller-supplied expectations checked after contract & hash validation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProofExpectations<'a> {
    pub expect_hash: Option<&'a str>,
    pub expect_world_id: Option<&'a str>,
    pub expect_height: Option<u64>,
}

/// Validated proof envelope paired with its canonical domain-separated hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedProofEnvelope<P> {
    pub proof: P,
    pub proof_hash: String,
}

/// Unified verification contract implemented by distributed proof envelopes.
pub trait ReceiptProofVerifier: Sized + Serialize + DeserializeOwned {
    const CONTRACT_NAME: &'static str;
    const HASH_DOMAIN: &'static str;
    const CLAIM_BOUNDARY: &'static str;
    const HASH_MISMATCH_LABEL: &'static str;
    const WORLD_ID_MISMATCH_PREFIX: &'static str;
    const HEIGHT_MISMATCH_LABEL: &'static str;

    fn world_id(&self) -> &str;
    fn verified_height(&self) -> u64;
    fn validate_proof_contract(&self) -> Result<(), String>;
    fn compute_proof_hash(&self) -> Result<String, String>;

    fn decode_proof_bytes(bytes: &[u8], format: ProofWireFormat) -> Result<Self, String> {
        match format {
            ProofWireFormat::Cbor => serde_cbor::from_slice(bytes)
                .map_err(|err| format!("decode {} cbor: {err}", Self::CONTRACT_NAME)),
            ProofWireFormat::Json => serde_json::from_slice(bytes)
                .map_err(|err| format!("decode {} json: {err}", Self::CONTRACT_NAME)),
        }
    }

    fn verify_with_expectations(
        &self,
        expectations: &ProofExpectations<'_>,
    ) -> Result<String, String> {
        self.validate_proof_contract()?;
        let proof_hash = self.compute_proof_hash()?;
        if let Some(expected) = expectations.expect_hash
            && proof_hash != expected
        {
            return Err(format!(
                "{} hash mismatch: expected={expected} actual={proof_hash}",
                Self::HASH_MISMATCH_LABEL
            ));
        }
        if let Some(expected) = expectations.expect_world_id
            && self.world_id() != expected
        {
            return Err(format!(
                "{}world_id mismatch: expected={expected} actual={}",
                Self::WORLD_ID_MISMATCH_PREFIX,
                self.world_id()
            ));
        }
        if let Some(expected) = expectations.expect_height
            && self.verified_height() != expected
        {
            return Err(format!(
                "{} mismatch: expected={expected} actual={}",
                Self::HEIGHT_MISMATCH_LABEL,
                self.verified_height()
            ));
        }
        Ok(proof_hash)
    }

    fn decode_and_verify(
        bytes: &[u8],
        format: ProofWireFormat,
        expectations: &ProofExpectations<'_>,
    ) -> Result<VerifiedProofEnvelope<Self>, String> {
        let proof = Self::decode_proof_bytes(bytes, format)?;
        let proof_hash = proof.verify_with_expectations(expectations)?;
        Ok(VerifiedProofEnvelope { proof, proof_hash })
    }
}

impl ReceiptProofVerifier for WorldHeadProofV1 {
    const CONTRACT_NAME: &'static str = "WorldHeadProofV1";
    const HASH_DOMAIN: &'static str = WORLD_HEAD_PROOF_HASH_DOMAIN_V1;
    const CLAIM_BOUNDARY: &'static str = WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1;
    const HASH_MISMATCH_LABEL: &'static str = "proof";
    const WORLD_ID_MISMATCH_PREFIX: &'static str = "";
    const HEIGHT_MISMATCH_LABEL: &'static str = "height";

    fn world_id(&self) -> &str {
        self.world_id.as_str()
    }

    fn verified_height(&self) -> u64 {
        self.height
    }

    fn validate_proof_contract(&self) -> Result<(), String> {
        self.validate_contract()
    }

    fn compute_proof_hash(&self) -> Result<String, String> {
        self.proof_hash()
    }
}

impl ReceiptProofVerifier for WorldStateReceiptProofV1 {
    const CONTRACT_NAME: &'static str = "WorldStateReceiptProofV1";
    const HASH_DOMAIN: &'static str = WORLD_STATE_RECEIPT_PROOF_HASH_DOMAIN_V1;
    const CLAIM_BOUNDARY: &'static str = WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1;
    const HASH_MISMATCH_LABEL: &'static str = "state receipt proof";
    const WORLD_ID_MISMATCH_PREFIX: &'static str = "";
    const HEIGHT_MISMATCH_LABEL: &'static str = "height";

    fn world_id(&self) -> &str {
        self.world_id.as_str()
    }

    fn verified_height(&self) -> u64 {
        self.height
    }

    fn validate_proof_contract(&self) -> Result<(), String> {
        self.validate_contract()
    }

    fn compute_proof_hash(&self) -> Result<String, String> {
        self.proof_hash()
    }
}

impl ReceiptProofVerifier for WorldFinalityProofV1 {
    const CONTRACT_NAME: &'static str = "WorldFinalityProofV1";
    const HASH_DOMAIN: &'static str = WORLD_FINALITY_PROOF_HASH_DOMAIN_V1;
    const CLAIM_BOUNDARY: &'static str = WORLD_FINALITY_PROOF_CLAIM_BOUNDARY_V1;
    const HASH_MISMATCH_LABEL: &'static str = "finality proof";
    const WORLD_ID_MISMATCH_PREFIX: &'static str = "finality proof ";
    const HEIGHT_MISMATCH_LABEL: &'static str = "finality proof to_height";

    fn world_id(&self) -> &str {
        self.world_id.as_str()
    }

    fn verified_height(&self) -> u64 {
        self.to_height
    }

    fn validate_proof_contract(&self) -> Result<(), String> {
        self.validate_contract()
    }

    fn compute_proof_hash(&self) -> Result<String, String> {
        self.proof_hash()
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};

    use super::*;
    use crate::distributed::{
        BlobRef, CheckpointClosureEvidenceV1, ExecutionBindingEvidenceV1, HeadConsensusEvidenceV1,
        WIRE_ENCODING_CBOR, WORLD_FINALITY_PROOF_V1_SCHEMA, WORLD_HEAD_PROOF_V1_SCHEMA,
        WORLD_STATE_RECEIPT_NODE_HASH_DOMAIN_V1, WORLD_STATE_RECEIPT_PROOF_V1_SCHEMA, WorldBlock,
        WorldFinalityCommitmentV1, WorldFinalityValidatorV1, WorldFinalityVoteV1,
        WorldHeadAnnounce, WorldStateReceiptProofKindV1, WorldStateReceiptProofNodeV1,
        WorldStateReceiptProofSiblingSideV1, WorldStateReceiptProofStatusV1,
        WorldStateReceiptProofSubjectV1, compute_world_finality_validator_set_hash,
        compute_world_state_receipt_root, test_support::canonical_blake3_hex,
        world_finality_vote_signing_payload,
    };

    fn sample_head_proof_at(height: u64, prev_block_hash: &str) -> WorldHeadProofV1 {
        let state_root = format!("state-root-{height}");
        let action_root = format!("action-root-{height}");
        let journal_ref = format!("journal-ref-{height}");
        let snapshot_ref = format!("snapshot-ref-{height}");
        let block = WorldBlock {
            world_id: "world-a".to_string(),
            height,
            prev_block_hash: prev_block_hash.to_string(),
            action_root: action_root.clone(),
            event_root: format!("event-root-{height}"),
            state_root: state_root.clone(),
            journal_ref: journal_ref.clone(),
            snapshot_ref: snapshot_ref.clone(),
            receipts_root: format!("receipts-root-{height}"),
            proposer_id: "validator-a".to_string(),
            timestamp_ms: 1_772_467_200_000 + height as i64,
            signature: "block-signature-evidence-only".to_string(),
        };
        let block_hash = canonical_blake3_hex(&block).expect("block hash");
        WorldHeadProofV1 {
            schema_version: WORLD_HEAD_PROOF_V1_SCHEMA,
            world_id: "world-a".to_string(),
            height,
            timestamp_ms: 1_772_467_200_000 + height as i64,
            head: WorldHeadAnnounce {
                world_id: "world-a".to_string(),
                height,
                block_hash: block_hash.clone(),
                state_root: state_root.clone(),
                timestamp_ms: 1_772_467_200_000 + height as i64,
                signature: "head-signature-evidence-only".to_string(),
            },
            block,
            snapshot_manifest_ref: BlobRef {
                content_hash: snapshot_ref.clone(),
                size_bytes: 120,
                codec: WIRE_ENCODING_CBOR.to_string(),
                links: vec!["snapshot-chunk-1".to_string()],
            },
            journal_segments_ref: BlobRef {
                content_hash: journal_ref.clone(),
                size_bytes: 80,
                codec: WIRE_ENCODING_CBOR.to_string(),
                links: vec!["journal-segment-1".to_string()],
            },
            consensus: HeadConsensusEvidenceV1 {
                consensus_status: "committed".to_string(),
                proposer_id: "validator-a".to_string(),
                quorum_threshold: 2,
                validator_count: 3,
                vote_count: 2,
                approver_ids: vec!["validator-a".to_string(), "validator-b".to_string()],
                evidence_hash: format!("consensus-evidence-{height}"),
            },
            execution: ExecutionBindingEvidenceV1 {
                execution_height: height,
                node_block_hash: block_hash,
                execution_block_hash: format!("execution-block-{height}"),
                execution_state_root: state_root.clone(),
                action_root,
            },
            checkpoint: Some(CheckpointClosureEvidenceV1 {
                checkpoint_height: height,
                execution_block_hash: format!("execution-block-{height}"),
                execution_state_root: state_root.clone(),
                manifest_ref: format!("checkpoint-manifest-{height}"),
                manifest_hash: format!("checkpoint-manifest-hash-{height}"),
                pinned_refs: vec![snapshot_ref, journal_ref, state_root],
            }),
            claim_boundary: WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1.to_string(),
        }
    }

    fn sample_state_receipt_proof() -> WorldStateReceiptProofV1 {
        let mut head_proof = sample_head_proof_at(42, "prev-block-41");
        let subject = WorldStateReceiptProofSubjectV1::ResourceState {
            namespace: "inventory".to_string(),
            resource_id: "agent-1/bag".to_string(),
            value_hash: "resource-value-hash-42".to_string(),
            value_codec: WIRE_ENCODING_CBOR.to_string(),
            absence_marker_hash: String::new(),
        };
        let proof_status = WorldStateReceiptProofStatusV1::Included;
        let leaf_hash = subject.leaf_hash(proof_status).expect("leaf hash");
        let sibling_hash = canonical_blake3_hex(&(
            WORLD_STATE_RECEIPT_NODE_HASH_DOMAIN_V1,
            leaf_hash.as_str(),
            head_proof.block.state_root.as_str(),
        ))
        .expect("sibling hash");
        let proof_path = vec![WorldStateReceiptProofNodeV1 {
            sibling_hash,
            sibling_side: WorldStateReceiptProofSiblingSideV1::Right,
        }];
        let state_root =
            compute_world_state_receipt_root(leaf_hash.as_str(), proof_path.as_slice())
                .expect("state root");
        head_proof.block.state_root = state_root.clone();
        head_proof.head.state_root = state_root.clone();
        head_proof.execution.execution_state_root = state_root.clone();
        head_proof
            .checkpoint
            .as_mut()
            .expect("checkpoint")
            .execution_state_root = state_root.clone();
        head_proof.head.block_hash =
            canonical_blake3_hex(&head_proof.block).expect("updated block hash");
        head_proof.execution.node_block_hash = head_proof.head.block_hash.clone();
        let head_proof_hash = head_proof.proof_hash().expect("head proof hash");
        WorldStateReceiptProofV1 {
            schema_version: WORLD_STATE_RECEIPT_PROOF_V1_SCHEMA,
            world_id: head_proof.world_id.clone(),
            height: head_proof.height,
            head_proof,
            head_proof_hash,
            proof_kind: WorldStateReceiptProofKindV1::ResourceState,
            proof_status,
            root_hash: state_root,
            subject,
            leaf_hash,
            proof_path,
            claim_boundary: WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1.to_string(),
        }
    }

    fn sample_finality_proof() -> WorldFinalityProofV1 {
        let key_a = SigningKey::from_bytes(&[1_u8; 32]);
        let key_b = SigningKey::from_bytes(&[2_u8; 32]);
        let validators = vec![
            WorldFinalityValidatorV1 {
                validator_id: "validator-a".to_string(),
                stake_weight: 50,
                finality_signer_public_key: hex::encode(key_a.verifying_key().to_bytes()),
                activation_height: 1,
                exit_height: None,
            },
            WorldFinalityValidatorV1 {
                validator_id: "validator-b".to_string(),
                stake_weight: 50,
                finality_signer_public_key: hex::encode(key_b.verifying_key().to_bytes()),
                activation_height: 1,
                exit_height: None,
            },
        ];
        let quorum_threshold_bps = 6_667;
        let validator_set_hash = compute_world_finality_validator_set_hash(
            "valset-epoch-1",
            1,
            quorum_threshold_bps,
            validators.as_slice(),
        )
        .expect("validator set hash");
        let head = sample_head_proof_at(42, "prev-block-41");
        let mut commitment = WorldFinalityCommitmentV1 {
            height: 42,
            round_id: "round-0".to_string(),
            block_hash: head.head.block_hash.clone(),
            state_root: head.block.state_root.clone(),
            validator_set_hash: validator_set_hash.clone(),
            quorum_threshold_bps,
            votes: Vec::new(),
        };
        for (id, key) in [("validator-a", &key_a), ("validator-b", &key_b)] {
            let payload = world_finality_vote_signing_payload(
                id,
                commitment.height,
                commitment.block_hash.as_str(),
                commitment.state_root.as_str(),
                commitment.validator_set_hash.as_str(),
                commitment.round_id.as_str(),
            )
            .expect("vote payload");
            commitment.votes.push(WorldFinalityVoteV1 {
                validator_id: id.to_string(),
                height: commitment.height,
                block_hash: commitment.block_hash.clone(),
                state_root: commitment.state_root.clone(),
                signature_scheme: "ed25519".to_string(),
                signature_evidence_hash: canonical_blake3_hex(&payload).expect("evidence hash"),
                signature_hex: hex::encode(key.sign(payload.as_slice()).to_bytes()),
            });
        }
        WorldFinalityProofV1 {
            schema_version: WORLD_FINALITY_PROOF_V1_SCHEMA,
            world_id: "world-a".to_string(),
            from_height: 42,
            to_height: 42,
            trusted_anchor_height: 41,
            trusted_anchor_block_hash: "prev-block-41".to_string(),
            validator_set_id: "valset-epoch-1".to_string(),
            validator_set_activation_height: 1,
            validator_set_hash,
            validators,
            quorum_threshold_bps,
            head_proofs: vec![head],
            finality_commitments: vec![commitment],
            validator_set_transitions: Vec::new(),
            misbehavior_evidence: Vec::new(),
            claim_boundary: WORLD_FINALITY_PROOF_CLAIM_BOUNDARY_V1.to_string(),
        }
    }

    #[test]
    fn head_and_state_receipt_verifiers_roundtrip_cbor_and_json() {
        let head = sample_head_proof_at(42, "prev-block-41");
        let head_hash = head.proof_hash().expect("head hash");
        let cbor = serde_cbor::to_vec(&head).expect("encode head cbor");
        let verified_head = WorldHeadProofV1::decode_and_verify(
            cbor.as_slice(),
            ProofWireFormat::Cbor,
            &ProofExpectations {
                expect_hash: Some(head_hash.as_str()),
                expect_world_id: Some("world-a"),
                expect_height: Some(42),
            },
        )
        .expect("verify head cbor");
        assert_eq!(verified_head.proof_hash, head_hash);

        let receipt = sample_state_receipt_proof();
        let receipt_hash = receipt.proof_hash().expect("receipt hash");
        let json = serde_json::to_vec(&receipt).expect("encode receipt json");
        let verified_receipt = WorldStateReceiptProofV1::decode_and_verify(
            json.as_slice(),
            ProofWireFormat::Json,
            &ProofExpectations {
                expect_hash: Some(receipt_hash.as_str()),
                expect_world_id: Some("world-a"),
                expect_height: Some(42),
            },
        )
        .expect("verify state receipt json");
        assert_eq!(verified_receipt.proof_hash, receipt_hash);
        assert!(
            WorldStateReceiptProofV1::decode_and_verify(
                json.as_slice(),
                ProofWireFormat::Json,
                &ProofExpectations {
                    expect_hash: Some("wrong-hash"),
                    ..ProofExpectations::default()
                },
            )
            .expect_err("reject wrong receipt hash")
            .contains("state receipt proof hash mismatch")
        );
    }

    #[test]
    fn finality_verifier_preserves_label_specific_expectation_errors() {
        let finality = sample_finality_proof();
        let cbor = serde_cbor::to_vec(&finality).expect("encode finality cbor");
        assert!(
            WorldFinalityProofV1::decode_and_verify(
                cbor.as_slice(),
                ProofWireFormat::Cbor,
                &ProofExpectations {
                    expect_hash: Some("wrong-hash"),
                    ..ProofExpectations::default()
                },
            )
            .expect_err("reject wrong finality hash")
            .contains("finality proof hash mismatch")
        );
        assert!(
            WorldFinalityProofV1::decode_and_verify(
                cbor.as_slice(),
                ProofWireFormat::Cbor,
                &ProofExpectations {
                    expect_height: Some(99),
                    ..ProofExpectations::default()
                },
            )
            .expect_err("reject wrong finality to_height")
            .contains("finality proof to_height mismatch")
        );
    }
}
