#![cfg_attr(not(feature = "test_tier_full"), allow(dead_code, unused_imports))]
use super::*;
use oasis7_node::{NodeConsensusAction, NodeExecutionHook};
use oasis7_runtime::{Action, CognitionLeaseQuoteV1, CognitionLeaseRequestV1, WorldState};
// Preserve the real two-argument signed admission host seam; the generic
// native Service gameplay module requires an additional application callback.
use oasis7_runtime_world_host::gameplay_service as gameplay;
use oasis7_world_service::*;

fn commit(
    driver: &mut NodeRuntimeExecutionDriver,
    height: u64,
    request: SubmitIntentRequest<WorldServicePayloadV1>,
) {
    let payload = oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
    let actions = vec![NodeConsensusAction::from_payload(height, "node-a", payload).unwrap()];
    driver
        .on_commit(NodeExecutionCommitContext {
            world_id: "w1".into(),
            node_id: "node-a".into(),
            proposer_id: "node-a".into(),
            height,
            slot: height,
            epoch: 0,
            node_block_hash: format!("node-h{height}"),
            action_root: compute_consensus_action_root(&actions).unwrap(),
            committed_actions: actions,
            committed_at_unix_ms: height as i64 * 1000,
        })
        .unwrap();
}

fn request(
    identity: &WorldIdentity,
    payload: WorldServicePayloadV1,
) -> SubmitIntentRequest<WorldServicePayloadV1> {
    SubmitIntentRequest {
        contract_version: 1,
        correlation: derive_correlation(identity.clone(), &payload).unwrap(),
        deadline_unix_ms: None,
        signed_payload: payload,
    }
}

// Task leases admit tick progress, but never a different finality epoch.
// Construct the negative sample before signing so the real SDK, queue and
// Runtime all see the same well-formed, immutable original.
#[cfg(all(unix, feature = "test_tier_full"))]
fn with_other_finality_epoch(
    mut intent: oasis7_client_api::world_service_wire::CognitionIntentV1,
) -> oasis7_client_api::world_service_wire::CognitionIntentV1 {
    assert!(intent.task_fence.is_some());
    intent.request.captured_base_binding.finality_epoch += 1;
    intent.request.validate().unwrap();
    intent
}

pub(crate) fn live_fixture_world(world_id: &str, public: &str) -> RuntimeWorld {
    let mut world = oasis7_runtime_world_host::world::new_with_state(WorldState::default());
    world.submit_action(Action::RegisterAgent {
        agent_id: "agent-a".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "agent-a".into(),
        player_id: "owner-a".into(),
        public_key: Some(public.into()),
    });
    world.step().unwrap();
    assert!(world.state().starter_oc_claims.contains_key("agent-a"));
    world
        .install_capability_agent_identity("agent-a", "owner-a", 1)
        .unwrap();
    world
        .bind_cognition_runtime(world_id, "main", 0, None, "pending", 0)
        .unwrap();
    world
        .provision_cognition_for_agent("agent-a", "provision-a", "owner-a", 100)
        .unwrap();
    world
        .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
        .expect("install actual Runtime provider capability context");
    world
}

