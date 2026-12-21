//! Actual Runtime mutation fixture; local qualified-parent trust, no deployment.
use super::*;
use oasis7_agent_api::game::*;
use oasis7_client_api::world_service::{
    CommitRef, ExecutionBinding, SignedReadRequest, WorldIdentity, sign_read_request,
};
use oasis7_runtime::{
    Action, SchedulerPolicyV1, World, WorldState, service_admission as admission,
};

struct Empty;
impl oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader
    for Empty
{
    fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

pub(crate) struct CleanupFixtureIdentity<'a> {
    pub(crate) world_id: &'a str,
    pub(crate) chain_id: &'a str,
    pub(crate) genesis_digest: &'a str,
    pub(crate) runtime_manifest_hash: &'a str,
    pub(crate) governance_manifest_hash: &'a str,
}

pub(super) fn pin(world: &World) -> CommitRef {
    let snapshot = world.snapshot();
    let binding = world.current_cognition_runtime_binding().unwrap();
    let header = &world.latest_tick_consensus_record().unwrap().block.header;
    CommitRef {
        world: WorldIdentity {
            world_id: "world".into(),
            genesis_digest: "fixture".into(),
        },
        binding: ExecutionBinding {
            provider_world_id: binding.world_id,
            branch_id: binding.branch_id,
            finality_ref: oasis7_client_api::world_service::request_digest(
                "finality",
                &(
                    binding.finality_epoch,
                    binding.finality_status,
                    binding.finality_block_hash,
                ),
            )
            .unwrap(),
            reorg_generation: binding.reorg_epoch,
            governing_manifest_ref: binding.runtime_manifest_hash.to_string(),
            authority_generation: world
                .capability_revocation_state()
                .authority_records
                .values()
                .map(|record| record.governance_epoch)
                .max()
                .unwrap_or(0),
            permission_generation: world.capability_revocation_state().epoch,
        },
        position: header.chain_height.unwrap(),
        execution_block_hash: header.node_block_hash.clone().unwrap(),
        state_root_ref: blake3::hash(&oasis7_world_state::codec::snapshot_cbor(&snapshot).unwrap())
            .to_hex()
            .to_string(),
    }
}

pub(crate) fn verified_parent_for_snapshot(
    snapshot_cbor: &[u8],
) -> oasis7_runtime::VerifiedFormalRetainedHistoryParentV1 {
    use oasis7_formal_fixture_support::fixtures;
    use oasis7_formal_protocol::controlled_authority::formal::{
        CanonicalRecordV1, FormalCompletionBranchV1, FormalRecordKindV1, InitialActivationTrustV1,
        VerifiedFormalReadAnchorV1, initial_activation_input_bytes,
        initial_activation_signing_bytes, verify_initial_activation,
    };
    use oasis7_formal_protocol::controlled_authority::replicated_protocol::ArtifactRole;

    let snapshot_root = blake3::hash(snapshot_cbor).to_hex().to_string();
    let (mut certificate, _, _, _) = fixtures::initial_with_profile(2);
    certificate.body.initial_state_root = snapshot_root.clone();
    certificate
        .body
        .artifact_roots
        .insert(ArtifactRole::Snapshot, snapshot_root.clone());
    certificate.signature_hex = fixtures::sign(
        initial_activation_signing_bytes(&certificate.body).unwrap(),
        9,
    );
    let trust = InitialActivationTrustV1 {
        issuer_public_key: fixtures::public(9),
        world: certificate.body.authority.world.clone(),
        initial_state_root: certificate.body.initial_state_root.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        recovery_policy_digest: certificate.body.recovery_policy.digest().unwrap(),
    };
    let authority = verify_initial_activation(&certificate, &trust).unwrap();
    let input = blake3::hash(&initial_activation_input_bytes(&certificate).unwrap())
        .to_hex()
        .to_string();
    let mut roots = certificate.body.artifact_roots.clone();
    roots.insert(ArtifactRole::Input, input.clone());
    let record = CanonicalRecordV1 {
        schema_version: 1,
        durable_set_transition_digest: None,
        kind: FormalRecordKindV1::InitialActivation,
        world: authority.definition().world.clone(),
        position: 1,
        parent_record_id: authority
            .definition()
            .world
            .genesis_head()
            .unwrap()
            .record_id,
        original_authority_id: authority.authority_id().unwrap(),
        original_epoch: 1,
        activation_ref: authority.activation_ref().to_owned(),
        request_digest: fixtures::h(51),
        payload_digest: input,
        frozen_reservation_id: None,
        runtime_manifest_digest: certificate.body.runtime_manifest_digest.clone(),
        governing_manifest_digest: certificate.body.governing_manifest_digest.clone(),
        execution_policy_digest: certificate.body.execution_policy_digest.clone(),
        before_state_root: snapshot_root.clone(),
        after_state_root: snapshot_root,
        action_root: fixtures::h(52),
        event_root: fixtures::h(53),
        result_root: fixtures::h(54),
        projection_root: fixtures::h(55),
        artifact_roots: roots,
        handoff: None,
    };
    let proof = fixtures::proof(
        record,
        &authority,
        FormalCompletionBranchV1::Normal,
        None,
        None,
        4,
        5,
        6,
    );
    let anchor = VerifiedFormalReadAnchorV1::from_initial(&certificate, &trust, &proof).unwrap();
    oasis7_runtime::VerifiedFormalRetainedHistoryParentV1::verify(&anchor, snapshot_cbor).unwrap()
}

