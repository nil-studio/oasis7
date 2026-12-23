//! Real signatures and registered task fixtures. The test endpoints approve
//! the exact Snapshot and Journal and do not substitute a writable test flag.
use super::*;
use crate::service_admission::{
    participant::business_digest,
    participant_handover::{
        production::{retained_quote, task_fence_digest},
        transaction::retained,
    },
    participant_write::check_unversioned_agent,
};
use crate::{RuntimeCommittedTickContext, VerifiedFormalRetainedHistoryParentV1, blake3_hex};
use oasis7_agent_api::game::{
    GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN, GameTaskFenceV1,
};
use oasis7_client_api::world_service::WorldIdentity;
use oasis7_formal_fixture_support::fixtures as f;
use oasis7_formal_protocol::controlled_authority::{formal::*, replicated_protocol::ArtifactRole};
use std::sync::Arc;

#[derive(Clone, Default)]
struct Nodes(std::collections::BTreeMap<String, Vec<u8>>);

impl business_index::BusinessIndexNodeReader for Nodes {
    fn read_node(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.0.get(key).cloned())
    }
}

fn identity() -> WorldIdentity {
    WorldIdentity {
        world_id: "world".into(),
        genesis_digest: f::h(8),
    }
}

fn prepared() -> (World, ControlIntentV1, GameTaskFenceV1) {
    let mut world = World::new();
    world.initialize_empty_formal_history().unwrap();
    let snapshot = world.snapshot_with_chain_resource_context(
        crate::ChainResourceDerivationContext {
            world_id: "world",
            chain_id: "chain",
            genesis_ref: Some(&f::h(8)),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: 0,
        },
        "fixture",
        "fixture",
    );
    world.chain_resource_manifest = snapshot.chain_resource_manifest;
    world.latest_chain_resource_delta = snapshot.latest_chain_resource_delta;
    world
        .bind_cognition_runtime("world", "main", 0, None, "pending", 0)
        .unwrap();
    let mut policy = policy();
    policy.genesis_digest = f::h(8);
    world
        .install_private_participant_fixture_policy(policy.clone())
        .unwrap();
    let (owner, admission) = request("account", "register");
    let mut owner = owner.request;
    owner.genesis_digest = f::h(8);
    let mut admission = admission.request;
    admission.genesis_digest = f::h(8);
    admission.business_digest = business_digest(&owner).unwrap();
    let key = account_key(&owner).unwrap();
    let receipt = world
        .apply_participant_registration(
            &sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, owner, &f::h(OWNER)).unwrap(),
            &sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN, admission, &f::h(ISSUER))
                .unwrap(),
            "main",
            0,
        )
        .unwrap();
    let fence = crate::formal_read_fixtures::participant_production::setup(&mut world, &key);
    let grant = ControlIntentV1 {
        account_key: key,
        policy_digest: policy_digest(&policy).unwrap(),
        binding_digest: binding_digest(&receipt).unwrap(),
        branch_id: "main".into(),
        reorg_epoch: 0,
        operation_id: "authorize".into(),
        expected_generation: 0,
        valid_from_tick: 0,
        valid_until_tick: 8,
        change: ControlChangeV1::Grant(ProductionGrantV1 {
            approval: ApprovalV1::AuthenticatedDevice,
            task_id: fence.task_id.clone(),
            max_batches: 3,
            valid_from: 0,
            valid_until: 40,
        }),
    };
    (world, grant, fence)
}

fn anchor(world: &World) -> VerifiedFormalReadAnchorV1 {
    let (certificate, authority, proof, _) = f::initial_with_profile(2);
    let trust = InitialActivationTrustV1 {
        issuer_public_key: f::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let origin = VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &proof).unwrap();
    let frozen = f::frozen(&authority, origin.head(), None);
    advance(world, &origin, frozen)
}

