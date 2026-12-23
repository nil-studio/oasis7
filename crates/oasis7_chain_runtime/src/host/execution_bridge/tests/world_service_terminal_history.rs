//! Signed active task history through the retained Node -> Host -> Runtime boundary.
use super::super::super::{
    driver_replicated_input::borrowed_catalog::{CheckedAgents, retain},
    world_service_execution::{apply_checked_batch, finalize_intents},
};
use super::*;
use oasis7_agent_api::game::*;
use oasis7_formal_fixture_support::snapshot::advance_snapshot;
use oasis7_formal_protocol::controlled_authority::formal::VerifiedFormalReadAnchorV1;
use oasis7_formal_protocol::controlled_authority::formal::{
    FormalWorldIdentityV1, business_index::BusinessIndexNodeReader,
};
use oasis7_runtime::{RuntimeCommittedTickContext, VerifiedFormalRetainedHistoryParentV1, World};
use oasis7_world_service::{
    consensus_action_payload::encode_paid_direct_cleanup_v2, task_cleanup_v2::TaskCleanupSubmitV2,
};
use oasis7_world_state::codec;

struct Empty;
impl BusinessIndexNodeReader for Empty {
    fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}

fn qualify(world: &mut World, id: &WorldIdentity) -> VerifiedFormalReadAnchorV1 {
    let bytes = codec::snapshot_cbor(&world.snapshot()).unwrap();
    let anchor = oasis7_formal_fixture_support::snapshot::build_anchor_for_snapshot(
        &bytes,
        FormalWorldIdentityV1 {
            world_id: id.world_id.clone(),
            chain_id: "chain".into(),
            genesis_digest: id.genesis_digest.clone(),
        },
        1,
    );
    attach(world, &anchor, &bytes);
    anchor
}
fn attach(world: &mut World, anchor: &VerifiedFormalReadAnchorV1, bytes: &[u8]) {
    let parent = VerifiedFormalRetainedHistoryParentV1::verify(anchor, bytes).unwrap();
    world
        .attach_verified_formal_history(parent, std::sync::Arc::new(Empty))
        .unwrap();
}

fn context(height: u64, bytes: Vec<u8>) -> NodeExecutionCommitContext {
    let actions = vec![NodeConsensusAction::from_payload(height, "node-a", bytes).unwrap()];
    batch_context(height, actions)
}

fn batch_context(height: u64, actions: Vec<NodeConsensusAction>) -> NodeExecutionCommitContext {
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

type TaskIntent = SubmitIntentRequest<WorldServicePayloadV1>;

fn allowance() -> oasis7_wasm_abi::CanonicalCborWorkV1 {
    oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    }
}

