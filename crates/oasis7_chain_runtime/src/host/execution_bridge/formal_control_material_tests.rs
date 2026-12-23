//! Real initial activation, persisted parent and unsigned material only.
//! These checks never manufacture a control successor or Frozen certificate.
use super::super::super::super::{
    formal_initial::{InitialNodeBootstrapV1, InitialWorldClosure},
    formal_node_hook::FormalNodeHook,
};
use super::super::super::tests::{Endpoint, endpoint};
use super::*;
use oasis7_distfs::controlled_authority::replicated_protocol::EndpointRole;
use oasis7_node::{NodeExecutionCommitContext, NodeExecutionHook, NodeLocalExecutionContinuation};

type Hook = FormalNodeHook<FormalWriter<Endpoint, Endpoint>>;

fn original(
    anchor: &VerifiedFormalReadAnchorV1,
    commands: &[ControlProofV1],
) -> NodeLocalExecutionContinuation {
    original_frames(anchor, actions_for(anchor, commands))
}

fn original_frames(
    anchor: &VerifiedFormalReadAnchorV1,
    actions: Vec<NodeConsensusAction>,
) -> NodeLocalExecutionContinuation {
    let world_id = anchor.head().record().world.world_id.clone();
    let reserved_action_bytes = actions.iter().map(|a| a.payload_cbor.len()).sum();
    let action_root = oasis7_node::compute_consensus_action_root(&actions).unwrap();
    let predecessor = fixtures::h(81);
    let node_block_hash = blake3_hex(
        &to_cbor((
            1_u8,
            &world_id,
            1_u64,
            0_u64,
            1_u64,
            "node-a",
            &predecessor,
            &action_root,
        ))
        .unwrap(),
    );
    NodeLocalExecutionContinuation {
        schema_version: 1,
        context: NodeExecutionCommitContext {
            world_id,
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height: 1,
            slot: 0,
            epoch: 1,
            node_block_hash,
            action_root,
            committed_actions: actions,
            committed_at_unix_ms: 7,
        },
        predecessor_committed_height: 0,
        predecessor_node_block_hash: Some(predecessor),
        predecessor_execution_height: 0,
        predecessor_execution_block_hash: Some(fixtures::h(82)),
        predecessor_execution_state_root: Some(anchor.head().record().after_state_root.clone()),
        next_height: 1,
        next_slot: 1,
        reserved_action_bytes,
        approved_stake: 1,
        rejected_stake: 0,
        required_stake: 1,
        total_stake: 1,
    }
}

fn open_registered() -> (
    PathBuf,
    Hook,
    VerifiedFormalReadAnchorV1,
    [ControlProofV1; 2],
) {
    let (world, origin, commands) = registered();
    open_world(world, origin, commands)
}

fn open_world(
    world: World,
    origin: VerifiedFormalReadAnchorV1,
    commands: [ControlProofV1; 2],
) -> (
    PathBuf,
    Hook,
    VerifiedFormalReadAnchorV1,
    [ControlProofV1; 2],
) {
    let (_, mut trust, _, _) = fixtures::actual_world_initial_fixture();
    let release = ReleaseSecurityPolicy::default();
    let parent = origin.head().record();
    trust.initial_state_root = parent.after_state_root.clone();
    trust.governing_manifest_digest = parent.governing_manifest_digest.clone();
    let bootstrap = InitialNodeBootstrapV1 {
        height: 0,
        consensus_block_hash: fixtures::h(81),
        execution_block_hash: fixtures::h(82),
        execution_state_root: parent.after_state_root.clone(),
    };
    let draft = InitialWorldClosure::from_genesis_world_with_node_bootstrap(
        &world,
        &parent.world,
        &release,
        bootstrap,
    )
    .unwrap();
    let body = draft
        .activation_body(
            origin.authority().definition().clone(),
            origin.authority().policy().clone(),
        )
        .unwrap();
    let certificate = SignedInitialActivationV1 {
        signature_hex: fixtures::sign(initial_activation_signing_bytes(&body).unwrap(), 9),
        body,
    };
    let (authority, candidate) = draft
        .authorize(&certificate, &trust, &fixtures::key(4))
        .unwrap();
    let proof = fixtures::qualified_proof(
        candidate.candidate.record.clone(),
        None,
        &authority,
        None,
        None,
        4,
        5,
        6,
    );
    let anchor = VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &proof).unwrap();
    let root = directory();
    let writer = FormalWriter::open_initial(
        root.clone(),
        fixtures::key(4),
        release,
        anchor.clone(),
        candidate,
        proof,
        endpoint(&anchor, EndpointRole::Primary, false),
        endpoint(&anchor, EndpointRole::Replica, false),
    )
    .unwrap();
    (root, Hook::new(writer).unwrap(), anchor, commands)
}

