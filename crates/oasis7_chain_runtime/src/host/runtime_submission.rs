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

pub(crate) fn next_submit_action_id(
    counter: &std::sync::atomic::AtomicU64,
    label: &str,
) -> Result<u64, String> {
    let action_id = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if action_id == 0 {
        return Err(format!("{label} action id allocator exhausted"));
    }
    Ok(action_id)
}

pub(crate) fn write_submit_json_response<T: serde::Serialize>(
    stream: &mut std::net::TcpStream,
    status_code: u16,
    payload: &T,
    label: &str,
    head_only: bool,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(payload)
        .map_err(|err| format!("failed to encode {label}: {err}"))?;
    super::write_json_response(stream, status_code, body.as_slice(), head_only)
        .map_err(|err| format!("failed to write {label}: {err}"))
}

// The submitted bytes are an immutable test oracle. Never feed a re-encoding
// back to the node or use structural decoding as authorization.
#[cfg(test)]
pub(super) fn check_canonical_submission(original: &[u8], signed_token: bool) {
    check_submission(original, signed_token, None);
}

#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(super) fn check_with_controller(original: &[u8], config: oasis7_node::NodeConfig) {
    check_submission(original, true, Some(config));
}

#[cfg(test)]
fn check_submission(
    original: &[u8],
    signed_token: bool,
    controller: Option<oasis7_node::NodeConfig>,
) {
    use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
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
    if signed_token {
        let default_config = || NodeConfig::new("host-proof", "world", NodeRole::Observer).unwrap();
        let threshold = controller.is_some();
        let mut config = controller.unwrap_or_else(default_config);
        let node = NodeRuntime::new_with_memory_budget(config.clone(), memory.clone());
        let held = raw.reserved_bytes();
        let pressure = memory.reserve(LIMIT - held, MemoryClass::Ordinary).unwrap();
        assert_eq!(
            node.check_paid_main_token_for_test(&raw, &mut work, &mut || false),
            Err("decode")
        );
        assert_eq!(memory.used(), LIMIT);
        drop(pressure);
        assert!(
            node.check_paid_main_token_for_test(&raw, &mut work, &mut || true)
                .is_err()
        );
        assert_eq!(memory.used(), held);
        node.check_paid_main_token_for_test(&raw, &mut work, &mut || false)
            .unwrap();
        assert_eq!(memory.used(), held);

        let entry = node
            .pending_main_token_for_test(&raw, &mut work, &mut || false)
            .unwrap();
        assert!(entry.uses_budget(&memory));
        assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
        entry.validate().unwrap();
        assert_eq!(memory.used(), held + entry.reserved_bytes());
        drop(entry);
        assert_eq!(memory.used(), held);

        if threshold {
            config
                .main_token_controller_binding
                .genesis_controller_account_id = "other".into();
            let wrong = NodeRuntime::new_with_memory_budget(config, memory.clone());
            assert_eq!(
                wrong.check_paid_main_token_for_test(&raw, &mut work, &mut || false),
                Err("policy")
            );
            assert_eq!(memory.used(), held);
        }

        // Keep the signed action and encoding valid while changing one hex digit.
        let mut altered = envelope;
        let Some(ConsensusActionAuthEnvelope::MainTokenAction(proof)) = &mut altered.auth else {
            panic!("expected token proof");
        };
        let signature = match &mut proof.signature {
            Some(single) => single,
            None => &mut proof.participant_signatures[0].signature,
        };
        let last = signature.pop().unwrap();
        signature.push(if last == '0' { '1' } else { '0' });
        let invalid = encode_paid_canonical_consensus_payload_v1(
            &altered,
            &memory,
            &mut work,
            &mut || false,
            LIMIT,
        )
        .unwrap();
        assert_eq!(
            node.check_paid_main_token_for_test(&invalid, &mut work, &mut || false),
            Err("proof")
        );
        drop(invalid);
        assert_eq!(memory.used(), held);
        node.check_paid_main_token_for_test(&raw, &mut work, &mut || false)
            .unwrap();
    }
    drop(raw);
    assert_eq!(memory.used(), 0);
}
