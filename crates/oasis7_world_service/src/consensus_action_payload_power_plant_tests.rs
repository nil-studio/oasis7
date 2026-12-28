use super::*;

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