#[test]
fn control_original_rebuilds_full_frozen_input_without_reserving_a_slot() {
    let (root, mut hook, anchor, commands) = open_registered();
    let first = root.join("published/00000000000000000001.cbor");
    let prior = std::fs::read(&first).unwrap();
    let input = original(&anchor, &commands);
    let result = hook.inspect_control_original(&input).unwrap();
    assert_eq!(hook.inspect_control_original(&input).unwrap(), result);
    assert_eq!(result.parent, anchor.head().head());
    assert_eq!(result.action_root, input.context.action_root);
    assert_eq!(
        result.payload_digest,
        blake3_hex(&to_cbor(&input.context.committed_actions).unwrap())
    );
    assert_ne!(
        result.after_state_root,
        anchor.head().record().after_state_root
    );
    let grant = hook
        .inspect_control_original(&original(&anchor, &commands[..1]))
        .unwrap();
    assert_ne!(grant.event_root, result.event_root);
    assert_ne!(grant.journal_root, result.journal_root);
    assert_ne!(grant.frozen_material_digest, result.frozen_material_digest);

    // The proposal hash omits this timestamp; the full Node request must not.
    let mut later = input.clone();
    later.context.committed_at_unix_ms += 1;
    let later = hook.inspect_control_original(&later).unwrap();
    assert_eq!(later.event_root, result.event_root);
    assert_eq!(later.payload_digest, result.payload_digest);
    assert_ne!(later.request_digest, result.request_digest);
    assert_ne!(
        later.runtime_manifest_digest,
        result.runtime_manifest_digest
    );
    assert_ne!(later.frozen_material_digest, result.frozen_material_digest);

    // A successful check must not turn the private command into a live one.
    assert_formal_writer_control_err(
        &hook.prepare_local_continuation(&input),
        "ordinary writer rejects controls",
    );
    assert_eq!(hook.inspect_control_original(&input).unwrap(), result);
    assert!(!root.join("pending.cbor").exists());
    assert!(!root.join("attempts").exists());
    assert_eq!(std::fs::read(&first).unwrap(), prior);
    assert_eq!(
        std::fs::read_dir(root.join("published")).unwrap().count(),
        1
    );

    std::fs::remove_file(first).unwrap();
    assert_formal_writer_control_err(
        &hook.inspect_control_original(&input),
        "missing durable predecessor",
    );
    drop(hook);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn control_original_requires_node_predecessor_counters_and_authorized_operations() {
    let (root, mut hook, anchor, commands) = open_registered();
    let input = original(&anchor, &commands);
    let mut reject = |mutate: fn(&mut NodeLocalExecutionContinuation), reason: &str| {
        let mut other = input.clone();
        mutate(&mut other);
        assert_formal_writer_control_err(&hook.inspect_control_original(&other), reason);
    };
    reject(|o| o.predecessor_node_block_hash = None, "Node predecessor");
    reject(
        |o| o.predecessor_execution_block_hash = Some(fixtures::h(33)),
        "execution predecessor",
    );
    reject(
        |o| o.predecessor_execution_state_root = None,
        "predecessor state",
    );
    reject(|o| o.context.world_id = "another-world".into(), "world");
    reject(
        |o| o.context.proposer_id = "another-node".into(),
        "proposer",
    );
    reject(|o| o.context.height += 1, "height");
    reject(|o| o.context.node_block_hash = fixtures::h(6), "block hash");
    reject(|o| o.next_slot += 1, "slot");
    reject(|o| o.approved_stake = 0, "stake");
    reject(|o| o.reserved_action_bytes -= 1, "reserved bytes");
    reject(|o| o.context.action_root = fixtures::h(7), "action root");
    reject(|o| o.context.committed_actions.reverse(), "order");
    let mut unauthorized = commands;
    unauthorized[1].fresh_issuer_signature = None;
    assert_formal_writer_control_err(
        &hook.inspect_control_original(&original(&anchor, &unauthorized)),
        "no issuer",
    );
    assert_eq!(
        hook.inspect_control_original(&input).unwrap().parent,
        anchor.head().head()
    );
    assert!(!root.join("pending.cbor").exists());
    drop(hook);
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "formal_control_restart_tests.rs"]
mod restart_tests;

#[test]
fn retained_frames_only_route_in_the_authenticated_profile() {
    use super::super::super::super::driver_replicated_input as routes;
    use oasis7_runtime::service_admission::participant_handover::transaction::retained;
    let (_, anchor, proofs) = registered();
    let identity = &anchor.head().record().world;
    let id = WorldIdentity {
        world_id: identity.world_id.clone(),
        genesis_digest: identity.genesis_digest.clone(),
    };
    let (key, bytes) = retained::encode_control(&id, &proofs[0]).unwrap();
    let action = NodeConsensusAction::from_payload(key, "relay", bytes).unwrap();
    let mut mixed = vec![action];
    let wire =
        oasis7_client_api::consensus_action_wire::RuntimePayloadProjectionV1::from_runtime_action(
            oasis7_runtime::Action::RegisterAgent {
                agent_id: "ordinary".into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
            },
        );
    mixed.push(
        NodeConsensusAction::from_payload(1, "relay", serde_cbor::to_vec(&wire).unwrap()).unwrap(),
    );
    mixed.sort_by_key(|a| a.action_id);
    let context = original_frames(&anchor, mixed).context;
    assert!(routes::has_participant_batch(&context).unwrap());
    assert!(routes::validate_profile(&context, false).is_err());
    assert!(routes::decode_committed_actions(&context).is_err());
    assert!(!routes::validate_profile(&context, true).unwrap());
    let (ordinary, simulator, bootstrap, service) =
        routes::decode_for_driver(&context, true).unwrap();
    assert_eq!(ordinary.len(), 1);
    assert!(simulator.is_empty() && bootstrap.is_none() && service.is_empty());
    let mut wrong = context;
    let action = wrong
        .committed_actions
        .iter_mut()
        .find(|a| a.action_id == key)
        .unwrap();
    action.action_id ^= 1;
    assert!(routes::validate_profile(&wrong, true).is_err());
}