pub(crate) fn begin(world: &mut World, at: i64) -> oasis7_runtime::RuntimeCommittedTickContext {
    let snapshot = world.snapshot();
    let bytes = oasis7_world_state::codec::snapshot_cbor(&snapshot).unwrap();
    let parent = verified_parent_for_snapshot(&bytes);
    world
        .attach_verified_formal_history(parent, std::sync::Arc::new(Empty))
        .unwrap();
    let context = oasis7_runtime::RuntimeCommittedTickContext {
        height: world.state().time.max(4) + 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "aa".repeat(32),
        action_root: "bb".repeat(32),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: at,
    };
    world.begin_formal_execution_tick(&context).unwrap();
    context
}

fn envelope(
    world: WorldIdentity,
    payload: admission::WorldServicePayloadV1,
) -> admission::SubmitIntentRequest<admission::WorldServicePayloadV1> {
    admission::SubmitIntentRequest {
        contract_version: 1,
        correlation: admission::derive_correlation(world, &payload).unwrap(),
        signed_payload: payload,
        deadline_unix_ms: None,
    }
}

fn record(
    world: &mut World,
    request: admission::SubmitIntentRequest<admission::WorldServicePayloadV1>,
    receipt: serde_json::Value,
    height: u64,
) {
    world
        .record_world_service_result(admission::CanonicalIntentResultV1 {
            request,
            receipt,
            action_id: height,
            committed_height: height,
            rejected: None,
        })
        .unwrap();
}

