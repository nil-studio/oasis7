use super::*;

#[test]
fn committed_recipe_origin_envelope_legacy_bytes_and_malformed_fail_closed() {
    let action = runtime::Action::RegisterAgent {
        agent_id: "a".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    };
    let envelope = ConsensusActionPayloadEnvelope::from_runtime_action(action.clone());
    let encoded = encode_consensus_action_payload(&envelope).unwrap();
    let value: serde_cbor::Value = serde_cbor::from_slice(&encoded).unwrap();
    let serde_cbor::Value::Map(mut map) = value else {
        panic!("envelope map")
    };
    assert!(!map.contains_key(&serde_cbor::Value::Text(
        "gameplay_submission_origin".into()
    )));
    assert_eq!(
        decode_consensus_action_payload_envelope(&encoded).unwrap(),
        envelope
    );
    let old = serde_cbor::to_vec(&action).unwrap();
    assert_eq!(
        decode_consensus_action_payload(&old).unwrap(),
        envelope.body
    );
    map.insert(
        serde_cbor::Value::Text("gameplay_submission_origin".into()),
        serde_cbor::Value::Text("malformed".into()),
    );
    let mut null_map = map.clone();
    null_map.insert(
        serde_cbor::Value::Text("gameplay_submission_origin".into()),
        serde_cbor::Value::Null,
    );
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(&serde_cbor::to_vec(&null_map).unwrap()),
        "decode_consensus_action_payload_envelope(&serde_cbor::to_vec(&null_map).",
    );
    let malformed = serde_cbor::to_vec(&map).unwrap();
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(&malformed),
        "decode_consensus_action_payload_envelope(&malformed)",
    );
    // A hybrid valid legacy action cannot hide a recognized malformed origin.
    let serde_cbor::Value::Map(mut legacy_map) = serde_cbor::from_slice(&old).unwrap() else {
        panic!("legacy map")
    };
    legacy_map.extend(map);
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(&serde_cbor::to_vec(&legacy_map).unwrap()),
        "decode_consensus_action_payload_envelope(&serde_cbor::to_vec(&legacy_map",
    );
}

#[test]
fn committed_recipe_origin_rejects_non_recipe_and_unknown_metadata() {
    let mut envelope =
        ConsensusActionPayloadEnvelope::from_runtime_action(runtime::Action::RegisterAgent {
            agent_id: "a".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
    envelope.version = 2;
    envelope.gameplay_submission_origin = Some(runtime::GameplaySubmissionOrigin {
        verified_player_id: "browser-player".into(),
        public_key: "a".repeat(64),
        auth_nonce: 7,
        hosted_registration_nonce: None,
        requester_agent_id: "builder-a".into(),
        factory_id: "factory.test".into(),
        recipe_id: "recipe.test".into(),
    });
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(
            &encode_consensus_action_payload(&envelope).unwrap(),
        ),
        "decode_consensus_action_payload_envelope( &encode_consensus_action_paylo",
    );
    let mut raw = serde_json::to_value(&envelope).unwrap();
    raw["gameplay_submission_origin"]["unknown_field"] = serde_json::json!(1);
    assert_consensus_payload_origin_err(
        serde_json::from_value::<ConsensusActionPayloadEnvelope>(raw),
        "serde_json::from_value::<ConsensusActionPayloadEnvelope>(raw)",
    );
}

#[test]
fn committed_recipe_origin_version_two_is_explicit_and_legacy_one_bytes_unchanged() {
    let action = runtime::Action::ScheduleRecipe {
        requester_agent_id: "builder-a".into(),
        factory_id: "factory.test".into(),
        recipe_id: "recipe.test".into(),
        plan: oasis7_agent_api::RecipeExecutionPlan::accepted(1, vec![], vec![], vec![], 0, 1),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let origin = runtime::GameplaySubmissionOrigin {
        verified_player_id: "browser-player".into(),
        public_key: "a".repeat(64),
        auth_nonce: 7,
        hosted_registration_nonce: None,
        requester_agent_id: "builder-a".into(),
        factory_id: "factory.test".into(),
        recipe_id: "recipe.test".into(),
    };
    let mut envelope =
        ConsensusActionPayloadEnvelope::from_recipe_submission(action.clone(), origin);
    let bytes = encode_consensus_action_payload(&envelope).unwrap();
    assert_eq!(
        decode_consensus_action_payload_envelope(&bytes)
            .unwrap()
            .version,
        2
    );
    // The legacy decoder explicitly rejects every non-v1 envelope before execution.
    fn legacy_v1_decode(bytes: &[u8]) -> Result<ConsensusActionPayloadEnvelope, String> {
        let envelope: ConsensusActionPayloadEnvelope =
            serde_cbor::from_slice(bytes).map_err(|e| e.to_string())?;
        if envelope.version != 1 {
            return Err("unsupported consensus payload envelope version".into());
        }
        Ok(envelope)
    }
    assert!(
        legacy_v1_decode(&bytes)
            .unwrap_err()
            .contains("unsupported")
    );
    envelope.version = 1;
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(
            &encode_consensus_action_payload(&envelope).unwrap(),
        ),
        "decode_consensus_action_payload_envelope( &encode_consensus_action_paylo",
    );
    envelope.version = 2;
    envelope.gameplay_submission_origin = None;
    assert_consensus_payload_origin_err(
        decode_consensus_action_payload_envelope(
            &encode_consensus_action_payload(&envelope).unwrap(),
        ),
        "decode_consensus_action_payload_envelope( &encode_consensus_action_paylo",
    );
    #[derive(Serialize)]
    struct LegacyEnvelope<'a> {
        version: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        auth: Option<&'a ConsensusActionAuthEnvelope>,
        body: &'a ConsensusActionPayloadBody,
    }
    let legacy = ConsensusActionPayloadEnvelope::from_runtime_action(action);
    assert_eq!(
        encode_consensus_action_payload(&legacy).unwrap(),
        serde_cbor::to_vec(&LegacyEnvelope {
            version: 1,
            auth: None,
            body: &legacy.body
        })
        .unwrap()
    );
}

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

