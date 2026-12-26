use std::fs;
use std::path::Path;

use crate::oasis7_world_head_proof_samples::{canonical_blake3_hex, sample_world_head_proof};
use oasis7_proto::distributed::{
    ProofExpectations, ProofWireFormat, ReceiptProofVerifier, WIRE_ENCODING_CBOR,
    WORLD_STATE_RECEIPT_NODE_HASH_DOMAIN_V1, WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1,
    WORLD_STATE_RECEIPT_PROOF_HASH_DOMAIN_V1, WORLD_STATE_RECEIPT_PROOF_V1_SCHEMA,
    WorldStateReceiptProofKindV1, WorldStateReceiptProofNodeV1,
    WorldStateReceiptProofSiblingSideV1, WorldStateReceiptProofStatusV1,
    WorldStateReceiptProofSubjectV1, WorldStateReceiptProofV1, compute_world_state_receipt_root,
};
use serde_json::json;

pub(crate) fn write_sample_state_receipt_json(path: &Path) -> Result<serde_json::Value, String> {
    let proof = sample_world_state_receipt_proof();
    let bytes = serde_json::to_vec_pretty(&proof)
        .map_err(|err| format!("encode sample state receipt proof json: {err}"))?;
    super::oasis7_world_head_proof_samples::write_bytes_atomic_with_label(
        path,
        &bytes,
        "sample state receipt proof",
    )?;
    Ok(json!({
        "schema_version": "oasis7.world_state_receipt_proof_verifier_fixture.v1",
        "status": "sample_written",
        "proof_path": path,
        "proof_contract": "WorldStateReceiptProofV1",
        "proof_hash": proof.proof_hash()?,
        "head_proof_hash": proof.head_proof_hash,
        "world_id": proof.world_id,
        "height": proof.height,
        "proof_kind": proof.proof_kind,
        "proof_status": proof.proof_status,
        "root_hash": proof.root_hash,
    }))
}

pub(crate) fn verify_state_receipt_proof_path(
    path: &Path,
    format: ProofWireFormat,
    expectations: &ProofExpectations<'_>,
    proof_ref: Option<String>,
) -> Result<serde_json::Value, String> {
    let bytes = fs::read(path)
        .map_err(|err| format!("read state receipt proof {}: {err}", path.display()))?;
    let verified =
        WorldStateReceiptProofV1::decode_and_verify(bytes.as_slice(), format, expectations)?;
    let (proof, proof_hash) = (verified.proof, verified.proof_hash);
    Ok(json!({
        "schema_version": "oasis7.world_state_receipt_proof_verifier.v1",
        "status": "pass",
        "proof_contract": "WorldStateReceiptProofV1",
        "hash_domain": WORLD_STATE_RECEIPT_PROOF_HASH_DOMAIN_V1,
        "claim_boundary": WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1,
        "proof_hash": proof_hash,
        "proof_ref": proof_ref.unwrap_or_default(),
        "head_proof_hash": proof.head_proof_hash,
        "world_id": proof.world_id,
        "height": proof.height,
        "proof_kind": proof.proof_kind,
        "proof_status": proof.proof_status,
        "subject": proof.subject,
        "root_hash": proof.root_hash,
        "leaf_hash": proof.leaf_hash,
        "proof_path_nodes": proof.proof_path.len(),
        "head": {
            "block_hash": proof.head_proof.head.block_hash,
            "state_root": proof.head_proof.block.state_root,
            "receipts_root": proof.head_proof.block.receipts_root
        },
        "does_not_claim": [
            "mainnet-grade finality",
            "full light client",
            "validator-set finality",
            "DA sampling",
            "multi-client consensus equivalence",
            "live runtime arbitrary state proof availability"
        ]
    }))
}

pub(crate) fn sample_world_state_receipt_proof() -> WorldStateReceiptProofV1 {
    let mut head_proof = sample_world_head_proof();
    let subject = WorldStateReceiptProofSubjectV1::ResourceState {
        namespace: "inventory".to_string(),
        resource_id: "agent-1/bag".to_string(),
        value_hash: "resource-value-hash-42".to_string(),
        value_codec: WIRE_ENCODING_CBOR.to_string(),
        absence_marker_hash: String::new(),
    };
    let proof_status = WorldStateReceiptProofStatusV1::Included;
    let leaf_hash = subject.leaf_hash(proof_status).expect("leaf hash");
    let proof_path =
        sample_state_receipt_path(head_proof.block.state_root.as_str(), leaf_hash.as_str());
    let state_root = compute_world_state_receipt_root(leaf_hash.as_str(), proof_path.as_slice())
        .expect("state root");
    head_proof.block.state_root = state_root.clone();
    head_proof.head.state_root = state_root.clone();
    head_proof.execution.execution_state_root = state_root.clone();
    head_proof
        .checkpoint
        .as_mut()
        .expect("checkpoint")
        .execution_state_root = state_root.clone();
    head_proof.head.block_hash = canonical_blake3_hex(&head_proof.block);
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

fn sample_state_receipt_path(
    root_seed: &str,
    leaf_hash: &str,
) -> Vec<WorldStateReceiptProofNodeV1> {
    let sibling_hash = canonical_blake3_hex(&(
        WORLD_STATE_RECEIPT_NODE_HASH_DOMAIN_V1,
        leaf_hash,
        root_seed,
    ));
    vec![WorldStateReceiptProofNodeV1 {
        sibling_hash,
        sibling_side: WorldStateReceiptProofSiblingSideV1::Right,
    }]
}
