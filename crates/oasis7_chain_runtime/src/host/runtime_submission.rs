//! Runtime submissions only. Signed WorldService intent bytes bypass this module.
use oasis7_runtime::{Action, GameplaySubmissionOrigin};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionAuthEnvelope, ConsensusActionPayloadEnvelope, MainTokenActionAuthProof,
    encode_consensus_action_payload,
};

pub(super) fn encode_action(
    action: Action,
    origin: Option<GameplaySubmissionOrigin>,
) -> Result<Vec<u8>, String> {
    let envelope = match origin {
        Some(origin) => ConsensusActionPayloadEnvelope::from_recipe_submission(action, origin),
        None => ConsensusActionPayloadEnvelope::from_runtime_action(action),
    };
    encode_consensus_action_payload(&envelope)
}

pub(super) fn encode_token(
    action: Action,
    proof: MainTokenActionAuthProof,
) -> Result<Vec<u8>, String> {
    let envelope = ConsensusActionPayloadEnvelope::from_runtime_action_with_auth(
        action,
        ConsensusActionAuthEnvelope::MainTokenAction(proof),
    );
    encode_consensus_action_payload(&envelope)
}

// The submitted bytes are an immutable test oracle. Never feed a re-encoding
// back to the node or use structural decoding as authorization.
#[cfg(test)]
pub(super) fn check_canonical_submission(original: &[u8], signed_token: bool) {
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadBody, decode_paid_consensus_catalog_v1,
        encode_paid_canonical_consensus_payload_v1, verify_main_token_runtime_action_auth,
    };

    let envelope: ConsensusActionPayloadEnvelope = serde_cbor::from_slice(original).unwrap();
    const LIMIT: usize = 16 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 26,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let raw = encode_paid_canonical_consensus_payload_v1(
        &envelope,
        &memory,
        &mut work,
        &mut || false,
        LIMIT,
    )
    .unwrap();
    let decoded =
        decode_paid_consensus_catalog_v1(&raw, &memory, &mut work, &mut || false, LIMIT).unwrap();
    assert_eq!(decoded.value(), &envelope);
    assert_eq!(
        memory.used(),
        raw.reserved_bytes() + decoded.reserved_bytes()
    );
    let ConsensusActionPayloadBody::RuntimeAction { action } = &decoded.value().body else {
        panic!("expected a runtime submission");
    };
    match (&decoded.value().auth, signed_token) {
        (Some(ConsensusActionAuthEnvelope::MainTokenAction(proof)), true) => {
            verify_main_token_runtime_action_auth(action, proof).expect("original proof");
        }
        (None, false) => {}
        _ => panic!("unexpected submission proof"),
    }
    assert_eq!(
        encode_consensus_action_payload(decoded.value())
            .unwrap()
            .as_slice(),
        original
    );
    drop(decoded);
    assert_eq!(memory.used(), raw.reserved_bytes());
    drop(raw);
    assert_eq!(memory.used(), 0);
}