pub(crate) fn build_cleanup_fixture(
    id: CleanupFixtureIdentity<'_>,
) -> (World, SignedReadRequest<GameTaskRevokeAndCloseV2>, String) {
    let world_identity = WorldIdentity {
        world_id: id.world_id.into(),
        genesis_digest: id.genesis_digest.into(),
    };
    let private = "11".repeat(32);
    let public = sign_read_request("key", (), &private)
        .unwrap()
        .subject_public_key;
    let mut world = World::new_with_state(WorldState::default())
        .try_with_cognition_scheduler(
            SchedulerPolicyV1 {
                schema_version: SchedulerPolicyV1::SCHEMA_VERSION.into(),
                max_total_wakes_per_tick: 1,
                max_wakes_per_agent_per_tick: 1,
                aging_after_ticks: 1,
                max_starvation_ticks: 1,
                initial_priority: 0,
                comparator: SchedulerPolicyV1::COMPARATOR.into(),
                service_order: SchedulerPolicyV1::SERVICE_ORDER.into(),
            },
            1,
        )
        .unwrap();
    let snapshot = world.snapshot_with_chain_resource_context(
        oasis7_runtime::ChainResourceDerivationContext {
            world_id: id.world_id,
            chain_id: id.chain_id,
            genesis_ref: Some(id.genesis_digest),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: 0,
        },
        id.runtime_manifest_hash,
        id.governance_manifest_hash,
    );
    world = World::from_snapshot(snapshot, world.journal().clone()).unwrap();
    world.initialize_empty_formal_history().unwrap();
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "agent".into(),
        player_id: "owner".into(),
        public_key: Some(public),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity("agent", "owner", 1)
        .unwrap();
    world
        .bind_cognition_runtime(id.world_id, "main", 0, None, "pending", 0)
        .unwrap();
    let create = envelope(
        world_identity.clone(),
        admission::WorldServicePayloadV1::GameTaskCreate(
            sign_read_request(
                GAME_TASK_CREATE_DOMAIN,
                GameTaskCreateV1 {
                    api_rev: 1,
                    client_operation_id: "create".into(),
                    world_id: id.world_id.into(),
                    genesis_digest: id.genesis_digest.into(),
                    branch_id: "main".into(),
                    reorg_epoch: DecimalU64(0),
                    agent_id: "agent".into(),
                    owner_binding: "owner".into(),
                    owner_generation: DecimalU64(1),
                },
                &private,
            )
            .unwrap(),
        ),
    );
    let receipt = admission::game_task::prepare_create(&world, &create, []).unwrap();
    record(&mut world, create, receipt, 1);
    let initial = admission::game_task::current_control(&world, "agent")
        .unwrap()
        .unwrap();
    let goal = GameGoalPublishV1 {
        api_rev: 1,
        world_id: initial.world_id.clone(),
        genesis_digest: initial.genesis_digest.clone(),
        task_id: initial.task_id.clone(),
        agent_id: initial.agent_id.clone(),
        owner_public_key: initial.owner_public_key.clone(),
        owner_binding: initial.owner_binding.clone(),
        owner_generation: initial.owner_generation,
        branch_id: initial.branch_id.clone(),
        reorg_epoch: initial.reorg_epoch,
        expected_task_revision: initial.task_revision,
        expected_latest_goal_revision: initial.latest_goal_revision,
        goal_revision: DecimalU64(1),
        client_operation_id: "goal".into(),
        prepare_operation_id: "prepare".into(),
        goal_ref: "33".repeat(32),
    };
    let publish = envelope(
        world_identity.clone(),
        admission::WorldServicePayloadV1::GameGoalPublish(
            sign_read_request(GAME_GOAL_PUBLISH_DOMAIN, goal, &private).unwrap(),
        ),
    );
    let receipt = admission::game_task::prepare_publish(&world, &publish, [], 2).unwrap();
    record(&mut world, publish, receipt, 2);
    let delegate = sign_read_request("key", (), &"22".repeat(32))
        .unwrap()
        .subject_public_key;
    world
        .apply_agent_signer_delegation(
            &sign_read_request(
                "delegation",
                admission::AgentSignerDelegationChangeV1 {
                    world_id: id.world_id.into(),
                    branch_id: "main".into(),
                    agent_id: "agent".into(),
                    owner_binding: "owner".into(),
                    agent_identity_generation: 1,
                    generation: 1,
                    delegate_public_key: delegate.clone(),
                    revoked: false,
                    nonce: 1,
                },
                &private,
            )
            .unwrap(),
        )
        .unwrap();
    let before_bind = admission::game_task::current_control(&world, "agent")
        .unwrap()
        .unwrap();
    let bind = envelope(
        world_identity,
        admission::WorldServicePayloadV1::GameExecutorControl(
            sign_read_request(
                GAME_EXECUTOR_CONTROL_DOMAIN,
                GameExecutorControlV1 {
                    api_rev: 1,
                    client_operation_id: "bind".into(),
                    fence: GameTaskFenceV1::from_control(&before_bind),
                    operation: GameExecutorOperationV1::Bind {
                        executor_id: "executor".into(),
                        executor_public_key: delegate.clone(),
                        delegation_generation: DecimalU64(1),
                    },
                },
                &private,
            )
            .unwrap(),
        ),
    );
    let receipt = admission::game_task::prepare_executor_control(&world, &bind, []).unwrap();
    record(&mut world, bind, receipt, 3);
    let fence = GameTaskFenceV1::from_control(
        &admission::game_task::current_control(&world, "agent")
            .unwrap()
            .unwrap(),
    );
    let original = sign_read_request(
        GAME_TASK_CLEANUP_DOMAIN_V2,
        GameTaskRevokeAndCloseV2 {
            api_revision: 2,
            client_operation_id: "close".into(),
            custody_account_id: "account".into(),
            termination_plan_digest: "44".repeat(32),
            permitted_branches: GameTaskCloseConditionsV2 {
                exact_initial_active: fence,
                own_stop_intent: None,
            },
            signer_public_key: delegate,
            signer_generation: DecimalU64(1),
            signer_nonce: DecimalU64(1),
            revoke_generation: DecimalU64(2),
            revoke_nonce: DecimalU64(2),
            cleanup_until_ms: DecimalU64(5000),
        },
        &private,
    )
    .unwrap();
    (world, original, private)
}

pub(super) fn fixture() -> (World, TaskCleanupLookupV2, String) {
    let (world, original, private) = build_cleanup_fixture(CleanupFixtureIdentity {
        world_id: "world",
        chain_id: "fixture-chain",
        genesis_digest: "fixture",
        runtime_manifest_hash: "fixture",
        governance_manifest_hash: "fixture",
    });
    let request = TaskCleanupLookupV2 {
        api_revision: 2,
        observation_nonce: "55".repeat(32),
        submitted: TaskCleanupSubmitV2 {
            api_revision: 2,
            expected_world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "fixture".into(),
            },
            original,
        },
    };
    (world, request, private)
}