// Test bridge only. The Node hook assigns a local pending ID. Build the
// committed fixture with its own ID and the exact dequeued payload bytes.
fn with_checked_original(
    id: &WorldIdentity,
    height: u64,
    req: TaskIntent,
    consume: impl FnOnce(&CheckedAgents<'_>, TaskIntent, &oasis7_proto::memory_budget::MemoryBudget),
) {
    use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
    use oasis7_world_service::consensus_action_payload::encode_paid_direct_intent_v1;
    let max = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
    let node = NodeRuntime::new_with_memory_budget(
        NodeConfig::new("node-a", id.world_id.as_str(), NodeRole::Observer).unwrap(),
        pool.clone(),
    );
    let mut work = allowance();
    let baseline = pool.used();
    let raw = encode_paid_direct_intent_v1(&req, &pool, &mut work, &mut || false, max).unwrap();
    let held = pool.used();
    assert_terminal_history_err(
        &node.pending_signed_agent_for_test(&"cd".repeat(32), &raw, &mut work, &mut || false),
        "node.pending_signed_agent_for_test(&\"cd\".repeat(32), &raw, &mut work,...",
    );
    assert_eq!(pool.used(), held);
    let entry = node
        .pending_signed_agent_for_test(&id.genesis_digest, &raw, &mut work, &mut || false)
        .unwrap();
    assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
    drop(raw);
    entry.validate().unwrap();
    // Distinct consensus IDs exercise within-block idempotency.
    let commit = batch_context(
        height,
        [height, height + 100]
            .into_iter()
            .map(|action_id| {
                NodeConsensusAction::from_payload(action_id, "node-a", entry.payload_cbor.clone())
                    .unwrap()
            })
            .collect(),
    );
    drop(entry);
    assert_eq!(pool.used(), baseline);
    let batch = retain(&commit, &pool, &mut work, &mut || false, max).unwrap();
    let checked = batch
        .check_agents(id, &pool, &mut work, &mut || false)
        .unwrap();
    assert_eq!(checked.intents().len(), 2);
    let (action, verified) = checked.intents().next().unwrap();
    assert_eq!(action.action_id, height);
    assert_eq!(verified, &req);
    let retained = pool.used();
    consume(&checked, req, &pool);
    assert_eq!(pool.used(), retained);
    drop(checked);
    assert_eq!(pool.used(), baseline);
}

fn admit(world: &mut World, id: &WorldIdentity, height: u64, req: TaskIntent) {
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    with_checked_original(id, height, req, |checked, original, memory| {
        let held = memory.used();
        let pair = || vec![original.clone(), original.clone()];
        let mut different = pair();
        different[1].deadline_unix_ms = Some(1);
        assert!(
            matches!(apply_checked_batch(world,id,checked,different,memory),Err(reason) if reason=="service result original mismatch")
        );
        let other = MemoryBudget::new(16 << 20, 0).unwrap();
        assert!(
            matches!(apply_checked_batch(world,id,checked,pair(),&other),Err(reason) if reason=="foreign service staging pool")
        );
        let slots = 2
            * (std::mem::size_of::<oasis7_world_service::CanonicalIntentResultV1>()
                + std::mem::size_of::<Option<u64>>());
        let pressure = memory
            .reserve((16 << 20) - held - slots + 1, MemoryClass::Ordinary)
            .unwrap();
        assert!(
            matches!(apply_checked_batch(world,id,checked,pair(),memory),Err(reason) if reason=="service staging budget")
        );
        drop(pressure);
        assert_eq!(memory.used(), held);
        // Post-allocation failure must release both vectors before retry.
        let mut wrong = id.clone();
        wrong.world_id.push_str("-foreign");
        assert!(
            matches!(apply_checked_batch(world,&wrong,checked,pair(),memory),Err(reason) if reason=="canonical service correlation/world mismatch")
        );
        assert_eq!(memory.used(), held);
        let staged = apply_checked_batch(world, id, checked, pair(), memory).unwrap();
        assert_eq!(staged.len(), 1);
        assert_eq!(memory.used(), held + slots);
        // Only the destination graph crosses finalization. Refusal and late
        // cancellation must leave the source and its checked catalog intact.
        let before = memory.used();
        let maximum = 16 << 20;
        assert!(matches!(
            staged.paid_terminal_copy(&other, &mut allowance(), &mut || false, maximum),
            Err("foreign terminal result pool")
        ));
        let pressure = memory
            .reserve(maximum - before - slots / 2, MemoryClass::Ordinary)
            .unwrap();
        assert!(matches!(
            staged.paid_terminal_copy(memory, &mut allowance(), &mut || false, maximum),
            Err("terminal result conversion")
        ));
        drop(pressure);
        assert_eq!(memory.used(), before);
        let mut polls = 0;
        let mut work = allowance();
        let probe = staged
            .paid_terminal_copy(
                memory,
                &mut work,
                &mut || {
                    polls += 1;
                    false
                },
                maximum,
            )
            .unwrap();
        assert!(probe.reserved_bytes() > slots / 2);
        assert_eq!(memory.used(), before + probe.reserved_bytes());
        assert!(
            matches!(probe.publish(world.clone(),&other,&mut allowance(),&mut || false,maximum),Err(e) if e=="foreign projection pool")
        );
        assert_eq!(other.used(), 0);
        assert_eq!(memory.used(), before);
        let mut seen = 0;
        assert!(matches!(
            staged.paid_terminal_copy(
                memory,
                &mut allowance(),
                &mut || {
                    seen += 1;
                    seen == polls
                },
                maximum
            ),
            Err("cancelled terminal result batch")
        ));
        assert_eq!(seen, polls);
        assert_eq!(memory.used(), before);
        let (resident, overlap) = super::super::super::world_service_resident::resident_copies(
            world,
            1,
            &mut allowance(),
            &mut || false,
        )
        .unwrap();
        if !world
            .capability_revocation_state()
            .world_service_results
            .is_empty()
        {
            assert!(resident > 0 && overlap >= resident);
            let retry = staged
                .paid_terminal_copy(memory, &mut allowance(), &mut || false, maximum)
                .unwrap();
            let mut short = allowance();
            short.bytes_remaining = 0;
            let denied = retry.publish(world.clone(), memory, &mut short, &mut || false, maximum);
            assert!(matches!(denied,Err(e) if e=="resident projection bytes"));
            assert_eq!(memory.used(), before);
        }
        let mut remaining = allowance();
        let paid = staged
            .paid_terminal_copy(memory, &mut remaining, &mut || false, maximum)
            .unwrap();
        let publication = paid
            .publish(
                world.clone(),
                memory,
                &mut remaining,
                &mut || false,
                maximum,
            )
            .unwrap();
        finalize_intents(world, staged).unwrap();
        assert!(publication.matches(world));
        assert!(publication.reserved_bytes() > resident);
        assert_eq!(memory.used(), held + publication.reserved_bytes());
        drop(publication);
        assert_eq!(memory.used(), held);
    });
}

fn check_native_revoke(id: &WorldIdentity, owner: &str, fence: &GameTaskFenceV1) {
    let revoke = GameNativeDelegationControlV1 {
        api_rev: 1,
        client_operation_id: "revoke".into(),
        fence: fence.clone(),
        operation: GameNativeDelegationOperationV1::Revoke {
            grant_id: "grant".into(),
            expected_revision: DecimalU64(1),
        },
    };
    let signed = sign_read_request(GAME_NATIVE_DELEGATION_DOMAIN, revoke, owner).unwrap();
    let mut original = request(id, WorldServicePayloadV1::GameNativeDelegation(signed));
    // No grant is installed. Only qualify the original, never execute it.
    with_checked_original(id, 7, original.clone(), |_, _, _| {});
    let WorldServicePayloadV1::GameNativeDelegation(signed) = &mut original.signed_payload else {
        unreachable!()
    };
    signed.signature_hex = "00".repeat(64);
    let max = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
    let mut work = allowance();
    let raw = oasis7_world_service::consensus_action_payload::encode_paid_direct_intent_v1(
        &original,
        &pool,
        &mut work,
        &mut || false,
        max,
    )
    .unwrap();
    let commit = context(7, raw.as_slice().to_vec());
    drop(raw);
    let batch = retain(&commit, &pool, &mut work, &mut || false, max).unwrap();
    assert!(matches!(
        batch.check_agents(id, &pool, &mut work, &mut || false),
        Err(
            super::super::super::driver_replicated_input::borrowed_catalog::Error::Agent(
                oasis7_node::SignedAgentRefusal::Authority(
                    oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1::Protocol(_)
                )
            )
        )
    ));
    assert_eq!(pool.used(), 0);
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
    let initial = oasis7_runtime_world_host::world::new_with_state(WorldState::default());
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
    let initial_anchor = qualify(&mut world, &id);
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
    check_native_revoke(&id, &owner, &fence);
    let active_bytes = codec::snapshot_cbor(&world.snapshot()).unwrap();
    let active = advance_snapshot(&initial_anchor, &active_bytes, None);
    attach(&mut world, &active, &active_bytes);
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
    let mut work = allowance();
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
    assert_terminal_history_err(&apply(&mut world), "apply(&mut world)");
    assert_eq!(world.snapshot(), after);
    assert_eq!(pool.used(), 0);

    world.finish_formal_administrative_tick(&tick).unwrap();
    let bytes = codec::snapshot_cbor(&world.snapshot()).unwrap();
    let terminal = advance_snapshot(&active, &bytes, Some(&commit.action_root));
    assert_eq!(terminal.head().record().position, 3);
    assert_eq!(terminal.head().record().action_root, commit.action_root);
    assert_eq!(
        terminal.head().record().before_state_root,
        active.head().record().after_state_root
    );
    assert_terminal_history_err(
        &VerifiedFormalRetainedHistoryParentV1::verify(&active, &bytes),
        "VerifiedFormalRetainedHistoryParentV1::verify(&active, &bytes)",
    );
    assert_terminal_history_err(
        &VerifiedFormalRetainedHistoryParentV1::verify(&terminal, &active_bytes),
        "VerifiedFormalRetainedHistoryParentV1::verify(&terminal, &active_bytes)",
    );

    let dir = temp_dir("terminal-history");
    fs::create_dir(&dir).unwrap();
    let snapshot_path = dir.join("snapshot.cbor");
    let journal_path = dir.join("journal.cbor");
    fs::write(&snapshot_path, bytes).unwrap();
    fs::write(&journal_path, codec::journal_cbor(world.journal()).unwrap()).unwrap();
    drop(world);
    let persisted = fs::read(snapshot_path).unwrap();
    let journal = codec::journal_from_cbor(&fs::read(journal_path).unwrap()).unwrap();
    fs::remove_dir_all(dir).unwrap();
    let parent = VerifiedFormalRetainedHistoryParentV1::verify(&terminal, &persisted).unwrap();
    let mut restored = World::from_verified_formal_snapshot(
        codec::snapshot_from_cbor(&persisted).unwrap(),
        journal,
        parent,
        std::sync::Arc::new(Empty),
    )
    .unwrap();
    assert_eq!(
        restored.closed_game_task_v2(&fence.task_id).unwrap(),
        Some(closed)
    );
    assert!(
        restored
            .capability_revocation_state()
            .agent_signer_delegations["agent-a"]
            .revoked
    );

    // Same signed payload and deadline, fresh Node action and tick. A late
    // clock must not mask loss of the permanent signer floor after restore.
    let mut replay = context(8, commit.committed_actions[0].payload_cbor.clone());
    replay.committed_at_unix_ms = commit.committed_at_unix_ms;
    let next = RuntimeCommittedTickContext {
        height: replay.height,
        slot: replay.slot,
        node_block_hash: replay.node_block_hash.clone(),
        action_root: replay.action_root.clone(),
        ..tick
    };
    restored.begin_formal_execution_tick(&next).unwrap();
    let before = restored.snapshot();
    let batch = retain(&replay, &pool, &mut work, &mut || false, max).unwrap();
    assert_eq!(
        batch.apply_cleanup(&mut restored, &id).err().as_deref(),
        Some("terminal signer or checked high-water mismatch")
    );
    assert_eq!(restored.snapshot(), before);
    assert_eq!(pool.used(), 0);
}

#[test]
fn owner_starter_and_alternatives_cross_signed_proposal_and_retained_host() {
    use oasis7_agent_api::world_action::GeoPos;
    use oasis7_client_api::safe_alternative::{
        FineGrainedMoveRequestV1, SafeAlternativeCommandV1, SafeAlternativeOperationV1 as Op,
    };
    use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
    use oasis7_world_service::consensus_action_payload::encode_paid_direct_intent_v1;
    let id = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "ab".repeat(32),
    };
    let key = hex::encode([7u8; 32]);
    let claim = GameStarterClaimV1 {
        api_rev: 1,
        client_operation_id: "claim".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        agent_id: "agent-a".into(),
        owner_binding: "owner-a".into(),
        owner_generation: DecimalU64(1),
    };
    let signed = sign_read_request(GAME_STARTER_CLAIM_DOMAIN, claim, &key).unwrap();
    let mut requests = vec![request(
        &id,
        WorldServicePayloadV1::GameStarterClaim(signed),
    )];
    let operations = [
        Op::Propose {
            request_id: "route".into(),
            original: FineGrainedMoveRequestV1 {
                goal: "visit both".into(),
                waypoints: vec![GeoPos::new(1, 0, 0), GeoPos::new(2, 0, 0)],
                arrival_tick: None,
            },
            valid_until_tick: 100,
            predecessor_request_id: None,
        },
        Op::Reevaluate {
            request_id: "route".into(),
            valid_until_tick: 99,
        },
        Op::Confirm {
            request_id: "route".into(),
            generation: 1,
            candidate_id: "candidate".into(),
            candidate_digest: "ab".repeat(32),
            confirmation_id: "confirm".into(),
            valid_until_tick: 90,
        },
        Op::Execute {
            request_id: "route".into(),
            authorization_id: "auth".into(),
            execution_id: "exec".into(),
        },
        Op::Cancel {
            request_id: "route".into(),
        },
        Op::Read {
            request_id: "route".into(),
        },
    ];
    for (i, operation) in operations.into_iter().enumerate() {
        let command = SafeAlternativeCommandV1 {
            api_rev: 1,
            client_operation_id: format!("op-{i}"),
            world_id: id.world_id.clone(),
            genesis_digest: id.genesis_digest.clone(),
            branch_id: "main".into(),
            reorg_epoch: 0,
            agent_id: "agent-a".into(),
            owner_binding: "owner-a".into(),
            owner_generation: 1,
            operation,
        };
        let signed = sign_read_request(command.signing_domain(), command, &key).unwrap();
        requests.push(request(&id, WorldServicePayloadV1::SafeAlternative(signed)));
    }
    let max = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
    let node = NodeRuntime::new_with_memory_budget(
        NodeConfig::new("node-a", "w1", NodeRole::Observer).unwrap(),
        pool.clone(),
    );
    let baseline = pool.used();
    let mut work = allowance();
    let raw: Vec<_> = requests
        .iter()
        .map(|req| encode_paid_direct_intent_v1(req, &pool, &mut work, &mut || false, max).unwrap())
        .collect();
    let held = pool.used();
    for original in [&raw[0], &raw[1]] {
        assert_terminal_history_err(
            &node.pending_signed_agent_for_test(&"cd".repeat(32), original, &mut work, &mut || {
                false
            }),
            "node.pending_signed_agent_for_test(&\"cd\".repeat(32), original, &mut w...",
        );
        assert_eq!(pool.used(), held);
    }
    // Every preflight checkpoint precedes the queue backing reservation.
    for first in [0, u64::MAX - (raw.len() as u64 - 1)] {
        assert_terminal_history_err(
            &node.signed_proposal_for_test(
                &id.genesis_digest,
                first,
                &raw,
                &mut allowance(),
                &mut || panic!("invalid ID range reached admission"),
            ),
            "node.signed_proposal_for_test( &id.genesis_digest, first, &raw, &mut ...",
        );
    }
    let mut probes = 0;
    assert_terminal_history_err(
        &node.signed_proposal_for_test(&id.genesis_digest, 10, &raw, &mut allowance(), &mut || {
            assert_eq!(pool.used(), held);
            probes += 1;
            probes == raw.len()
        }),
        "node.signed_proposal_for_test(&id.genesis_digest, 10, &raw, &mut allo...",
    );
    assert_eq!(probes, raw.len());
    {
        let other = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
        let foreign = encode_paid_direct_intent_v1(
            &requests[1],
            &other,
            &mut allowance(),
            &mut || false,
            max,
        )
        .unwrap();
        let mixed = [
            encode_paid_direct_intent_v1(&requests[0], &pool, &mut allowance(), &mut || false, max)
                .unwrap(),
            foreign,
        ];
        let before = pool.used();
        let mut visits = 0;
        assert_eq!(
            node.signed_proposal_for_test(
                &id.genesis_digest,
                10,
                &mixed,
                &mut allowance(),
                &mut || {
                    visits += 1;
                    assert_eq!(pool.used(), before);
                    false
                }
            )
            .err(),
            Some("pending")
        );
        assert_eq!(visits, 2);
        drop(mixed);
        assert_eq!(other.used(), 0);
    }
    {
        let mut config = NodeConfig::new("node-a", "w1", NodeRole::Observer).unwrap();
        config.max_pending_consensus_action_queue_bytes =
            raw.iter().map(|v| v.len()).sum::<usize>() - 1;
        let limited = NodeRuntime::new_with_memory_budget(config, pool.clone());
        let before = pool.used();
        let mut visits = 0;
        assert_eq!(
            limited
                .signed_proposal_for_test(
                    &id.genesis_digest,
                    10,
                    &raw,
                    &mut allowance(),
                    &mut || {
                        visits += 1;
                        assert_eq!(pool.used(), before);
                        false
                    }
                )
                .err(),
            Some("pending")
        );
        assert_eq!(visits, raw.len());
    }
    // Interrupt decoding after queue allocation.
    let mut one = 0;
    assert_terminal_history_err(
        &node.signed_proposal_for_test(&id.genesis_digest, 10, &raw, &mut allowance(), &mut || {
            one += 1;
            one == raw.len() + 2
        }),
        "node.signed_proposal_for_test(&id.genesis_digest, 10, &raw, &mut allo...",
    );
    assert_eq!(pool.used(), held);
    let wire = node
        .signed_proposal_for_test(&id.genesis_digest, 10, &raw, &mut work, &mut || false)
        .unwrap();
    let actions =
        oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3(&wire).unwrap();
    assert_eq!(actions.len(), requests.len());
    for (index, (action, bytes)) in actions.iter().zip(&raw).enumerate() {
        assert_eq!(action.action_id, 10 + index as u64);
        assert_eq!(action.payload_cbor.as_slice(), bytes.as_slice());
    }
    drop(wire);
    drop(raw);
    assert_eq!(pool.used(), baseline);
    let mut commit = batch_context(10, actions);
    let checked = retain(&commit, &pool, &mut work, &mut || false, max)
        .unwrap()
        .check_agents(&id, &pool, &mut work, &mut || false)
        .unwrap();
    assert!(checked.intents().map(|(_, req)| req).eq(requests.iter()));
    drop(checked);
    assert_eq!(pool.used(), baseline);

    // A valid signature for another operation must not validate a Read.
    let mut wrong = requests.pop().unwrap();
    let WorldServicePayloadV1::SafeAlternative(proof) = &mut wrong.signed_payload else {
        unreachable!()
    };
    *proof = sign_read_request("safe_alternative.cancel.v1", proof.request.clone(), &key).unwrap();
    let bad = encode_paid_direct_intent_v1(&wrong, &pool, &mut work, &mut || false, max).unwrap();
    assert!(matches!(
        node.pending_signed_agent_for_test(&id.genesis_digest, &bad, &mut work, &mut || false),
        Err("signed agent")
    ));
    let last = commit.committed_actions.last_mut().unwrap();
    *last = NodeConsensusAction::from_payload(last.action_id, "node-a", bad.as_slice().to_vec())
        .unwrap();
    drop(bad);
    commit.action_root = compute_consensus_action_root(&commit.committed_actions).unwrap();
    let batch = retain(&commit, &pool, &mut work, &mut || false, max).unwrap();
    assert!(matches!(
        batch.check_agents(&id, &pool, &mut work, &mut || false),
        Err(
            super::super::super::driver_replicated_input::borrowed_catalog::Error::Agent(
                oasis7_node::SignedAgentRefusal::Authority(
                    oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1::Protocol(_)
                )
            )
        )
    ));
    assert_eq!(pool.used(), baseline);
}