fn advance(
    world: &World,
    origin: &VerifiedFormalReadAnchorV1,
    frozen: FormalFrozenCertificateV1,
) -> VerifiedFormalReadAnchorV1 {
    let authority = origin.authority().clone();
    let mut record = f::execution(&authority, &frozen);
    record.artifact_roots.insert(
        ArtifactRole::ExecutionManifest,
        record.runtime_manifest_digest.clone(),
    );
    record.after_state_root =
        blake3_hex(&oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).unwrap());
    record
        .artifact_roots
        .insert(ArtifactRole::Snapshot, record.after_state_root.clone());
    record.artifact_roots.insert(
        ArtifactRole::Journal,
        blake3_hex(&oasis7_world_state::codec::journal_cbor(world.journal()).unwrap()),
    );
    let proof = f::proof(
        record,
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        Some(frozen),
        4,
        5,
        6,
    );
    let head = verify_formal_qualified(&proof, &authority, Some(origin.head()), None).unwrap();
    origin.after_verified_commit(authority, head).unwrap()
}

struct Run {
    nodes: Nodes,
    head: VerifiedFormalReadAnchorV1,
}

fn restart(run: &Run, world: &World) -> World {
    let bytes = oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).unwrap();
    let parent = VerifiedFormalRetainedHistoryParentV1::verify(&run.head, &bytes).unwrap();
    World::from_verified_formal_snapshot(
        oasis7_world_state::codec::snapshot_from_cbor(&bytes).unwrap(),
        world.journal().clone(),
        parent,
        Arc::new(run.nodes.clone()),
    )
    .unwrap()
}

#[derive(serde::Serialize)]
struct Action {
    action_id: u64,
    submitter_player_id: String,
    payload_cbor: Vec<u8>,
    payload_hash: String,
}

fn frozen(
    parent: &VerifiedFormalReadAnchorV1,
    frame: (u64, Vec<u8>),
    tick: &RuntimeCommittedTickContext,
) -> (retained::Batch, FormalFrozenCertificateV1) {
    let actions = vec![Action {
        action_id: frame.0,
        submitter_player_id: "relay".into(),
        payload_hash: blake3_hex(&frame.1),
        payload_cbor: frame.1,
    }];
    let manifest = serde_cbor::to_vec(&serde_json::json!({"continuation":{"context":{
        "height":tick.height,"slot":tick.slot,"epoch":tick.epoch,
        "node_id":tick.authority_node_id,"world_id":"world",
        "node_block_hash":tick.node_block_hash,"action_root":tick.action_root,
        "committed_at_unix_ms":tick.committed_at_unix_ms,"committed_actions":actions
    }}}))
    .unwrap();
    let mut cert = f::frozen(parent.authority(), parent.head(), None);
    let body = &mut cert.reservation.body;
    body.request_digest = blake3_hex(&manifest);
    body.runtime_manifest_digest = blake3_hex(&manifest);
    body.payload_digest = blake3_hex(&serde_cbor::to_vec(&actions).unwrap());
    cert.reservation.signature_hex = f::sign(frozen_signing_bytes(body).unwrap(), 4);
    for (receipt, seed) in [(&mut cert.primary, 5), (&mut cert.replica, 6)] {
        receipt.body.reservation_id = body.reservation_id().unwrap();
        receipt.signature_hex = f::sign(frozen_receipt_signing_bytes(&receipt.body).unwrap(), seed);
    }
    let verify = |cert: &FormalFrozenCertificateV1, bytes: &[u8]| {
        retained::Batch::verify(parent.authority(), parent.head(), cert, bytes)
    };
    let mut unsigned = cert.clone();
    unsigned.replica.signature_hex.clear();
    assert_participant_retained_err(
        &verify(&unsigned, &manifest),
        "verify(&unsigned, &manifest)",
    );
    assert_participant_retained_err(
        &verify(&cert, &manifest[..manifest.len() - 1]),
        "verify(&cert, &manifest[..manifest.len() - 1])",
    );
    (verify(&cert, &manifest).unwrap(), cert)
}