#[test]
fn simulator_power_plant_canonical_producer_preserves_float_bits_and_submitter() {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use oasis7_wasm_abi::{CanonicalCborStreamError, CanonicalCborWorkV1};

    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    // Include half-width, single-width, double-width and signed zero.
    for (efficiency, degradation) in [
        (0.5_f64, 0.25_f64),
        (f64::from(0.1_f32), 0.1_f64),
        (1.0_f64, -0.0_f64),
    ] {
        for submitter in [
            ActionSubmitter::System,
            ActionSubmitter::Agent {
                agent_id: "agent".into(),
            },
            ActionSubmitter::Player {
                player_id: "player".into(),
            },
        ] {
            for owner in [
                oasis7_simulator::ResourceOwner::Location {
                    location_id: "location".into(),
                },
                oasis7_simulator::ResourceOwner::Agent {
                    agent_id: "owner".into(),
                },
            ] {
                let envelope = ConsensusActionPayloadEnvelope::from_simulator_action(
                    SimulatorAction::RegisterPowerPlant {
                        facility_id: "plant".into(),
                        location_id: "location".into(),
                        owner,
                        capacity_per_tick: 100,
                        fuel_cost_per_pu: 1,
                        maintenance_cost: 2,
                        efficiency,
                        degradation,
                    },
                    submitter.clone(),
                );
                let original = encode_consensus_action_payload(&envelope).unwrap();
                let expected = oasis7_wasm_abi::encode_canonical_cbor(&envelope).unwrap();
                let mut work = CanonicalCborWorkV1 {
                    visits_remaining: 1_000_000,
                    bytes_remaining: 16 << 20,
                    max_depth: 64,
                    max_map_keys: 256,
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
                // A second original must compete with the first one in the same
                // pool, even when the Simulator payload and its floats are valid.
                let retained = paid.reserved_bytes();
                assert_eq!(memory.used(), retained);
                assert_eq!(paid.capacity(), expected.len());
                let blocker = memory
                    .reserve((16 << 20) - retained, MemoryClass::Ordinary)
                    .unwrap();
                let allowance = || CanonicalCborWorkV1 {
                    visits_remaining: 1_000_000,
                    bytes_remaining: 16 << 20,
                    max_depth: 64,
                    max_map_keys: 256,
                    max_key_bytes: 4096,
                };
                assert!(matches!(
                    encode_paid_canonical_consensus_payload_v1(
                        &envelope,
                        &memory,
                        &mut allowance(),
                        &mut || false,
                        expected.len(),
                    ),
                    Err(CanonicalCborStreamError::ResourceLimited(_))
                ));
                assert_eq!(memory.used(), 16 << 20);
                assert_eq!(paid.as_slice(), expected);
                use oasis7_proto::budgeted_cbor::DecodeError;
                assert!(matches!(
                    decode_paid_simulator_power_plant_v1(
                        &paid,
                        &memory,
                        &mut allowance(),
                        &mut || false,
                        16 << 20
                    ),
                    Err(DecodeError::Pool(_))
                ));
                drop(blocker);
                let before = work.bytes_remaining;
                let typed = decode_paid_simulator_power_plant_v1(
                    &paid,
                    &memory,
                    &mut work,
                    &mut || false,
                    16 << 20,
                )
                .unwrap();
                assert_eq!(typed.value(), &envelope);
                assert!(typed.uses_budget(&memory));
                assert_eq!(memory.used(), retained + typed.reserved_bytes());
                let ConsensusActionPayloadBody::SimulatorAction {
                    action:
                        SimulatorAction::RegisterPowerPlant {
                            efficiency: e,
                            degradation: d,
                            ..
                        },
                    ..
                } = &typed.value().body
                else {
                    panic!("expected paid plant")
                };
                assert_eq!(e.to_bits(), efficiency.to_bits());
                assert_eq!(d.to_bits(), degradation.to_bits());
                drop(typed);
                assert_eq!(memory.used(), retained);
                let mut short = allowance();
                short.bytes_remaining = before - work.bytes_remaining - 1;
                assert!(matches!(
                    decode_paid_simulator_power_plant_v1(
                        &paid,
                        &memory,
                        &mut short,
                        &mut || false,
                        16 << 20
                    ),
                    Err(DecodeError::Work)
                ));
                assert!(matches!(
                    decode_paid_simulator_power_plant_v1(
                        &paid,
                        &memory,
                        &mut allowance(),
                        &mut || true,
                        16 << 20
                    ),
                    Err(DecodeError::Cancelled)
                ));
                assert_eq!(paid.as_slice(), expected);
                assert_eq!(memory.used(), retained);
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
                for bytes in [original.as_slice(), paid.as_slice()] {
                    let decoded = decode_consensus_action_payload_envelope(bytes).unwrap();
                    assert_eq!(decoded, envelope);
                    let ConsensusActionPayloadBody::SimulatorAction {
                        action:
                            SimulatorAction::RegisterPowerPlant {
                                efficiency: actual_efficiency,
                                degradation: actual_degradation,
                                ..
                            },
                        ..
                    } = decoded.body
                    else {
                        panic!("expected simulator power plant");
                    };
                    assert_eq!(actual_efficiency.to_bits(), efficiency.to_bits());
                    assert_eq!(actual_degradation.to_bits(), degradation.to_bits());
                }
                drop(paid);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn paid_plant_rejects_other_actions_and_foreign_raw_owners() {
    use oasis7_proto::{budgeted_cbor::DecodeError, memory_budget::MemoryBudget};
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(1 << 20, 0).unwrap();
    let envelope = ConsensusActionPayloadEnvelope::from_simulator_action(
        SimulatorAction::RegisterAgent {
            agent_id: "a".into(),
            location_id: "loc".into(),
        },
        ActionSubmitter::System,
    );
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let raw = encode_paid_canonical_consensus_payload_v1(
        &envelope,
        &memory,
        &mut work,
        &mut || false,
        1 << 20,
    )
    .unwrap();
    for (pool, expected_foreign) in [(&foreign, true), (&memory, false)] {
        let result =
            decode_paid_simulator_power_plant_v1(&raw, pool, &mut work, &mut || false, 1 << 20);
        if expected_foreign {
            assert!(matches!(result, Err(DecodeError::Memory)));
        } else {
            assert!(matches!(result, Err(DecodeError::Invalid)));
        }
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), raw.reserved_bytes());
    }
    drop(raw);
    assert_eq!(memory.used(), 0);
}

#[allow(dead_code)]
fn assert_consensus_payload_origin_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected consensus action payload origin rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