#[test]
fn participant_grants_bind_both_signed_originals_and_allow_renewal() {
    use super::super::super::driver_replicated_input::borrowed_catalog::Error;
    use oasis7_node::{NodeConfig, NodeRole, NodeRuntime, SignedAgentRefusal};
    use oasis7_world_service::consensus_action_payload::encode_paid_direct_intent_v1;
    let id = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "ab".repeat(32),
    };
    let key = hex::encode([72; 32]);
    let issuer = hex::encode([71; 32]);
    let registration = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: "register".into(),
        identity_namespace: GameIdentityNamespaceV1 {
            service_id: "identity".into(),
            environment_id: "private".into(),
            instance_epoch: DecimalU64(1),
        },
        account_id: "account".into(),
        world_id: id.world_id.clone(),
        genesis_digest: id.genesis_digest.clone(),
        owner_public_key: sign_read_request("fixture", (), &key)
            .unwrap()
            .subject_public_key,
        owner_key_version: DecimalU64(1),
    };
    let grant = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: oasis7_runtime::service_admission::participant::business_digest(
            &registration,
        )
        .unwrap(),
        identity_namespace: registration.identity_namespace.clone(),
        account_id: registration.account_id.clone(),
        world_id: registration.world_id.clone(),
        genesis_digest: registration.genesis_digest.clone(),
        owner_public_key: registration.owner_public_key.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(1),
        valid_from_tick: DecimalU64(1),
        valid_until_tick: DecimalU64(17),
    };
    let owner = sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, registration, &key).unwrap();
    let pair = |proof| {
        request(
            &id,
            WorldServicePayloadV1::GameParticipantRegister {
                owner: owner.clone(),
                admission: sign_read_request(GAME_PARTICIPANT_ADMISSION_DOMAIN, proof, &issuer)
                    .unwrap(),
            },
        )
    };
    let original = pair(grant.clone());
    let mut renewed = grant.clone();
    renewed.identity_namespace.instance_epoch = DecimalU64(2);
    renewed.valid_from_tick = DecimalU64(12);
    renewed.valid_until_tick = DecimalU64(28);
    let fresh = pair(renewed);
    assert_eq!(original.correlation, fresh.correlation);
    with_checked_original(&id, 1, original.clone(), |_, _, _| {});

    let max = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(max, 0).unwrap();
    let node = NodeRuntime::new_with_memory_budget(
        NodeConfig::new("node-a", "w1", NodeRole::Observer).unwrap(),
        pool.clone(),
    );
    let baseline = pool.used();
    // Re-sign each changed grant so a valid second signature alone cannot pass.
    for change in 0..10 {
        let mut changed = grant.clone();
        match change {
            0 => changed.business_digest = "ff".repeat(32),
            1 => changed.account_id.push('x'),
            2 => changed.identity_namespace.environment_id.push('x'),
            3 => changed.world_id.push('x'),
            4 => changed.genesis_digest = "cc".repeat(32),
            5 => changed.owner_public_key = "aa".repeat(32),
            6 => changed.valid_from_tick = DecimalU64(18),
            7 => changed.api_rev = 2,
            _ => {}
        }
        let mut invalid = pair(changed);
        assert_eq!(invalid.correlation, original.correlation);
        let WorldServicePayloadV1::GameParticipantRegister { owner, admission } =
            &mut invalid.signed_payload
        else {
            unreachable!()
        };
        if change == 8 {
            owner.signature_hex = "00".repeat(64);
        }
        if change == 9 {
            admission.signature_hex = "00".repeat(64);
        }
        let mut work = allowance();
        let raw =
            encode_paid_direct_intent_v1(&invalid, &pool, &mut work, &mut || false, max).unwrap();
        let held = pool.used();
        assert_eq!(
            node.pending_signed_agent_for_test(&id.genesis_digest, &raw, &mut work, &mut || false)
                .err(),
            Some(if change < 8 {
                "correlation"
            } else {
                "signed agent"
            })
        );
        assert_eq!(pool.used(), held);
        let commit = context(2, raw.as_slice().to_vec());
        drop(raw);
        let batch = retain(&commit, &pool, &mut work, &mut || false, max).unwrap();
        match batch.check_agents(&id, &pool, &mut work, &mut || false) {
            Err(Error::Agent(SignedAgentRefusal::Correlation)) if change < 8 => {}
            Err(Error::Agent(SignedAgentRefusal::Authority(
                oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1::Protocol(_),
            ))) if change >= 8 => {}
            _ => panic!("unexpected registration outcome for change {change}"),
        }
        assert_eq!(pool.used(), baseline);
    }
    with_checked_original(&id, 2, fresh, |_, _, _| {});
}

fn assert_terminal_history_err<T, E: std::fmt::Debug>(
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