#[inline(never)]
fn execute(run: &mut Run, world: &World, frame: (u64, Vec<u8>), expected: usize) -> World {
    assert_eq!(retained::recognizes(frame.0, &frame.1), Ok(true));
    assert_participant_retained_err(
        &retained::recognizes(frame.0 ^ 1, &frame.1),
        "retained::recognizes(frame.0 ^ 1, &frame.1)",
    );
    let tick = RuntimeCommittedTickContext {
        height: world.state().time + 1,
        slot: world.state().time + 1,
        epoch: 0,
        node_block_hash: f::h(90),
        action_root: f::h(91),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: 10,
    };
    let (batch, certificate) = frozen(&run.head, frame, &tick);
    let request = &certificate.reservation.body.request_digest;
    let mut next = world.clone();
    let evidence = batch.begin(&mut next, &tick).unwrap();
    next.finish_formal_administrative_tick(&tick).unwrap();
    assert_eq!(next.journal().len(), world.journal().len() + expected);
    let full = next.journal().clone();
    retained::check_output(world, &next, &full, request, Some(&evidence)).unwrap();
    assert_participant_retained_err(
        &retained::check_output(world, &next, &full, &f::h(61), Some(&evidence)),
        "retained::check_output(world, &next, &full, &f::h(61), Some(&evidence))",
    );
    if expected != 0 {
        assert_participant_retained_err(
            &retained::check_output(world, &next, &full, request, None),
            "retained::check_output(world, &next, &full, request, None)",
        );
        let mut truncated = full.clone();
        truncated.events.pop();
        assert_participant_retained_err(
            &retained::check_output(world, &next, &truncated, request, Some(&evidence)),
            "retained::check_output(world, &next, &truncated, request, Some(&evide...",
        );
    }
    persist(run, next, certificate)
}

fn persist(run: &mut Run, mut next: World, certificate: FormalFrozenCertificateV1) -> World {
    let plan = next.prepare_formal_retention_candidate().unwrap();
    next.apply_formal_retention_plan(&plan).unwrap();
    if let Some(delta) = plan.delta {
        for write in delta.node_writes {
            run.nodes.0.insert(write.digest, write.bytes);
        }
    }
    run.head = advance(&next, &run.head, certificate);
    restart(run, &next)
}