#[test]
fn world_service_driver_admin_commit_pin_restart_and_stale_fence() {
    let dir = temp_dir("world-service-admin");
    let owner = hex::encode([7u8; 32]);
    let public = sign_read_request("owner", (), &owner)
        .unwrap()
        .subject_public_key;
    let delegate = sign_read_request("delegate", (), &hex::encode([8u8; 32]))
        .unwrap()
        .subject_public_key;
    let identity = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "fixture-genesis-v1".into(),
    };
    let world = live_fixture_world("w1", &public);
    let provider_invocation = world
        .capability_invocation_contexts()
        .values()
        .find(|context| {
            matches!(&context.subject,
            oasis7_wasm_abi::CapabilitySubject::Agent { agent_id, .. } if agent_id == "agent-a")
                && context.presenter.presenter_kind == "provider"
        })
        .expect("actual Runtime provider invocation");
    let quote_authority = oasis7_agent_api::h_v1(
        oasis7_agent_api::COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN,
        provider_invocation,
    )
    .to_string();
    let base = world.current_cognition_base_binding().unwrap();
    let context_hash = super::super::execution_hash::execution_resource_context_hash("w1");
    world
        .save_to_dir_with_chain_resource_context(
            dir.join("world"),
            oasis7_runtime::ChainResourceDerivationContext {
                world_id: "w1",
                chain_id: "w1",
                genesis_ref: Some(identity.genesis_digest.as_str()),
                created_at_height: world.state().time,
                manifest_height: world.state().time,
                commit_block_hash: None,
                tick: world.state().time,
            },
            context_hash.clone(),
            context_hash,
        )
        .unwrap();
    fs::write(
        dir.join("world/world-service-identity.json"),
        serde_json::to_vec(&identity).unwrap(),
    )
    .unwrap();
    let baseline = super::super::local_bootstrap::derive_local_execution_bootstrap(
        &dir.join("world"),
        &dir.join("records"),
        "w1",
        world.state().time,
        "world-service-local-setup-boundary",
        &oasis7_runtime::ReleaseSecurityPolicy::default(),
    )
    .unwrap();
    let mut driver = NodeRuntimeExecutionDriver::new_with_local_bootstrap(
        dir.join("state.json"),
        dir.join("world"),
        dir.join("records"),
        dir.join("store"),
        &oasis7_proto::storage_profile::StorageProfileConfig::default(),
        baseline,
    )
    .unwrap();
    let change = AgentSignerDelegationChangeV1 {
        world_id: "w1".into(),
        branch_id: "main".into(),
        agent_id: "agent-a".into(),
        owner_binding: "owner-a".into(),
        agent_identity_generation: 1,
        generation: 1,
        delegate_public_key: delegate,
        revoked: false,
        nonce: 1,
    };
    let registration = request(
        &identity,
        WorldServicePayloadV1::Delegation(sign_read_request("delegation", change, &owner).unwrap()),
    );
    // Node admission preserves the opaque legacy outer frame as well as the
    // registered inner frame. The canonical driver authenticates the request;
    // direct local World execution and unsigned controller actions stay fenced.
    use oasis7_world_service::consensus_action_payload::*;
    let node = oasis7_node::NodeRuntime::new(
        oasis7_node::NodeConfig::new("node-a", "w1", NodeRole::Sequencer)
            .expect("valid node admission fixture"),
    );
    let old_frame = encode_consensus_action_payload(&ConsensusActionPayloadEnvelope {
        gameplay_submission_origin: None,
        version: 1,
        auth: None,
        body: ConsensusActionPayloadBody::WorldServiceIntent {
            request: registration.clone(),
        },
    })
    .unwrap();
    assert_eq!(
        decode_consensus_action_payload(&old_frame).unwrap(),
        ConsensusActionPayloadBody::WorldServiceIntent {
            request: registration.clone(),
        },
    );
    node.submit_consensus_action_payload(100, old_frame)
        .unwrap();
    let registered_frame =
        oasis7_world_service::correlation::encode_consensus_intent(&registration).unwrap();
    let ConsensusActionPayloadBody::RuntimeAction {
        action: Action::WorldServiceIntent { request: decoded },
    } = decode_consensus_action_payload(&registered_frame).unwrap()
    else {
        panic!("registered frame must retain the Runtime world-service intent");
    };
    assert_eq!(decoded, serde_json::to_value(&registration).unwrap());
    node.submit_consensus_action_payload(101, registered_frame)
        .unwrap();
    let mut local_world = driver.execution_world.clone();
    let local_tick = local_world.state().time;
    local_world.submit_action(Action::WorldServiceIntent {
        request: serde_json::to_value(&registration).unwrap(),
    });
    assert!(
        format!("{:?}", local_world.step().unwrap_err()).contains("canonical driver admission")
    );
    assert_eq!(local_world.state().time, local_tick);
    let controller_action: Action =
        serde_json::from_value(serde_json::json!({"type":"TransferMainToken","data":{
            "from_account_id":"a","to_account_id":"b","amount":1,"nonce":1
        }}))
        .unwrap();
    let unsigned_controller = encode_consensus_action_payload(&ConsensusActionPayloadEnvelope {
        gameplay_submission_origin: None,
        version: 1,
        auth: None,
        body: ConsensusActionPayloadBody::RuntimeAction {
            action: controller_action,
        },
    })
    .unwrap();
    assert!(
        format!(
            "{:?}",
            node.submit_consensus_action_payload(102, unsigned_controller)
                .unwrap_err()
        )
        .contains("missing_main_token_auth")
    );
    commit(&mut driver, 3, registration.clone());
    assert_eq!(
        driver
            .execution_world
            .current_cognition_base_binding()
            .unwrap(),
        base
    );
    let authorization_root = driver
        .execution_world
        .capability_authorization_root()
        .to_owned();
    let reserve = SchedulerIntentV1 {
        task_prefix_binding_revision: 0,
        agent_id: "agent-a".into(),
        request_id: "reserve-1".into(),
        delegation_generation: 0,
        captured_base_binding: base.clone(),
        operation: SchedulerOperationV1::ReserveLease(CognitionLeaseRequestV1::new(
            "lease-1",
            "owner-a",
            "agent-a",
            "session-a",
            "turn-a",
            "decision-a",
            "digest-a",
            CognitionLeaseQuoteV1::new("quote-a", "cognition_units", 1).with_authority(
                "owner-a",
                oasis7_runtime::COGNITION_RESOURCE_VERSION_V1,
                "provider_cognition",
                "agent_turn",
                oasis7_runtime::COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION,
                quote_authority,
                driver
                    .execution_world
                    .current_cognition_runtime_binding()
                    .unwrap()
                    .base_world_hash
                    .to_string(),
            ),
        )),
    };
    let reservation = request(
        &identity,
        WorldServicePayloadV1::Scheduler(sign_read_request("scheduler", reserve, &owner).unwrap()),
    );
    commit(&mut driver, 4, reservation.clone());
    assert_eq!(
        driver
            .execution_world
            .current_cognition_base_binding()
            .unwrap(),
        base
    );
    assert_eq!(
        driver.execution_world.capability_authorization_root(),
        authorization_root
    );
    let result_key = correlation::key_digest(&reservation.correlation.key).unwrap();
    let result: CanonicalIntentResultV1 = serde_json::from_value(
        driver
            .execution_world
            .capability_revocation_state()
            .world_service_results[&result_key]
            .clone(),
    )
    .unwrap();
    assert_eq!(result.rejected, None);
    assert_eq!(result.receipt["reserved_amount"], 1);
    commit(&mut driver, 5, reservation.clone());
    assert_eq!(
        driver
            .execution_world
            .capability_revocation_state()
            .world_service_results
            .len(),
        2
    );
    let pinned = super::super::world_service_read::pin(
        &dir.join("records"),
        &dir.join("store"),
        &identity,
        None,
    )
    .unwrap();
    assert_eq!(pinned.commit.position, 5);
    assert_eq!(pinned.world.state().time, base.base_tick);
    let restarted = NodeRuntimeExecutionDriver::new(
        dir.join("state.json"),
        dir.join("world"),
        dir.join("records"),
        dir.join("store"),
    )
    .unwrap();
    assert_eq!(
        restarted
            .execution_world
            .capability_revocation_state()
            .world_service_results[&result_key],
        driver
            .execution_world
            .capability_revocation_state()
            .world_service_results[&result_key]
    );
    // An ordinary tick must invalidate the captured base, despite admin-only
    // commits preserving it. A fresh request key cannot hide that mismatch.
    driver.execution_world.step().unwrap();
    let mut stale = match reservation.signed_payload {
        WorldServicePayloadV1::Scheduler(signed) => signed.request,
        _ => unreachable!(),
    };
    stale.request_id = "stale-reserve".into();
    let stale = request(
        &identity,
        WorldServicePayloadV1::Scheduler(sign_read_request("scheduler", stale, &owner).unwrap()),
    );
    commit(&mut driver, 6, stale.clone());
    let key = correlation::key_digest(&stale.correlation.key).unwrap();
    let result: CanonicalIntentResultV1 = serde_json::from_value(
        driver
            .execution_world
            .capability_revocation_state()
            .world_service_results[&key]
            .clone(),
    )
    .unwrap();
    assert!(result.rejected.unwrap().contains("base binding changed"));
    let _ = fs::remove_dir_all(dir);
}

