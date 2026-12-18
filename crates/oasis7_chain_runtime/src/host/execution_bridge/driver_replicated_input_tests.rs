use oasis7_node::{NodeExecutionCommitContext, compute_consensus_action_root};
use oasis7_runtime::Action as RuntimeAction;
use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
use oasis7_world_service::consensus_action_payload::{
    ConsensusActionPayloadEnvelope, encode_consensus_action_payload,
};

#[test]
fn paid_simulator_catalog_matches_host_mixed_batch_and_retains_originals() {
    use super::super::world_service_cleanup_v2::RegisteredServiceIntent;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::SubmitIntentRequest;
    use oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody;
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let record = &corpus["records"][0];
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
        ConsensusActionPayloadEnvelope {
            version: 1,
            gameplay_submission_origin: None,
            auth: None,
            body: ConsensusActionPayloadBody::WorldServiceIntent {
                request: SubmitIntentRequest {
                    contract_version: 1,
                    correlation: serde_json::from_value(record["correlation"].clone()).unwrap(),
                    deadline_unix_ms: None,
                    signed_payload: serde_json::from_str(record["json"].as_str().unwrap()).unwrap(),
                },
            },
        },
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
    assert_eq!(runtime.capacity(), 1);
    assert_eq!(intents.capacity(), 1);
    // The third Simulator action is the last input. No fourth slot is needed.
    assert_eq!(simulator.capacity(), 3);
    assert!(bootstrap.is_none());
    assert_eq!(intents.len(), 1);
    let mut expected = simulator.iter();
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };
    // Compare Host decisions across the two wire formats without rewriting
    // any committed bytes. Retry using the same canonical original owners.
    {
        use oasis7_proto::memory_budget::ReservedValue;
        use oasis7_world_service::consensus_action_payload::{
            CommittedEnvelopeError, encode_paid_canonical_consensus_payload_v1,
            probe_paid_committed_envelopes_v1,
        };
        let mut producer = allowance();
        let mut encode = |value: &ConsensusActionPayloadEnvelope| {
            encode_paid_canonical_consensus_payload_v1(
                value,
                &memory,
                &mut producer,
                &mut || false,
                maximum,
            )
            .unwrap()
        };
        let mut raw: [ReservedValue<Vec<u8>>; 5] = std::array::from_fn(|i| encode(&envelopes[i]));
        {
            use super::borrowed_catalog::{Error, retain};
            use oasis7_proto::{budgeted_cbor::DecodeError, memory_budget::MemoryClass};
            let mut candidate = context.clone();
            candidate.committed_actions = raw
                .iter()
                .enumerate()
                .map(|(i, bytes)| {
                    oasis7_node::NodeConsensusAction::from_payload(
                        100 + i as u64,
                        "transport",
                        bytes.as_slice().to_vec(),
                    )
                    .unwrap()
                })
                .collect();
            candidate.action_root =
                compute_consensus_action_root(&candidate.committed_actions).unwrap();
            let baseline = memory.used();
            let attempt = |c| retain(c, &memory, &mut allowance(), &mut || false, maximum);
            let pressure = memory
                .reserve(maximum - baseline, MemoryClass::Ordinary)
                .unwrap();
            assert!(matches!(
                attempt(&candidate),
                Err(Error::Input(DecodeError::Pool(_)))
            ));
            drop(pressure);
            assert!(matches!(
                retain(&candidate, &memory, &mut allowance(), &mut || true, maximum),
                Err(Error::Input(DecodeError::Cancelled))
            ));
            assert_eq!(memory.used(), baseline);
            let batch = attempt(&candidate).unwrap();
            assert_eq!(batch.records().len(), raw.len());
            for (i, (action, record)) in batch.records().enumerate() {
                assert!(std::ptr::eq(action, &candidate.committed_actions[i]));
                assert_eq!(action.action_id, 100 + i as u64);
                assert_eq!(record.envelope(), &envelopes[i]);
            }
            let mut world =
                oasis7_runtime_host::world::new_with_state(oasis7_runtime::WorldState::default());
            let before = world.snapshot();
            let expected = oasis7_world_service::WorldIdentity {
                world_id: candidate.world_id.clone(),
                genesis_digest: "genesis".into(),
            };
            assert_eq!(
                batch.apply_cleanup(&mut world, &expected).err().as_deref(),
                Some("cleanup requires exactly one committed action")
            );
            assert_eq!(world.snapshot(), before);
            assert_eq!(memory.used(), baseline);
            candidate.committed_actions[4].payload_cbor[0] ^= 1;
            assert!(matches!(
                retain(
                    &candidate,
                    &memory,
                    &mut allowance(),
                    &mut || false,
                    maximum
                ),
                Err(Error::Input(DecodeError::Invalid))
            ));
            candidate.committed_actions[4].action_id = u64::MAX;
            assert!(matches!(
                retain(
                    &candidate,
                    &memory,
                    &mut allowance(),
                    &mut || false,
                    maximum
                ),
                Err(Error::Bootstrap)
            ));
            assert_eq!(memory.used(), baseline);
        }
        let mut budget = allowance();
        let mut check = |records: &[ReservedValue<Vec<u8>>]| {
            let baseline = memory.used();
            let result = probe_paid_committed_envelopes_v1(
                records,
                &memory,
                &mut budget,
                &mut || false,
                maximum,
            );
            assert_eq!(memory.used(), baseline);
            result
        };
        assert_eq!(
            check(&raw).unwrap(),
            super::has_simulator_or_bootstrap(&context).unwrap()
        );
        assert!(!check(&raw[1..3]).unwrap());

        let unsigned = ConsensusActionPayloadEnvelope::from_runtime_action(
            RuntimeAction::ApproveGovernanceValidatorAdmission {
                controller_account_id: "controller".into(),
                candidate_id: "candidate".into(),
            },
        );
        let bytes = encode_consensus_action_payload(&unsigned).unwrap();
        let original = std::mem::replace(&mut raw[4], encode(&unsigned));
        let mut invalid = context.clone();
        invalid.committed_actions[4] =
            oasis7_node::NodeConsensusAction::from_payload(5, "transport", bytes).unwrap();
        invalid.action_root = compute_consensus_action_root(&invalid.committed_actions).unwrap();
        let expected = super::has_simulator_or_bootstrap(&invalid).unwrap_err();
        assert!(
            matches!(check(&raw), Err(CommittedEnvelopeError::Metadata(error)) if error == expected)
        );
        raw[4] = original;
        assert!(check(&raw).unwrap());
    }
    assert_eq!(memory.used(), 0);
    let mut work = allowance();
    let retained =
        super::super::paid_batch_tests::decode_batch(&envelopes, &memory, &mut work, maximum);
    let charged = memory.used();
    let mut native = runtime.iter();
    let mut service = intents.iter();
    assert_eq!(retained.len(), context.committed_actions.len());
    for (paid, committed) in retained.iter().zip(&context.committed_actions) {
        match &paid.value().body {
            ConsensusActionPayloadBody::RuntimeAction { action } => {
                assert_eq!(action, &native.next().unwrap().0);
            }
            ConsensusActionPayloadBody::WorldServiceIntent { request } => {
                let (id, RegisteredServiceIntent::LegacyV1(host)) = service.next().unwrap() else {
                    panic!("expected a legacy scheduler intent")
                };
                assert_eq!(*id, committed.action_id);
                assert_eq!(request, host.as_ref());
                super::super::paid_batch_tests::verify_scheduler(
                    request, record, &memory, &mut work, maximum,
                );
            }
            ConsensusActionPayloadBody::SimulatorAction { action, submitter } => {
                let (host_action, host_submitter) = expected.next().unwrap();
                assert_eq!(action, host_action);
                assert_eq!(submitter, host_submitter);
                if let SimulatorAction::RegisterPowerPlant { degradation, .. } = action {
                    assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
                }
            }
            ConsensusActionPayloadBody::WorldCleanupV2 { .. } => panic!("unexpected cleanup"),
        }
        // Byte equality also distinguishes negative from positive zero.
        assert_eq!(
            encode_consensus_action_payload(paid.value()).unwrap(),
            committed.payload_cbor
        );
        assert_eq!(memory.used(), charged);
    }
    assert!(expected.next().is_none() && native.next().is_none() && service.next().is_none());
    drop(retained);
    assert_eq!(memory.used(), 0);

    let ((runtime, simulator, bootstrap, intents), mutation) =
        super::route_committed_actions::<false>(&context).unwrap();
    assert!(mutation);
    assert_eq!(
        runtime.capacity() + simulator.capacity() + intents.capacity(),
        0
    );
    assert!(bootstrap.is_none());

    let mut probe = context;
    probe
        .committed_actions
        .push(oasis7_node::NodeConsensusAction::from_payload(6, "transport", vec![0xff]).unwrap());
    probe.action_root = compute_consensus_action_root(&probe.committed_actions).unwrap();
    let error = super::decode_committed_actions(&probe).err().unwrap();
    assert!(error.contains("action_id=6"), "{error}");
    assert_eq!(
        super::has_simulator_or_bootstrap(&probe).unwrap_err(),
        error
    );

    probe.committed_actions = probe.committed_actions.drain(1..3).collect();
    probe.action_root = compute_consensus_action_root(&probe.committed_actions).unwrap();
    assert!(!super::has_simulator_or_bootstrap(&probe).unwrap());
}
