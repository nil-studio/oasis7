//! Independent frozen legacy Scheduler corpus across both concrete envelopes.
use super::*;
use oasis7_client_api::consensus_action_wire::{
    ConsensusActionPayloadBody as CatalogBody, decode_paid_native_catalog_v1,
};
use oasis7_client_api::legacy_world_service::WorldServicePayloadV1;
use oasis7_client_api::world_service::{
    RequestCorrelation, SubmitIntentRequest, request_digest, signing_bytes, verify_read_request,
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{CanonicalCborStreamError, CanonicalCborWorkV1};
use serde_json::Value;

#[test]
fn frozen_legacy_scheduler_originals_survive_both_consensus_envelopes() {
    let baseline: Value = serde_json::from_str(include_str!(
        "../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let records = baseline["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    use crate::consensus_action_payload::catalog_tests;
    let memory = catalog_tests::pool();
    for record in records {
        let original = record["json"].as_str().unwrap();
        let payload: WorldServicePayloadV1 = serde_json::from_str(original).unwrap();
        let correlation: RequestCorrelation =
            serde_json::from_value(record["correlation"].clone()).unwrap();
        let request = SubmitIntentRequest {
            contract_version: 1,
            correlation,
            deadline_unix_ms: None,
            signed_payload: payload,
        };
        let envelopes = [
            ConsensusActionPayloadEnvelope {
                version: 1,
                gameplay_submission_origin: None,
                auth: None,
                body: ConsensusActionPayloadBody::WorldServiceIntent {
                    request: request.clone(),
                },
            },
            ConsensusActionPayloadEnvelope::from_runtime_action(
                runtime::Action::WorldServiceIntent {
                    request: serde_json::to_value(&request).unwrap(),
                },
            ),
        ];
        for envelope in envelopes {
            let expected = oasis7_wasm_abi::encode_canonical_cbor(&envelope).unwrap();
            let mut work = CanonicalCborWorkV1 {
                visits_remaining: 100_000_000,
                bytes_remaining: 1 << 30,
                max_depth: 64,
                max_map_keys: 4096,
                max_key_bytes: 4096,
            };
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
            // Keep the first original live while rejecting a second encoding.
            // Neither rejection may release or mutate the first owner's charge.
            let retained = paid.reserved_bytes();
            assert_eq!(memory.used(), retained);
            assert_eq!(paid.capacity(), expected.len());
            let allowance = || CanonicalCborWorkV1 {
                visits_remaining: 100_000_000,
                bytes_remaining: 1 << 30,
                max_depth: 64,
                max_map_keys: 4096,
                max_key_bytes: 4096,
            };
            let mut short_work = allowance();
            short_work.bytes_remaining -= work.bytes_remaining + 1;
            assert!(matches!(
                encode_paid_canonical_consensus_payload_v1(
                    &envelope,
                    &memory,
                    &mut short_work,
                    &mut || false,
                    expected.len(),
                ),
                Err(CanonicalCborStreamError::ResourceLimited(_))
            ));
            assert_eq!(memory.used(), retained);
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
            assert_eq!(memory.used(), retained);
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
            assert_eq!(memory.used(), retained);
            assert_eq!(paid.as_slice(), expected);
            let retry = encode_paid_canonical_consensus_payload_v1(
                &envelope,
                &memory,
                &mut allowance(),
                &mut || false,
                expected.len(),
            )
            .unwrap();
            assert_eq!(retry.as_slice(), paid.as_slice());
            assert_eq!(memory.used(), retained + retry.reserved_bytes());
            drop(retry);
            assert_eq!(memory.used(), retained);
            // Continue with the producer's remaining work and original allocation.
            // Compare both representations before releasing the typed owner.
            // The decode cap covers the typed root and children, not just wire bytes.
            let maximum = 16 << 20;
            catalog_tests::assert_refunds(&paid, &memory, &work, maximum);
            let unified = crate::consensus_action_payload::decode_paid_consensus_catalog_v1(
                &paid,
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap();
            assert_eq!(unified.value(), &envelope);
            assert_eq!(
                memory.used(),
                paid.reserved_bytes() + unified.reserved_bytes()
            );
            let baseline = memory.used();
            let before = work.bytes_remaining;
            let foreign = MemoryBudget::new(maximum, 0).unwrap();
            assert!(matches!(
                convert_paid_catalog_runtime_intent_v1(
                    &unified,
                    &foreign,
                    &mut work,
                    &mut || false,
                    maximum
                ),
                Err(RuntimeIntentConversionError::Decode(
                    oasis7_proto::budgeted_cbor::DecodeError::Memory
                ))
            ));
            assert_eq!(foreign.used(), 0);
            assert_eq!(work.bytes_remaining, before);
            let converted = convert_paid_catalog_runtime_intent_v1(
                &unified,
                &memory,
                &mut work,
                &mut || false,
                maximum,
            );
            match &envelope.body {
                ConsensusActionPayloadBody::RuntimeAction { .. } => {
                    let converted = converted.unwrap();
                    assert!(work.bytes_remaining < before);
                    assert_eq!(memory.used(), baseline + converted.reserved_bytes());
                    drop(unified);
                    assert_eq!(memory.used(), retained + converted.reserved_bytes());
                    assert!(converted.uses_budget(&memory));
                    assert_eq!(converted.value(), &request);
                }
                ConsensusActionPayloadBody::WorldServiceIntent { .. } => {
                    assert!(matches!(
                        converted,
                        Err(RuntimeIntentConversionError::Decode(
                            oasis7_proto::budgeted_cbor::DecodeError::Invalid
                        ))
                    ));
                    assert_eq!(work.bytes_remaining, before);
                    assert_eq!(memory.used(), baseline);
                    drop(unified);
                }
                _ => unreachable!(),
            }
            assert_eq!(memory.used(), paid.reserved_bytes());
            let before = work.bytes_remaining;
            let typed =
                decode_paid_native_catalog_v1(&paid, &memory, &mut work, &mut || false, maximum)
                    .unwrap();
            assert!(work.bytes_remaining < before);
            assert!(typed.uses_budget(&memory));
            assert_eq!(memory.used(), retained + typed.reserved_bytes());
            let decode_cost = before - work.bytes_remaining;
            let catalog = typed.value();
            assert_eq!(catalog.version, envelope.version);
            assert_eq!(catalog.auth, envelope.auth);
            assert_eq!(
                catalog.gameplay_submission_origin,
                envelope.gameplay_submission_origin
            );
            match (&catalog.body, &envelope.body) {
                (
                    CatalogBody::WorldServiceIntent { request: actual },
                    ConsensusActionPayloadBody::WorldServiceIntent { request: expected },
                ) => {
                    assert_eq!(actual, expected);
                    let WorldServicePayloadV1::Scheduler(signed) = &actual.signed_payload else {
                        panic!("expected typed scheduler request");
                    };
                    verify_read_request("scheduler", signed).unwrap();
                }
                (
                    CatalogBody::RuntimeAction { action: actual },
                    ConsensusActionPayloadBody::RuntimeAction { action: expected },
                ) => {
                    assert_eq!(actual, expected);
                    let baseline = memory.used();
                    let other = MemoryBudget::new(maximum, 0).unwrap();
                    assert!(matches!(
                        convert_paid_runtime_intent_v1(
                            &typed,
                            &other,
                            &mut allowance(),
                            &mut || false,
                            maximum
                        ),
                        Err(RuntimeIntentConversionError::Decode(
                            oasis7_proto::budgeted_cbor::DecodeError::Memory
                        ))
                    ));
                    assert_eq!(other.used(), 0);
                    assert!(matches!(
                        convert_paid_runtime_intent_v1(
                            &typed,
                            &memory,
                            &mut allowance(),
                            &mut || true,
                            maximum
                        ),
                        Err(RuntimeIntentConversionError::Encode(
                            CanonicalCborStreamError::Cancelled
                        ))
                    ));
                    assert_eq!(memory.used(), baseline);
                    // Occupy every unreserved byte. The conversion must not
                    // borrow against either original or fall back to JSON.
                    let blocker = memory
                        .reserve(
                            maximum - baseline,
                            oasis7_proto::memory_budget::MemoryClass::Ordinary,
                        )
                        .unwrap();
                    assert!(matches!(
                        convert_paid_runtime_intent_v1(
                            &typed,
                            &memory,
                            &mut allowance(),
                            &mut || false,
                            maximum
                        ),
                        Err(RuntimeIntentConversionError::Encode(
                            CanonicalCborStreamError::ResourceLimited(_)
                        ))
                    ));
                    assert_eq!(memory.used(), maximum);
                    assert_eq!(actual, expected);
                    drop(blocker);
                    assert_eq!(memory.used(), baseline);
                    // Retry against the same owners after pressure clears.
                    let start = work.bytes_remaining;
                    let mut polls = 0usize;
                    let converted = convert_paid_runtime_intent_v1(
                        &typed,
                        &memory,
                        &mut work,
                        &mut || {
                            polls += 1;
                            false
                        },
                        maximum,
                    )
                    .unwrap();
                    assert_eq!(converted.value(), &request);
                    assert!(converted.uses_budget(&memory));
                    assert_eq!(memory.used(), baseline + converted.reserved_bytes());
                    let WorldServicePayloadV1::Scheduler(signed) =
                        &converted.value().signed_payload
                    else {
                        panic!("expected converted scheduler")
                    };
                    verify_read_request("scheduler", signed).unwrap();
                    drop(converted);
                    assert_eq!(memory.used(), baseline);
                    // Replay up to the final cancellation check without pinning
                    // the verifier's poll count to a particular implementation.
                    assert!(polls > 0);
                    let mut replay = allowance();
                    let mut seen = 0usize;
                    assert!(matches!(
                        convert_paid_runtime_intent_v1(
                            &typed,
                            &memory,
                            &mut replay,
                            &mut || {
                                seen += 1;
                                seen >= polls
                            },
                            maximum
                        ),
                        Err(RuntimeIntentConversionError::Decode(
                            oasis7_proto::budgeted_cbor::DecodeError::Cancelled
                        ))
                    ));
                    assert_eq!(memory.used(), baseline);
                    assert_eq!(actual, expected);
                    let mut short = allowance();
                    short.bytes_remaining = start - work.bytes_remaining - 1;
                    assert!(matches!(
                        convert_paid_runtime_intent_v1(
                            &typed,
                            &memory,
                            &mut short,
                            &mut || false,
                            maximum
                        ),
                        Err(RuntimeIntentConversionError::Decode(
                            oasis7_proto::budgeted_cbor::DecodeError::Work
                        ))
                    ));
                    assert_eq!(memory.used(), baseline);
                    assert_eq!(actual, expected);
                }
                _ => panic!("catalog changed the scheduler envelope kind"),
            }
            drop(typed);
            let mut short_decode = allowance();
            short_decode.bytes_remaining = decode_cost - 1;
            assert!(matches!(
                decode_paid_native_catalog_v1(
                    &paid,
                    &memory,
                    &mut short_decode,
                    &mut || false,
                    maximum
                ),
                Err(oasis7_proto::budgeted_cbor::DecodeError::Work)
            ));
            assert_eq!(memory.used(), retained);
            assert_eq!(paid.as_slice(), expected);
            let decoded = decode_consensus_action_payload_envelope(paid.as_slice()).unwrap();
            assert_eq!(decoded, envelope);
            let restored: SubmitIntentRequest<WorldServicePayloadV1> = match decoded.body {
                ConsensusActionPayloadBody::WorldServiceIntent { request } => request,
                ConsensusActionPayloadBody::RuntimeAction {
                    action: runtime::Action::WorldServiceIntent { request },
                } => serde_json::from_value(request).unwrap(),
                _ => panic!("expected a legacy service request"),
            };
            assert_eq!(restored, request);
            assert_eq!(
                serde_json::to_string(&restored.signed_payload).unwrap(),
                original
            );
            let WorldServicePayloadV1::Scheduler(signed) = &restored.signed_payload else {
                panic!("expected scheduler fixture");
            };
            verify_read_request("scheduler", signed).unwrap();
            assert_eq!(
                hex::encode(signing_bytes("scheduler", &signed.request).unwrap()),
                record["signing_hex"]
            );
            assert_eq!(
                request_digest("intent", &restored.signed_payload).unwrap(),
                record["digest"]
            );
            drop(paid);
            assert_eq!(memory.used(), 0);
        }
    }
}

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
