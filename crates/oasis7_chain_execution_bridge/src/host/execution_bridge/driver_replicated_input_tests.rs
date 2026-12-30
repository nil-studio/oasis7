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
            let mut world = oasis7_runtime_world_host::world::new_with_state(
                oasis7_runtime::WorldState::default(),
            );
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

#[test]
fn paid_owned_actions_keep_budget_after_raw_wire_drop_and_recover_on_failure() {
    use super::borrowed_catalog::{Error, action_vec_bytes, retain_paid_actions};
    use oasis7_proto::{
        budgeted_cbor::DecodeError,
        memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
    };
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::encode_paid_canonical_consensus_payload_v1;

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
            SimulatorAction::MoveAgent {
                agent_id: "b".into(),
                to: "site".into(),
            },
            ActionSubmitter::Player {
                player_id: "player".into(),
            },
        ),
    ];

    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    };

    let build_paid_actions = |pool: &MemoryBudget, delta: isize| {
        let mut producer = allowance();
        let raw: Vec<ReservedValue<Vec<u8>>> = envelopes
            .iter()
            .map(|env| {
                encode_paid_canonical_consensus_payload_v1(
                    env,
                    pool,
                    &mut producer,
                    &mut || false,
                    maximum,
                )
                .unwrap()
            })
            .collect();
        let raw_used = pool.used();
        assert!(raw_used > 0);
        let actions: Vec<oasis7_node::NodeConsensusAction> = raw
            .iter()
            .enumerate()
            .map(|(i, bytes)| {
                oasis7_node::NodeConsensusAction::from_payload(
                    200 + i as u64,
                    "transport",
                    bytes.as_slice().to_vec(),
                )
                .unwrap()
            })
            .collect();
        let required = action_vec_bytes(&actions, &mut allowance(), &mut || false).unwrap();
        let charge_bytes = required.checked_add_signed(delta).unwrap();
        let paid = pool
            .reserve(charge_bytes, MemoryClass::Ordinary)
            .unwrap()
            .retain(actions);
        // Drop the raw wire buffers while keeping the decoded action vector paid.
        drop(raw);
        (paid, required)
    };

    // Foreign budget must be rejected without touching the target pool.
    let foreign = MemoryBudget::new(maximum, 0).unwrap();
    let (foreign_paid, _) = build_paid_actions(&foreign, 0);
    assert!(matches!(
        retain_paid_actions(
            foreign_paid,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum
        ),
        Err(Error::Input(DecodeError::Memory))
    ));
    assert_eq!(foreign.used(), 0);
    assert_eq!(memory.used(), 0);

    // Under-reserved action vector must be rejected and fully refunded.
    let (under_paid, _) = build_paid_actions(&memory, -1);
    assert!(matches!(
        retain_paid_actions(
            under_paid,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum
        ),
        Err(Error::Input(DecodeError::Memory))
    ));
    assert_eq!(memory.used(), 0);

    // Atomic pool shortfall (1 byte short of transient views) must fail and refund everything.
    let (shortfall_paid, required) = build_paid_actions(&memory, 0);
    assert_eq!(memory.used(), required);
    let transient = shortfall_paid.len() * std::mem::size_of::<ReservedValue<&Vec<u8>>>()
        + shortfall_paid
            .iter()
            .map(|a| a.payload_cbor.capacity())
            .sum::<usize>();
    let pressure = memory
        .reserve(maximum - required - transient + 1, MemoryClass::Ordinary)
        .unwrap();
    assert!(matches!(
        retain_paid_actions(
            shortfall_paid,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum
        ),
        Err(Error::Input(DecodeError::Pool(_)))
    ));
    drop(pressure);
    assert_eq!(memory.used(), 0);

    // Cancellation during validation must refund both transient views and the owned action vector.
    let (cancel_paid, required) = build_paid_actions(&memory, 0);
    assert_eq!(memory.used(), required);
    let mut polls = 0usize;
    assert!(matches!(
        retain_paid_actions(
            cancel_paid,
            &memory,
            &mut allowance(),
            &mut || {
                polls += 1;
                polls >= 6
            },
            maximum
        ),
        Err(Error::Input(DecodeError::Cancelled))
    ));
    assert_eq!(memory.used(), 0);

    // Tampered payload hash must fail and release the owned action vector.
    let (mut invalid_raw_actions, _) = {
        let mut producer = allowance();
        let raw: Vec<ReservedValue<Vec<u8>>> = envelopes
            .iter()
            .map(|env| {
                encode_paid_canonical_consensus_payload_v1(
                    env,
                    &memory,
                    &mut producer,
                    &mut || false,
                    maximum,
                )
                .unwrap()
            })
            .collect();
        let mut actions: Vec<oasis7_node::NodeConsensusAction> = raw
            .iter()
            .enumerate()
            .map(|(i, bytes)| {
                oasis7_node::NodeConsensusAction::from_payload(
                    200 + i as u64,
                    "transport",
                    bytes.as_slice().to_vec(),
                )
                .unwrap()
            })
            .collect();
        actions[2].payload_cbor[0] ^= 1;
        drop(raw);
        let req = action_vec_bytes(&actions, &mut allowance(), &mut || false).unwrap();
        (actions, req)
    };
    let invalid_req =
        action_vec_bytes(&invalid_raw_actions, &mut allowance(), &mut || false).unwrap();
    let invalid_paid = memory
        .reserve(invalid_req, MemoryClass::Ordinary)
        .unwrap()
        .retain(std::mem::take(&mut invalid_raw_actions));
    assert!(matches!(
        retain_paid_actions(
            invalid_paid,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum
        ),
        Err(Error::Input(DecodeError::Invalid))
    ));
    assert_eq!(memory.used(), 0);

    // Success path: raw wire bytes are already dropped, action vector stays covered,
    // transient views are released, and Simulator routes preserve exact values including -0.0.
    let (paid, required) = build_paid_actions(&memory, 0);
    assert_eq!(memory.used(), required);
    let batch =
        retain_paid_actions(paid, &memory, &mut allowance(), &mut || false, maximum).unwrap();
    assert!(batch.uses_budget(&memory));
    assert_eq!(batch.actions().len(), envelopes.len());
    assert_eq!(batch.records().len(), envelopes.len());
    assert!(memory.used() > required);
    for (i, (action, record)) in batch.records().enumerate() {
        assert_eq!(action.action_id, 200 + i as u64);
        assert_eq!(record.envelope(), &envelopes[i]);
    }
    let sim: Vec<_> = batch.simulator_actions().collect();
    assert_eq!(sim.len(), 2);
    assert_eq!(sim[0].0.action_id, 200);
    if let SimulatorAction::RegisterPowerPlant { degradation, .. } = sim[0].1 {
        assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
    } else {
        panic!("expected RegisterPowerPlant simulator action");
    }
    assert_eq!(sim[1].0.action_id, 202);
    assert_eq!(
        sim[1].2,
        &ActionSubmitter::Player {
            player_id: "player".into()
        }
    );
    drop(batch);
    assert_eq!(memory.used(), 0);
}
