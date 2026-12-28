use super::*;

#[test]
fn canonical_producer_candidate_preserves_complete_typed_payloads() {
    use crate::{
        RequestCorrelation, RequestKey, SubmitIntentRequest, WorldIdentity, WorldServicePayloadV1,
    };

    let service = SubmitIntentRequest {
        contract_version: 1,
        correlation: RequestCorrelation {
            key: RequestKey {
                world: WorldIdentity {
                    world_id: "canonical-producer-world".into(),
                    genesis_digest: "22".repeat(32),
                },
                verified_subject: "subject".into(),
                operation_domain: "producer-proof".into(),
                nonce_scope: "producer-proof".into(),
                request_id_or_nonce: "request".into(),
            },
            payload_digest: "33".repeat(32),
        },
        deadline_unix_ms: None,
        signed_payload: WorldServicePayloadV1::GameplayJson(b"{}".to_vec()),
    };
    let envelopes = [
        ConsensusActionPayloadEnvelope::from_runtime_action(runtime::Action::RegisterAgent {
            agent_id: "agent".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        }),
        ConsensusActionPayloadEnvelope::from_runtime_action(runtime::Action::WorldServiceIntent {
            request: serde_json::to_value(&service).unwrap(),
        }),
        ConsensusActionPayloadEnvelope::from_simulator_action(
            SimulatorAction::RegisterAgent {
                agent_id: "agent".into(),
                location_id: "location".into(),
            },
            ActionSubmitter::System,
        ),
        ConsensusActionPayloadEnvelope {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::WorldServiceIntent { request: service },
        },
    ];
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::{CanonicalCborStreamError, CanonicalCborWorkV1};

    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    for envelope in envelopes {
        let original = encode_consensus_action_payload(&envelope).unwrap();
        let expected = oasis7_wasm_abi::encode_canonical_cbor(&envelope).unwrap();
        let mut work = allowance();
        let paid = encode_paid_canonical_consensus_payload_v1(
            &envelope,
            &memory,
            &mut work,
            &mut || false,
            expected.len(),
        )
        .unwrap();
        assert_eq!(paid.as_slice(), expected);
        assert!(paid.uses_budget(&memory));
        assert_eq!(paid.capacity(), expected.len());
        assert_eq!(memory.used(), paid.reserved_bytes());
        let canonical = paid.as_slice();
        let mut short = allowance();
        short.bytes_remaining -= work.bytes_remaining + 1;
        assert!(matches!(
            encode_paid_canonical_consensus_payload_v1(
                &envelope,
                &memory,
                &mut short,
                &mut || false,
                expected.len(),
            ),
            Err(CanonicalCborStreamError::ResourceLimited(_))
        ));
        assert!(matches!(
            encode_paid_canonical_consensus_payload_v1(
                &envelope,
                &memory,
                &mut allowance(),
                &mut || false,
                expected.len() - 1,
            ),
            Err(CanonicalCborStreamError::ResourceLimited(_))
        ));
        assert!(matches!(
            encode_paid_canonical_consensus_payload_v1(
                &envelope,
                &memory,
                &mut allowance(),
                &mut || true,
                expected.len(),
            ),
            Err(CanonicalCborStreamError::Cancelled)
        ));
        assert_eq!(memory.used(), paid.reserved_bytes());
        assert_ne!(original.as_slice(), canonical);
        let decoded: ConsensusActionPayloadEnvelope = serde_cbor::from_slice(canonical).unwrap();
        assert_eq!(decoded, envelope);
        assert_eq!(
            decode_consensus_action_payload_envelope(canonical).unwrap(),
            envelope
        );
        assert_eq!(
            oasis7_wasm_abi::encode_canonical_cbor(&decoded)
                .unwrap()
                .as_slice(),
            canonical
        );
        // A different wire representation must not silently replace an
        // already-committed original, even when typed values match.
        assert_ne!(blake3::hash(&original), blake3::hash(canonical));
        assert_eq!(
            encode_consensus_action_payload(&envelope).unwrap(),
            original
        );
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}
