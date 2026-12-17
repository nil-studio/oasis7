//! Signed active task history through the retained Node -> Host -> Runtime boundary.
use super::super::super::{
    driver_replicated_input::borrowed_catalog::retain,
    world_service_execution::{apply_intents, finalize_intents},
};
use super::*;
use oasis7_agent_api::game::*;
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalWorldIdentityV1, business_index::BusinessIndexNodeReader,
};
use oasis7_runtime::{RuntimeCommittedTickContext, VerifiedFormalRetainedHistoryParentV1, World};
use oasis7_world_service::{
    consensus_action_payload::encode_paid_direct_cleanup_v2, task_cleanup_v2::TaskCleanupSubmitV2,
};
struct Empty;
impl BusinessIndexNodeReader for Empty {
    fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

fn qualify(world: &mut World, id: &WorldIdentity) {
    let bytes = oasis7_world_state::codec::snapshot_cbor(&world.snapshot()).unwrap();
    let anchor = oasis7_formal_fixture_support::snapshot::build_anchor_for_snapshot(
        &bytes,
        FormalWorldIdentityV1 {
            world_id: id.world_id.clone(),
            chain_id: "chain".into(),
            genesis_digest: id.genesis_digest.clone(),
        },
        1,
    );
    let parent = VerifiedFormalRetainedHistoryParentV1::verify(&anchor, &bytes).unwrap();
    world
        .attach_verified_formal_history(parent, std::sync::Arc::new(Empty))
        .unwrap();
}

fn context(height: u64, bytes: Vec<u8>) -> NodeExecutionCommitContext {
    let actions = vec![NodeConsensusAction::from_payload(height, "node-a", bytes).unwrap()];
    NodeExecutionCommitContext {
        world_id: "w1".into(),
        node_id: "node-a".into(),
        proposer_id: "node-a".into(),
        height,
        slot: height,
        epoch: 0,
        node_block_hash: format!("{height:064x}"),
        action_root: compute_consensus_action_root(&actions).unwrap(),
        committed_actions: actions,
        committed_at_unix_ms: height as i64 * 1000,
    }
}

fn admit(
    world: &mut World,
    id: &WorldIdentity,
    height: u64,
    req: SubmitIntentRequest<WorldServicePayloadV1>,
) {
    let commit = context(height, correlation::encode_consensus_intent(&req).unwrap());
    let staged = apply_intents(world, &commit, Some(id), [(height, req)]).unwrap();
    finalize_intents(world, staged).unwrap();
}

#[test]
fn retained_cleanup_closes_active_task_and_rejects_replay() {
    let id = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "ab".repeat(32),
    };
    let owner = hex::encode([7u8; 32]);
    let public = sign_read_request("key", (), &owner)
        .unwrap()
        .subject_public_key;
    let delegate = sign_read_request("key", (), &hex::encode([73u8; 32]))
        .unwrap()
        .subject_public_key;
    let initial = oasis7_runtime_host::world::new_with_state(WorldState::default());
    let snapshot = initial.snapshot_with_chain_resource_context(
        oasis7_runtime::ChainResourceDerivationContext {
            world_id: "w1",
            chain_id: "chain",
            genesis_ref: Some(&id.genesis_digest),
            created_at_height: 0,
            manifest_height: 0,
            commit_block_hash: None,
            tick: 0,
        },
        "fixture",
        "fixture",
    );
    let mut world = World::from_snapshot(snapshot, initial.journal().clone()).unwrap();
    world.initialize_empty_formal_history().unwrap();
    qualify(&mut world, &id);
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-a".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "agent-a".into(),
        player_id: "owner-a".into(),
        public_key: Some(public),
    });
    world.step().unwrap();
    world
        .install_capability_agent_identity("agent-a", "owner-a", 1)
        .unwrap();
    world
        .bind_cognition_runtime("w1", "main", 0, None, "pending", 0)
        .unwrap();
    admit(
        &mut world,
        &id,
        3,
        task_requests::create(&id, &owner, "create"),
    );
    let current = |w: &World| game_task::current_control(w, "agent-a").unwrap().unwrap();
    let publish = task_requests::publish(&id, &owner, &current(&world), "publish");
    admit(&mut world, &id, 4, publish);
    let change = AgentSignerDelegationChangeV1 {
        world_id: "w1".into(),
        branch_id: "main".into(),
        agent_id: "agent-a".into(),
        owner_binding: "owner-a".into(),
        agent_identity_generation: 1,
        generation: 1,
        delegate_public_key: delegate.clone(),
        revoked: false,
        nonce: 1,
    };
    admit(
        &mut world,
        &id,
        5,
        request(
            &id,
            WorldServicePayloadV1::Delegation(
                sign_read_request("delegation", change, &owner).unwrap(),
            ),
        ),
    );
    let bind = GameExecutorControlV1 {
        api_rev: 1,
        client_operation_id: "bind".into(),
        fence: GameTaskFenceV1::from_control(&current(&world)),
        operation: GameExecutorOperationV1::Bind {
            executor_id: "executor".into(),
            executor_public_key: delegate.clone(),
            delegation_generation: DecimalU64(1),
        },
    };
    admit(
        &mut world,
        &id,
        6,
        request(
            &id,
            WorldServicePayloadV1::GameExecutorControl(
                sign_read_request(GAME_EXECUTOR_CONTROL_DOMAIN, bind, &owner).unwrap(),
            ),
        ),
    );
    let fence = GameTaskFenceV1::from_control(&current(&world));
    assert_eq!(fence.task_status, GameTaskStatusV1::Active);
    qualify(&mut world, &id);
    let close = TaskCleanupSubmitV2 {
        api_revision: 2,
        expected_world: id.clone(),
        original: sign_read_request(
            GAME_TASK_CLEANUP_DOMAIN_V2,
            GameTaskRevokeAndCloseV2 {
                api_revision: 2,
                client_operation_id: "close".into(),
                custody_account_id: "account".into(),
                termination_plan_digest: "44".repeat(32),
                permitted_branches: GameTaskCloseConditionsV2 {
                    exact_initial_active: fence.clone(),
                    own_stop_intent: None,
                },
                signer_public_key: delegate.clone(),
                signer_generation: DecimalU64(1),
                signer_nonce: DecimalU64(1),
                revoke_generation: DecimalU64(2),
                revoke_nonce: DecimalU64(2),
                cleanup_until_ms: DecimalU64(7000),
            },
            &owner,
        )
        .unwrap(),
    };
    let max = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
    let mut work = oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let raw = encode_paid_direct_cleanup_v2(&close, &pool, &mut work, &mut || false, max).unwrap();
    let commit = context(7, raw.as_slice().to_vec());
    drop(raw);
    let tick = RuntimeCommittedTickContext {
        height: commit.height,
        slot: commit.slot,
        epoch: commit.epoch,
        node_block_hash: commit.node_block_hash.clone(),
        action_root: commit.action_root.clone(),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: commit.committed_at_unix_ms,
    };
    world.begin_formal_execution_tick(&tick).unwrap();
    let mut apply = |w: &mut World| {
        retain(&commit, &pool, &mut work, &mut || false, max)
            .unwrap()
            .apply_cleanup(w, &id)
    };
    apply(&mut world).unwrap();
    assert_eq!(pool.used(), 0);
    let closed = world.closed_game_task_v2(&fence.task_id).unwrap().unwrap();
    assert_eq!(closed.initial_fence, fence);
    assert_eq!(
        closed.selected_predicate,
        GameTaskClosePredicateV2::InitialActive
    );
    assert_eq!(closed.revoked_signer_public_key, delegate);
    assert!(world.capability_revocation_state().agent_signer_delegations["agent-a"].revoked);
    let after = world.snapshot();
    assert!(apply(&mut world).is_err());
    assert_eq!(world.snapshot(), after);
    assert_eq!(pool.used(), 0);
}
