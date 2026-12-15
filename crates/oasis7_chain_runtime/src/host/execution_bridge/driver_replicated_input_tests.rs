use oasis7_node::{NodeExecutionCommitContext, compute_consensus_action_root};
use oasis7_runtime::Action as RuntimeAction;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
};

#[test]
fn paid_simulator_catalog_matches_host_mixed_batch_and_retains_originals() {
    use oasis7_client_api::consensus_action_wire::{
        ConsensusActionPayloadBody as CatalogBody, decode_paid_native_catalog_v1,
    };
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadBody, decode_paid_simulator_catalog_v1,
        encode_paid_canonical_consensus_payload_v1,
    };
    let envelopes = [
        ConsensusActionPayloadEnvelope::from_simulator_action(
            SimulatorAction::RegisterPowerPlant {
                facility_id: "plant".into(),
                location_id: "site".into(),
                owner: oasis7_simulator::ResourceOwner::Location {
                    location_id: "site".into(),
                },
                capacity_per_tick: 100,
                fuel_cost_per_pu: 1,
                maintenance_cost: 2,
                efficiency: 0.1,
                degradation: -0.0,
            },
            ActionSubmitter::System,
        ),
        ConsensusActionPayloadEnvelope::from_runtime_action(RuntimeAction::RegisterAgent {
            agent_id: "runtime".into(),
            pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
        }),
        ConsensusActionPayloadEnvelope::from_simulator_action(
            SimulatorAction::SpeakToNearby {
                agent_id: "a".into(),
                message: "hello".into(),
                target_agent_id: None,
            },
            ActionSubmitter::Agent {
                agent_id: "a".into(),
            },
        ),
        ConsensusActionPayloadEnvelope::from_simulator_action(
            SimulatorAction::MoveAgent {
                agent_id: "b".into(),
                to: "site".into(),
            },
            ActionSubmitter::Player {
                player_id: "player".into(),
            },
        ),
    ];
    let committed_actions: Vec<_> = envelopes
        .iter()
        .enumerate()
        .map(|(i, envelope)| {
            oasis7_node::NodeConsensusAction::from_payload(
                1 + i as u64,
                "transport",
                encode_consensus_action_payload(envelope).unwrap(),
            )
            .unwrap()
        })
        .collect();
    let context = NodeExecutionCommitContext {
        world_id: "w1".into(),
        node_id: "node-a".into(),
        proposer_id: "node-a".into(),
        height: 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "node-h1".into(),
        action_root: compute_consensus_action_root(&committed_actions).unwrap(),
        committed_actions,
        committed_at_unix_ms: 1000,
    };
    let (runtime, simulator, bootstrap, intents) =
        super::decode_committed_actions(&context).unwrap();
    assert_eq!(runtime.len(), 1);
    assert_eq!(simulator.len(), 3);
    assert!(bootstrap.is_none() && intents.is_empty());
    let mut expected = simulator.iter();
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let mut work = CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    let mut native = Vec::new();
    let mut simulated = Vec::new();
    let mut charged = 0;
    for (envelope, committed) in envelopes.iter().zip(&context.committed_actions) {
        let raw = encode_paid_canonical_consensus_payload_v1(
            envelope,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        if matches!(
            &envelope.body,
            ConsensusActionPayloadBody::RuntimeAction { .. }
        ) {
            let paid =
                decode_paid_native_catalog_v1(&raw, &memory, &mut work, &mut || false, maximum)
                    .unwrap();
            charged += paid.reserved_bytes();
            native.push(paid);
            // Negative control only. Routing above uses the known fixture kind.
            assert!(matches!(
                decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, maximum),
                Err(oasis7_proto::budgeted_cbor::DecodeError::Invalid)
            ));
        } else {
            let paid =
                decode_paid_simulator_catalog_v1(&raw, &memory, &mut work, &mut || false, maximum)
                    .unwrap();
            charged += paid.reserved_bytes();
            simulated.push((paid, committed));
        }
        assert_eq!(memory.used(), charged + raw.reserved_bytes());
        drop(raw);
        assert_eq!(memory.used(), charged);
    }
    assert_eq!(native.len(), runtime.len());
    for (paid, (expected_action, _, _)) in native.into_iter().zip(&runtime) {
        let CatalogBody::RuntimeAction { action } = &paid.value().body else {
            panic!("expected runtime")
        };
        assert_eq!(action, expected_action);
        charged -= paid.reserved_bytes();
        drop(paid);
        assert_eq!(memory.used(), charged);
    }
    for (paid, committed) in simulated {
        let ConsensusActionPayloadBody::SimulatorAction { action, submitter } = &paid.value().body
        else {
            panic!("expected simulator")
        };
        let (host_action, host_submitter) = expected.next().unwrap();
        assert_eq!(action, host_action);
        assert_eq!(submitter, host_submitter);
        if let SimulatorAction::RegisterPowerPlant { degradation, .. } = host_action {
            assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
        }
        // Byte equality also distinguishes negative from positive zero.
        assert_eq!(
            encode_consensus_action_payload(paid.value()).unwrap(),
            committed.payload_cbor
        );
        charged -= paid.reserved_bytes();
        drop(paid);
        assert_eq!(memory.used(), charged);
    }
    assert!(expected.next().is_none());
    assert_eq!(memory.used(), 0);
}