#[path = "world_service_agent_chat.rs"]
mod canonical_agent_chat;
#[test]
fn service_recipe_preserves_authenticated_origin_consensus_context_and_replay() {
    let private = hex::encode([41u8; 32]);
    let public = sign_read_request("owner", (), &private)
        .unwrap()
        .subject_public_key;
    let mut gameplay = oasis7_legacy_viewer_host::viewer::GameplayActionRequest {
        action_id: oasis7_runtime_world_host::gameplay_actions::ACTION_SCHEDULE_SMELTER_IRON_INGOT
            .into(),
        target_agent_id: "builder-a".into(),
        actor_agent_id: None,
        player_id: "browser-player".into(),
        public_key: Some(public.clone()),
        auth: None,
    };
    gameplay.auth = Some(
        oasis7_legacy_viewer_host::viewer::sign_gameplay_action_auth_proof(
            &gameplay, 7, &public, &private,
        )
        .unwrap(),
    );
    let identity = WorldIdentity {
        world_id: "w1".into(),
        genesis_digest: "fixture-genesis-v1".into(),
    };
    let original = request(
        &identity,
        WorldServicePayloadV1::GameplayJson(serde_json::to_vec(&gameplay).unwrap()),
    );
    let payload = oasis7_world_service::correlation::encode_consensus_intent(&original).unwrap();
    let committed = NodeConsensusAction::from_payload(17, "node-transport", payload).unwrap();
    let mut followup = gameplay.clone();
    followup.auth = None;
    followup.auth = Some(
        oasis7_legacy_viewer_host::viewer::sign_gameplay_action_auth_proof(
            &followup, 8, &public, &private,
        )
        .unwrap(),
    );
    let second = request(
        &identity,
        WorldServicePayloadV1::GameplayJson(serde_json::to_vec(&followup).unwrap()),
    );
    let payload = oasis7_world_service::correlation::encode_consensus_intent(&second).unwrap();
    let batch = vec![
        committed.clone(),
        NodeConsensusAction::from_payload(18, "node-transport", payload).unwrap(),
    ];
    let context = NodeExecutionCommitContext {
        world_id: "w1".into(),
        node_id: "node-a".into(),
        proposer_id: "node-a".into(),
        height: 3,
        slot: 3,
        epoch: 0,
        node_block_hash: "node-h3".into(),
        action_root: compute_consensus_action_root(&batch).unwrap(),
        committed_actions: batch,
        committed_at_unix_ms: 3000,
    };
    let mut world = oasis7_runtime_world_host::world::new();
    for index in 0..4 {
        world.submit_action(Action::RegisterAgent {
            agent_id: format!("queued-{index}"),
            pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
        });
    }
    let (runtime, simulator, bootstrap, mut intents) =
        super::super::driver_replicated_input::decode_committed_actions(&context).unwrap();
    assert!(runtime.is_empty() && simulator.is_empty() && bootstrap.is_none());
    assert_eq!(intents.len(), 2);
    // Duplicate the first request after decoding so committed IDs remain unique.
    intents.insert(1, intents[0].clone());
    let staged = super::super::world_service_cleanup_v2::apply_registered_intents(
        &mut world,
        &context,
        Some(&identity),
        super::super::world_service_cleanup_v2::ServiceBatch::classify(intents, false).unwrap(),
    )
    .unwrap();
    let snapshot = world.snapshot();
    assert_eq!(snapshot.pending_actions.len(), 6);
    assert_eq!(snapshot.pending_actions[4].id, 5);
    let origin = snapshot.pending_actions[4]
        .committed_recipe_origin
        .clone()
        .expect("actual service recipe origin");
    assert_eq!(origin.consensus_action_id, 17);
    assert_eq!(origin.consensus_submitter_player_id, "node-transport");
    assert_eq!(origin.action_payload_hash, committed.payload_hash);
    assert_eq!(origin.committed_height, 3);
    assert_eq!(origin.action_root, context.action_root);
    assert_eq!(origin.submission.verified_player_id, gameplay.player_id);
    assert_eq!(origin.submission.public_key, public);
    assert_eq!(origin.submission.auth_nonce, 7);
    assert_eq!(origin.submission.hosted_registration_nonce, None);
    let (action, submission) =
        gameplay::authenticated_action_with_origin(&world, &serde_json::to_vec(&gameplay).unwrap())
            .unwrap();
    assert_eq!(submission, Some(origin.submission.clone()));
    assert_eq!(snapshot.pending_actions[4].action, action);
    let dir = temp_dir("service-recipe-origin");
    world.save_to_dir(&dir).unwrap();
    let restored = oasis7_runtime_world_host::world::load_from_dir(&dir).unwrap();
    assert_eq!(
        restored.snapshot().pending_actions[4].committed_recipe_origin,
        Some(origin)
    );
    let maximum = 16 << 20;
    // Separate fixture headroom for five concurrent JSON copies. Keep the codec limit unchanged.
    let publication_limit = 64 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(publication_limit, 0).unwrap();
    let allowance = || oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut allowance(),&mut ||false,maximum),Err(e) if e.contains("no correlated event evidence"))
    );
    assert_eq!(pool.used(), 0);
    world.step().unwrap();
    let mut empty = allowance();
    empty.visits_remaining = 0;
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut empty,&mut ||false,maximum),Err(e) if e=="journal visit budget")
    );
    assert_eq!(pool.used(), 0);
    let mut short = allowance();
    short.bytes_remaining = 0;
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut short,&mut ||false,maximum),Err(e) if e=="journal byte budget")
    );
    assert_eq!(pool.used(), 0);
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut allowance(),&mut ||false,1),Err(e) if e=="journal event byte limit")
    );
    assert_eq!(pool.used(), 0);
    {
        use super::super::world_service_execution::paid_diagnostic;
        use oasis7_proto::memory_budget::MemoryClass;
        let reason = "拒绝\n\0";
        let expected = format!("{reason:?}");
        let mut fee = pool.reserve(1, MemoryClass::Ordinary).unwrap();
        assert!(
            paid_diagnostic(
                &reason,
                &pool,
                &mut fee,
                &mut allowance(),
                &mut || false,
                expected.len() - 1
            )
            .is_err()
        );
        assert_eq!(pool.used(), 1);
        assert!(
            paid_diagnostic(
                &reason,
                &pool,
                &mut fee,
                &mut allowance(),
                &mut || pool.used() > 1,
                maximum
            )
            .is_err()
        );
        assert_eq!(pool.used(), 1 + expected.len());
        drop(fee);
        assert_eq!(pool.used(), 0);
        let mut fee = pool.reserve(1, MemoryClass::Ordinary).unwrap();
        let mut budget = allowance();
        budget.bytes_remaining = 2 * u64::try_from(expected.len()).unwrap();
        let output = paid_diagnostic(
            &reason,
            &pool,
            &mut fee,
            &mut budget,
            &mut || false,
            expected.len(),
        )
        .unwrap();
        assert_eq!(output, expected);
        assert_eq!(budget.bytes_remaining, 0);
        assert_eq!(pool.used(), 1 + output.capacity());
    }
    assert_eq!(pool.used(), 0);
    let slots = staged.len()
        * (std::mem::size_of::<CanonicalIntentResultV1>() + std::mem::size_of::<Option<u64>>());
    let pressure = pool
        .reserve(
            publication_limit - slots,
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .unwrap();
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut allowance(),&mut ||false,maximum),Err(e) if e=="journal event memory")
    );
    drop(pressure);
    assert_eq!(pool.used(), 0);
    // Cancel on the first journal visit after event storage is admitted.
    assert!(
        matches!(staged.paid_journal_copy(&world,&pool,&mut allowance(),&mut ||pool.used()>slots,maximum),Err(e) if e=="cancelled journal scan")
    );
    assert_eq!(pool.used(), 0);
    let mut polls = 0;
    let probe = staged
        .paid_journal_copy(
            &world,
            &pool,
            &mut allowance(),
            &mut || {
                polls += 1;
                false
            },
            maximum,
        )
        .unwrap();
    assert_eq!(probe.len(), 2);
    assert_eq!(pool.used(), probe.reserved_bytes());
    let live = pool.used();
    let pressure = pool
        .reserve(
            publication_limit - live,
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .unwrap();
    assert!(
        matches!(probe.publish(world.clone(),&pool,&mut allowance(),&mut ||false,publication_limit),Err(e) if e=="projection memory")
    );
    drop(pressure);
    assert_eq!(pool.used(), 0);
    let retry = staged
        .paid_journal_copy(&world, &pool, &mut allowance(), &mut || false, maximum)
        .unwrap();
    let source = pool.used();
    let mut peak = 0;
    let mut retained = 0;
    // Observe the destination fee, then cancel after the staging fee drops.
    let late = retry.publish(
        world.clone(),
        &pool,
        &mut allowance(),
        &mut || {
            if peak != 0 {
                retained = pool.used();
                return true;
            }
            if pool.used() > source {
                peak = pool.used() - source;
            }
            false
        },
        publication_limit,
    );
    assert!(matches!(late, Err(e) if e=="cancelled projection"));
    assert_eq!(pool.used(), 0);
    assert!(peak > retained && retained > 0);
    let short = staged
        .paid_journal_copy(&world, &pool, &mut allowance(), &mut || false, maximum)
        .unwrap();
    let pressure = pool
        .reserve(
            publication_limit - pool.used() - peak + 1,
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .unwrap();
    let refused = short.publish(world.clone(), &pool, &mut allowance(), &mut || false, peak);
    assert!(matches!(refused,Err(e) if e=="projection memory"));
    assert_eq!(pool.used(), pressure.bytes());
    drop(pressure);
    assert_eq!(pool.used(), 0);
    // Interrupt the final codec checkpoint, then the completed batch.
    for stop in [polls - 1, polls] {
        let mut seen = 0;
        assert!(
            staged
                .paid_journal_copy(
                    &world,
                    &pool,
                    &mut allowance(),
                    &mut || {
                        seen += 1;
                        seen == stop
                    },
                    maximum
                )
                .is_err()
        );
        assert_eq!(seen, stop);
        assert_eq!(pool.used(), 0);
    }
    let mut remaining = allowance();
    let paid = staged
        .paid_journal_copy(&world, &pool, &mut remaining, &mut || false, maximum)
        .unwrap();
    let publication = paid
        .publish(world.clone(), &pool, &mut remaining, &mut || false, peak)
        .unwrap();
    super::super::world_service_execution::finalize_intents(&mut world, staged).unwrap();
    assert!(publication.matches(&world));
    assert_eq!(publication.reserved_bytes(), retained);
    assert_eq!(pool.used(), publication.reserved_bytes());
    drop(publication);
    assert_eq!(pool.used(), 0);
    let key = correlation::key_digest(&original.correlation.key).unwrap();
    assert_eq!(
        key.len(),
        super::super::world_service_execution::RESULT_KEY_BYTES
    );
    let result: CanonicalIntentResultV1 = serde_json::from_value(
        world.capability_revocation_state().world_service_results[&key].clone(),
    )
    .unwrap();
    assert_eq!(result.request, original);
    assert_eq!(result.receipt["runtime_action_id"], 5);
    assert_eq!(
        result.receipt["consensus_action_payload_hash"],
        committed.payload_hash
    );
    // The duplicate must not shift event attribution for the next submission.
    for (intent, consensus_id, runtime_id) in [(&original, 17, 5), (&second, 18, 6)] {
        let key = correlation::key_digest(&intent.correlation.key).unwrap();
        let stored: CanonicalIntentResultV1 = serde_json::from_value(
            world.capability_revocation_state().world_service_results[&key].clone(),
        )
        .unwrap();
        assert_eq!(&stored.request, intent);
        assert_eq!(stored.action_id, consensus_id);
        assert_eq!(stored.receipt["runtime_action_id"], runtime_id);
        // Keep the owned-event serialization as the reference for borrowed receipts.
        let events: Vec<_> = world
            .journal()
            .events
            .iter()
            .filter(|event| event.caused_by == Some(oasis7_runtime::CausedBy::Action(runtime_id)))
            .cloned()
            .collect();
        assert!(!events.is_empty());
        let rejection = events.iter().find_map(|event| match &event.body {
            oasis7_runtime::WorldEventBody::Domain(
                oasis7_runtime::DomainEvent::ActionRejected { action_id, reason },
            ) if *action_id == runtime_id => Some(format!("{reason:?}")),
            _ => None,
        });
        assert_eq!(stored.rejected, rejection);
        assert_eq!(
            stored.receipt["events"],
            serde_json::to_value(events).unwrap()
        );
    }
    let before = serde_json::to_value(world.snapshot()).unwrap();
    let replay = super::super::world_service_execution::apply_intents(
        &mut world,
        &context,
        Some(&identity),
        vec![(17, original), (18, second)],
    )
    .unwrap();
    super::super::world_service_execution::finalize_intents(&mut world, replay).unwrap();
    assert_eq!(serde_json::to_value(world.snapshot()).unwrap(), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[path = "world_service_game_task.rs"]
#[cfg(feature = "test_tier_full")]
mod game_task_tests;
#[path = "world_service_task_requests.rs"]
mod task_requests;
#[path = "world_service_terminal_history.rs"]
mod terminal_history;

#[cfg(unix)]
#[path = "world_service_private_goal.rs"]
#[cfg(feature = "test_tier_full")]
mod private_goal_tests;

#[cfg(unix)]
#[path = "world_service_private_task_context.rs"]
#[cfg(feature = "test_tier_full")]
mod private_task_context_tests;

#[cfg(unix)]
#[path = "world_service_private_task_context_read_race.rs"]
#[cfg(feature = "test_tier_full")]
mod private_task_context_read_race_tests;

#[cfg(unix)]
#[path = "world_service_task_playtest.rs"]
#[cfg(feature = "test_tier_full")]
mod task_playtest;

#[path = "world_service_cognition_rejection.rs"]
#[cfg(feature = "test_tier_full")]
mod cognition_rejection_tests;

#[path = "world_service_safe_alternative.rs"]
#[cfg(feature = "test_tier_full")]
mod safe_alternative;

#[path = "participant_http.rs"]
#[cfg(feature = "test_tier_full")]
mod participant_http;

#[path = "world_service_executor_rotation.rs"]
#[cfg(feature = "test_tier_full")]
mod executor_rotation_tests;

#[path = "participant_devlocal_host.rs"]
#[cfg(feature = "test_tier_full")]
mod participant_devlocal_host;

#[cfg(unix)]
#[path = "world_service_resource_basis_v2.rs"]
#[cfg(feature = "test_tier_full")]
mod resource_basis_v2;

#[allow(unreachable_code, clippy::diverging_sub_expression)]
fn _keep_private_goal_delivery_hook_seam() {
    if false {
        let _ = crate::world_service_api::private_goal::maybe_handle_with_delivery_hook(
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            todo!(),
            || {},
            |_| {},
        );
    }
}

const _: () = {
    let _ = _keep_private_goal_delivery_hook_seam;
};
