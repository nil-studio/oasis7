use super::*;

#[test]
fn paid_received_package_bridge_validates_dependencies_keeps_budget_and_recovers() {
    use oasis7_bft_protocol::{
        v2::BftScopeV2,
        v3::{BftBlockHeaderV3, actions_cbor_digest_v3},
    };
    use oasis7_consensus::{
        node_consensus_action::{NodeConsensusAction, compute_consensus_action_root},
        private_actions_budget_v3::DecodeError,
        tendermint_v3::FormalBftExecutionCommitmentV1,
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    use oasis7_runtime::Action as RuntimeAction;
    use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, encode_paid_canonical_consensus_payload_v1,
    };

    let h = |n: u8| format!("{n:02x}").repeat(32);
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 16 << 20,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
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
    ];
    let actions: Vec<NodeConsensusAction> = {
        let mut work = allowance();
        envelopes
            .iter()
            .enumerate()
            .map(|(i, env)| {
                let wire = encode_paid_canonical_consensus_payload_v1(
                    env,
                    &memory,
                    &mut work,
                    &mut || false,
                    maximum,
                )
                .unwrap();
                NodeConsensusAction::from_payload(1 + i as u64, "transport", wire.to_vec()).unwrap()
            })
            .collect()
    };
    let actions_cbor = serde_cbor::to_vec(&actions).unwrap();
    let commitment = FormalBftExecutionCommitmentV1 {
        domain: "oasis7.formal.bft.execution.v1".into(),
        schema_version: 1,
        profile: "bft".into(),
        profile_version: 1,
        activation_digest: h(1),
        scope: BftScopeV2 {
            world_id: "received-paid".into(),
            chain_id: "chain".into(),
            genesis_hash: h(2),
        },
        height: 3,
        parent_commit_ref: h(3),
        parent_tick: 2,
        parent_semantic_state_root: h(4),
        authority_epoch: 1,
        active_validator_set_hash: h(5),
        schedule_policy_hash: h(6),
        manifest_hash: h(7),
        post_manifest_hash: h(7),
        action_root: compute_consensus_action_root(&actions).unwrap(),
        event_root: h(8),
        execution_state_root: h(9),
        state_root: h(10),
        projection_root: h(11),
        result_root: h(12),
        transition: None,
        transition_ref: None,
    };
    let header = BftBlockHeaderV3 {
        protocol_version: BFT_PROTOCOL_VERSION_V3,
        execution_commitment_hash: commitment.digest().unwrap(),
        actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
    };
    let valid_node = b"valid-index-node".to_vec();
    let valid_digest = blake3_hex(&valid_node);
    let package = oasis7_node::NodeBftPrivateCandidatePackageV3 {
        candidate: NodeBftPrivateCandidateV3 {
            public_value: BftHeaderValueV3 {
                header,
                execution_commitment: commitment,
            },
            actions_cbor: actions_cbor.clone(),
        },
        dependency_nodes: vec![(valid_digest, valid_node)],
    };
    let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
        pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
            .unwrap()
            .retain(bytes)
    };
    let decode_limit = 4 * actions_cbor.len();
    let run = |pkg: &oasis7_node::NodeBftPrivateCandidatePackageV3,
               raw: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
               cancel: bool| {
        retain_received_package_paid_catalog(
            pkg,
            raw,
            PaidReceivedPackagePolicy {
                memory: &memory,
                decode_work: &mut { decode_limit },
                catalog_work: &mut allowance(),
                cancel: &mut move || cancel,
                maximum,
            },
        )
    };

    // Corrupt dependency node is rejected before action decode and refunds raw bytes.
    let mut bad_deps = package.clone();
    bad_deps.dependency_nodes[0].1.push(0);
    assert!(matches!(
        run(&bad_deps, reserve_raw(&memory, actions_cbor.clone()), false),
        Err(PaidReceivedPackageError::Dependencies(_))
    ));
    assert_eq!(memory.used(), 0);

    // Mismatched wire buffer is rejected and refunds raw bytes.
    let mut wrong = actions_cbor.clone();
    wrong[0] ^= 1;
    assert!(matches!(
        run(&package, reserve_raw(&memory, wrong), false),
        Err(PaidReceivedPackageError::Binding(_))
    ));
    assert_eq!(memory.used(), 0);

    // Foreign pool is rejected cleanly without leaking either pool.
    let foreign = MemoryBudget::new(maximum, 0).unwrap();
    assert!(matches!(
        run(&package, reserve_raw(&foreign, actions_cbor.clone()), false),
        Err(PaidReceivedPackageError::Actions(DecodeError::WrongOwner))
    ));
    assert_eq!(foreign.used(), 0);
    assert_eq!(memory.used(), 0);

    // Cancellation refunds cleanly.
    assert!(matches!(
        run(&package, reserve_raw(&memory, actions_cbor.clone()), true),
        Err(PaidReceivedPackageError::Actions(DecodeError::Cancelled))
    ));
    assert_eq!(memory.used(), 0);

    // Success: drops raw bytes, retains OwnedBatch, preserves -0.0, refunds on drop.
    let raw = reserve_raw(&memory, actions_cbor);
    let raw_bytes = raw.reserved_bytes();
    let batch = run(&package, raw, false).unwrap();
    assert!(batch.uses_budget(&memory));
    assert!(memory.used() > 0 && memory.used() != raw_bytes);
    assert_eq!(batch.actions().len(), envelopes.len());
    let sim: Vec<_> = batch.simulator_actions().collect();
    assert_eq!(sim.len(), 1);
    if let SimulatorAction::RegisterPowerPlant { degradation, .. } = sim[0].1 {
        assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
    } else {
        panic!("expected RegisterPowerPlant simulator action");
    }
    drop(batch);
    assert_eq!(memory.used(), 0);
}