#[test]
fn retained_handover_and_production_survive_qualified_restart_and_retry() {
    std::thread::Builder::new()
        .name("retained-participant".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(check_restart)
        .unwrap()
        .join()
        .unwrap();
}

fn check_restart() {
    let (world, grant, fence) = prepared();
    let mut run = Run {
        head: anchor(&world),
        nodes: Nodes::default(),
    };
    let mut world = restart(&run, &world);
    let frame = |proof: &ControlProofV1| retained::encode_control(&identity(), proof).unwrap();
    let authorize = signed(OWNER_GRANT, &grant, OWNER);
    let accept = approved(&takeover(&grant, B, "device", 0), B);
    world = execute(&mut run, &world, frame(&authorize), 1);
    let mut bad = accept.clone();
    bad.fresh_issuer_signature = None;
    world = execute(&mut run, &world, frame(&bad), 0);
    assert!(check_unversioned_agent(&world, &fence.agent_id).is_ok());
    world = execute(&mut run, &world, frame(&accept), 1);
    assert_participant_retained_err(
        &check_unversioned_agent(&world, &fence.agent_id),
        "check_unversioned_agent(&world, &fence.agent_id)",
    );
    assert_participant_retained_err(
        &World::from_snapshot(world.snapshot(), world.journal().clone()),
        "World::from_snapshot(world.snapshot(), world.journal().clone())",
    );
    world = execute(&mut run, &world, frame(&accept), 0);
    let mut trial = ControlSimulation::new(&world, &grant.account_key).unwrap();
    assert_eq!(
        trial.apply(&accept),
        Ok(Preview::Replayed(ControlOutcomeV1 {
            committed_tick: 3,
            generation: 1,
            cumulative_batches: 0,
        }))
    );
    let mut intent = ProductionIntentV1 {
        control: ControlIntentV1 {
            operation_id: "manual-smelt".into(),
            expected_generation: 1,
            change: ControlChangeV1::Consume {
                grant_id: grant.operation_id.clone(),
                device: device(B),
                task_id: fence.task_id.clone(),
                batches: 1,
            },
            ..grant.clone()
        },
        factory_id: "foundry".into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        agent_id: fence.agent_id.clone(),
        task_fence_digest: task_fence_digest(&fence).unwrap(),
        quote_digest: [0; 32],
    };
    let quote = sign_read_request(DEVICE_PRODUCTION_QUOTE, intent.clone(), &f::h(B)).unwrap();
    let (event, digest) = world.quote_participant_production(&quote).unwrap();
    assert_eq!(retained_quote(&event, world.state().time).unwrap(), digest);
    assert_participant_retained_err(
        &retained_quote(&event, world.state().time + 1),
        "retained_quote(&event, world.state().time + 1)",
    );
    intent.quote_digest = digest;
    let proof = sign_read_request(DEVICE_PRODUCTION, intent, &f::h(B)).unwrap();
    let start = retained::encode_production(&identity(), &proof).unwrap();
    world = execute(&mut run, &world, start.clone(), 2);
    let last = world.journal().events.last().unwrap().clone();
    assert_eq!(retained_quote(&last.body, last.time).unwrap(), digest);
    world = execute(&mut run, &world, start, 0);
    assert_eq!(
        world
            .preview_participant_production(&proof)
            .unwrap()
            .decision(),
        Preview::Replayed(ControlOutcomeV1 {
            committed_tick: 5,
            generation: 1,
            cumulative_batches: 1
        })
    );
    world = execute(&mut run, &world, frame(&revoke(&grant, 1)), 1);
    assert_participant_retained_err(
        &check_unversioned_agent(&world, &fence.agent_id),
        "check_unversioned_agent(&world, &fence.agent_id)",
    );
    assert_eq!(
        world.capability_revocation_state().participant_controls[&grant.account_key].generation(),
        2
    );

    // Commit more than the detached writer's entire supported lifetime.
    // Every operation is newly signed and every restart verifies a new head.
    for index in 0..17 {
        let fresh = ControlIntentV1 {
            expected_generation: 2,
            operation_id: format!("renew-{index}"),
            valid_from_tick: world.state().time,
            valid_until_tick: world.state().time + 5,
            ..grant.clone()
        };
        world = execute(
            &mut run,
            &world,
            frame(&signed(OWNER_GRANT, &fresh, OWNER)),
            1,
        );
    }
    assert!(run.head.head().record().position > 16);
    // Exercise the actual archive planner and the tick-to-era locator,
    // including a restart after a second sparse update on the first root.
    for round in 0..2 {
        let agent_id = format!("page-{round}");
        world.submit_action(crate::Action::RegisterAgent {
            agent_id: agent_id.clone(),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
        for index in 0..if round == 0 { 300 } else { 32 } {
            world.submit_action(crate::Action::MoveAgent {
                agent_id: agent_id.clone(),
                to: oasis7_agent_api::world_action::GeoPos::new(index % 2, 0, 0),
            });
        }
        world.step().unwrap();
        assert!(world.journal().len() > 256);
        let cert = f::frozen(run.head.authority(), run.head.head(), None);
        world = persist(&mut run, world, cert);
        assert!(world.journal().len() <= 256);
        assert!(!world.journal().events.contains(&last));
        assert_eq!(
            world
                .read_retained_tick_journal_event(last.time, last.id)
                .unwrap()
                .as_ref(),
            Some(&last)
        );
        assert!(matches!(
            world
                .preview_participant_production(&proof)
                .unwrap()
                .decision(),
            Preview::Replayed(ControlOutcomeV1 {
                committed_tick: 5,
                cumulative_batches: 1,
                ..
            })
        ));
    }
}

fn assert_participant_retained_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
