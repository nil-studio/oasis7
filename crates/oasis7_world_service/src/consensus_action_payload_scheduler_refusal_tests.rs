use super::*;
use oasis7_client_api::consensus_action_wire::decode_paid_native_catalog_v1;
use oasis7_client_api::legacy_world_service::WorldServicePayloadV1;
use oasis7_client_api::world_service::SubmitIntentRequest;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use serde_json::Value;

#[test]
fn typed_scheduler_refusal_releases_scratch_and_preserves_public_json() {
    use oasis7_proto::budgeted_cbor::DecodeError;
    let corpus: Value = serde_json::from_str(include_str!(
        "../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let record = &corpus["records"][0];
    let valid = serde_json::to_value(SubmitIntentRequest {
        contract_version: 1,
        correlation: serde_json::from_value(record["correlation"].clone()).unwrap(),
        deadline_unix_ms: None,
        signed_payload: serde_json::from_str::<WorldServicePayloadV1>(
            record["json"].as_str().unwrap(),
        )
        .unwrap(),
    })
    .unwrap();
    let mut unknown = valid.clone();
    unknown["signed_payload"]["payload"]["request"]["unexpected_field"] = Value::Bool(true);
    let mut malformed = valid.clone();
    malformed["signed_payload"]["payload"]["request"]["agent_id"] = Value::Bool(false);

    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    for request in [unknown, malformed] {
        let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(
            runtime::Action::WorldServiceIntent { request },
        );
        let mut work = CanonicalCborWorkV1 {
            visits_remaining: 100_000_000,
            bytes_remaining: 1 << 30,
            max_depth: 64,
            max_map_keys: 4096,
            max_key_bytes: 4096,
        };
        let raw = encode_paid_canonical_consensus_payload_v1(
            &envelope,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        let source =
            decode_paid_native_catalog_v1(&raw, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        let baseline = raw.reserved_bytes() + source.reserved_bytes();
        for _ in 0..2 {
            let before = work.bytes_remaining;
            assert!(matches!(
                convert_paid_runtime_intent_v1(&source, &memory, &mut work, &mut || false, maximum),
                Err(RuntimeIntentConversionError::Decode(DecodeError::Invalid))
            ));
            assert!(work.bytes_remaining < before);
            assert_eq!(memory.used(), baseline);
            assert_eq!(
                oasis7_wasm_abi::encode_canonical_cbor(source.value()).unwrap(),
                raw.as_slice()
            );
        }
        drop(source);
        assert_eq!(memory.used(), raw.reserved_bytes());

        // The Host admits public JSON before converting the nested request.
        // Keep a valid prefix live while the second conversion fails.
        let first = ConsensusActionPayloadEnvelope::from_runtime_action(
            runtime::Action::WorldServiceIntent {
                request: valid.clone(),
            },
        );
        let prefix = encode_paid_canonical_consensus_payload_v1(
            &first,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        let inputs = [prefix, raw];
        let original_bytes = memory.used();
        assert!(
            !probe_paid_consensus_batch_for_simulator_v1(
                &inputs[..1],
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap()
        );
        assert_eq!(memory.used(), original_bytes);
        assert!(matches!(
            probe_paid_consensus_batch_for_simulator_v1(
                &inputs,
                &memory,
                &mut work,
                &mut || false,
                maximum,
            ),
            Err(RuntimeIntentConversionError::Decode(DecodeError::Invalid))
        ));
        assert_eq!(memory.used(), original_bytes);
        let batch =
            decode_paid_consensus_batch_v1(&inputs, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        let retained = convert_paid_catalog_runtime_intent_v1(
            &batch[0],
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        let baseline = memory.used();
        let before = work.bytes_remaining;
        assert!(matches!(
            convert_paid_catalog_runtime_intent_v1(
                &batch[1],
                &memory,
                &mut work,
                &mut || false,
                maximum,
            ),
            Err(RuntimeIntentConversionError::Decode(DecodeError::Invalid))
        ));
        assert!(work.bytes_remaining < before);
        assert_eq!(memory.used(), baseline);
        assert_eq!(batch[1].value(), &envelope);
        drop(batch);
        drop(inputs);
        assert_eq!(memory.used(), retained.reserved_bytes());
        assert_eq!(serde_json::to_value(retained.value()).unwrap(), valid);
        drop(retained);

        assert_eq!(memory.used(), 0);
    }
}
