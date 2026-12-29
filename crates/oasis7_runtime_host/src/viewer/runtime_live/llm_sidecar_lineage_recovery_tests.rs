use super::*;

#[test]
fn canonical_release_receipt_requires_original_identity_and_accounting() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let context = valid_test_provider_context(&world, "agent-a", "release-turn", "release-request");
    let lease = reserve_test_provider_lease(&mut world, &context);
    let receipt = world.release_cognition_lease(&lease.lease_id).unwrap();
    RuntimeLlmSidecar::validate_service_release_receipt(
        &context.request_context,
        &lease,
        serde_json::to_value(&receipt).unwrap(),
    )
    .unwrap();
    let mut wrong_identity = receipt.clone();
    wrong_identity.agent_turn_id = "different-turn".into();
    wrong_identity.receipt_digest = wrong_identity.recompute_digest();
    assert!(
        RuntimeLlmSidecar::validate_service_release_receipt(
            &context.request_context,
            &lease,
            serde_json::to_value(wrong_identity).unwrap()
        )
        .is_err()
    );
    let mut wrong_accounting = receipt;
    wrong_accounting.released_amount = 0;
    wrong_accounting.receipt_digest = wrong_accounting.recompute_digest();
    assert!(
        RuntimeLlmSidecar::validate_service_release_receipt(
            &context.request_context,
            &lease,
            serde_json::to_value(wrong_accounting).unwrap()
        )
        .is_err()
    );
}

#[test]
fn settled_service_lease_cleanup_preserves_a_newer_mirror() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let original_context =
        valid_test_provider_context(&world, "agent-a", "turn-old", "request-old");
    let original = reserve_test_provider_lease(&mut world, &original_context);
    let newer_context = valid_test_provider_context(&world, "agent-a", "turn-new", "request-new");
    let newer = reserve_test_provider_lease(&mut world, &newer_context);
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar.bind_provider_cognition_lease("agent-a", newer.clone());
    assert!(
        sidecar
            .clear_settled_service_lease(&original_context.request_context, &original)
            .is_err()
    );
    assert_eq!(sidecar.provider_cognition_lease("agent-a"), Some(newer));
    sidecar.bind_provider_cognition_lease("agent-a", original.clone());
    sidecar
        .clear_settled_service_lease(&original_context.request_context, &original)
        .unwrap();
    assert!(sidecar.provider_cognition_lease("agent-a").is_none());
    sidecar
        .clear_settled_service_lease(&original_context.request_context, &original)
        .unwrap();
}
use crate::viewer::runtime_live::{
    ViewerRuntimeLiveServer, ViewerRuntimeLiveServerConfig, WorldScenario,
};

#[path = "llm_sidecar_lineage_generation_recovery_tests.rs"]
mod generation_recovery_tests;

pub(super) fn bound_provider_lease_test_world(agent_ids: &[&str]) -> RuntimeWorld {
    bound_provider_lease_test_world_with_binding(agent_ids, "pending", None)
}

fn bound_provider_lease_test_world_with_binding(
    agent_ids: &[&str],
    finality_status: &str,
    finality_block_hash: Option<String>,
) -> RuntimeWorld {
    let mut world = crate::world::new();
    world
        .bind_cognition_runtime(
            "lease-recovery-world",
            "lease-recovery-branch",
            0,
            finality_block_hash,
            finality_status,
            0,
        )
        .expect("Runtime cognition binding");
    for agent_id in agent_ids {
        world.submit_action(RuntimeAction::RegisterAgent {
            agent_id: (*agent_id).to_string(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    world.step().expect("register Runtime agents");
    for agent_id in agent_ids {
        world
            .install_test_provider_capability_fixture_without_cognition_balance(agent_id)
            .expect("install Runtime provider capability fixture");
        world
            .provision_cognition_for_agent(
                agent_id,
                format!("runtime-test-provision:{agent_id}"),
                "runtime-test-authority",
                128,
            )
            .expect("provision Runtime cognition allowance");
    }
    world
}

fn reserve_test_provider_lease(
    world: &mut RuntimeWorld,
    context: &cognition_context::ProviderContextState,
) -> crate::runtime::CognitionLeaseV1 {
    crate::viewer::runtime_live::control_plane::llm_sidecar::async_support::reserve_provider_cognition_lease(
        world, context,
    )
    .expect("reserve Runtime cognition lease")
}

pub(super) fn valid_test_provider_context(
    world: &RuntimeWorld,
    agent_id: &str,
    agent_turn_id: &str,
    decision_request_id: &str,
) -> cognition_context::ProviderContextState {
    let mut context = test_provider_context(agent_id, agent_turn_id, decision_request_id, 1);
    let request = &mut context.request_context;
    request.runtime_binding.base_world_hash =
        crate::simulator::h_v1("oasis7.cognition.test.world.v1", &agent_id);
    request.runtime_binding.runtime_manifest_hash =
        crate::simulator::h_v1("oasis7.cognition.test.manifest.v1", &agent_id);
    request.observation_digest = crate::simulator::h_v1(
        "oasis7.cognition.test.observation.v1",
        &request.base_decision_request.observation,
    );
    let persisted_invocation = world
        .capability_invocation_contexts()
        .values()
        .find(|context| {
            matches!(
                &context.subject,
                oasis7_wasm_abi::CapabilitySubject::Agent { agent_id: subject_id, .. }
                    if subject_id == agent_id
            ) && context.presenter.presenter_kind == "provider"
        })
        .cloned()
        .expect("Runtime provider invocation fixture");
    let (catalog, invocation) = world
        .capability_context_for_agent(
            agent_id,
            persisted_invocation.presenter.clone(),
            persisted_invocation.response_nonce.clone(),
        )
        .expect("Runtime provider capability projection");
    request.base_decision_request.capability_catalog = Some(catalog.clone());
    request.base_decision_request.capability_invocation_context = Some(invocation.clone());
    request.capability_catalog_digest = crate::simulator::h_v1(
        crate::simulator::COGNITION_CAPABILITY_CATALOG_DOMAIN,
        &catalog,
    );
    request.capability_invocation_context_digest = crate::simulator::h_v1(
        crate::simulator::COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN,
        &invocation,
    );
    request.memory_snapshot_digest =
        crate::simulator::h_v1("oasis7.cognition.test.memory.v1", &agent_id);
    request.goal_snapshot_digest =
        crate::simulator::h_v1("oasis7.cognition.test.goal.v1", &agent_id);
    request.continuation_digest =
        crate::simulator::h_v1("oasis7.cognition.test.continuation.v1", &agent_id);
    request.runtime_binding = world
        .current_cognition_runtime_binding()
        .expect("Runtime cognition binding");
    request.request_digest = request.request_digest();
    context.turn_context.request_digest = request.request_digest.clone();
    context
}

fn provider_context_with_owner_binding(
    mut context: cognition_context::ProviderContextState,
    owner_binding: &str,
) -> cognition_context::ProviderContextState {
    let request = &mut context.request_context;
    let invocation = request
        .base_decision_request
        .capability_invocation_context
        .as_mut()
        .expect("provider invocation context");
    if let oasis7_wasm_abi::CapabilitySubject::Agent {
        owner_binding: current,
        ..
    } = &mut invocation.subject
    {
        *current = owner_binding.to_string();
    }
    let catalog = request
        .base_decision_request
        .capability_catalog
        .as_mut()
        .expect("provider capability catalog");
    catalog.subject = invocation.subject.clone();
    request.capability_catalog_digest = crate::simulator::h_v1(
        crate::simulator::COGNITION_CAPABILITY_CATALOG_DOMAIN,
        catalog,
    );
    request.capability_invocation_context_digest = crate::simulator::h_v1(
        crate::simulator::COGNITION_CAPABILITY_INVOCATION_CONTEXT_DOMAIN,
        invocation,
    );
    request.request_digest = request.request_digest();
    context.turn_context.request_digest = request.request_digest.clone();
    context
}

#[test]
fn provider_lease_uses_runtime_owner_binding_and_rejects_cross_owner_reuse() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let context_a =
        valid_test_provider_context(&world, "agent-a", "turn-owner-a", "request-owner-a");
    let payer_a = payer_support::provider_payer_id(&context_a.request_context)
        .expect("Runtime owner binding A");
    let lease_a = reserve_test_provider_lease(&mut world, &context_a);
    assert_eq!(payer_a, "runtime-test-owner:agent-a");
    assert_eq!(lease_a.account_id, payer_a);
    assert_eq!(lease_a.quote.payer_id, payer_a);
    assert_ne!(lease_a.account_id, context_a.request_context.agent_subject);

    let context_b = provider_context_with_owner_binding(context_a.clone(), "authorized-owner-b");
    let payer_b = payer_support::provider_payer_id(&context_b.request_context)
        .expect("Runtime owner binding B");
    assert_ne!(
        payer_a, payer_b,
        "owner bindings must partition lease identity"
    );
    let mut sidecar = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    sidecar
        .provider_contexts
        .insert("agent-a".to_string(), context_b);
    sidecar
        .provider_cognition_leases
        .insert("agent-a".to_string(), lease_a);
    sidecar.provider_wait_until.insert("agent-a".to_string(), 0);
    let economy_before = world
        .cognition_economy()
        .expect("read economy before reuse");
    let error = sidecar
        .release_due_provider_waits(&mut world)
        .expect_err("cross-owner lease reuse must fail closed");
    assert!(error.contains("cognition lease identity mismatch"));
    assert_eq!(
        world.cognition_economy().expect("read economy after reuse"),
        economy_before,
        "cross-owner rejection must not emit an economic receipt"
    );
}

#[test]
fn provider_lineage_restore_fences_cross_request_lease_before_dispatch() {
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let old_context = valid_test_provider_context(&world, "agent-a", "turn-old", "request-old");
    let new_context = valid_test_provider_context(&world, "agent-a", "turn-new", "request-new");
    let old_lease = reserve_test_provider_lease(&mut world, &old_context);
    let path = std::env::temp_dir().join(format!(
        "oasis7-viewer-provider-lineage-cross-lease-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let mut first = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    first.configure_provider_lineage_store(path.clone());
    first.provider_agent_ids.insert("agent-a".to_string());
    first
        .provider_contexts
        .insert("agent-a".to_string(), new_context.clone());
    first
        .provider_active_turns
        .insert("agent-a".to_string(), new_context);
    first
        .provider_cognition_leases
        .insert("agent-a".to_string(), old_lease);
    first
        .persist_provider_lineage()
        .expect("persist cross-request provider lease");
    let economy_before = world
        .cognition_economy()
        .expect("read economy before restore");

    let mut restarted = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
    restarted.configure_provider_lineage_store(path.clone());
    restarted.hydrate_provider_lineage(&world);
    assert!(
        restarted
            .provider_lineage_recovery_pending
            .as_deref()
            .is_some_and(|reason| reason.contains("provider cognition lease")),
        "cross-request lease must create a durable recovery fence"
    );
    assert!(
        restarted.provider_cognition_leases.is_empty(),
        "invalid lease must not become an installed provider authority"
    );
    let facts = AgentObservationView::empty();
    let error = restarted
        .prepare_provider_request_contexts(&mut world, &facts, "lease-recovery-world")
        .expect_err("recovery fence must block provider dispatch");
    assert!(error.contains("provider lineage recovery fenced"));
    assert_eq!(
        world
            .cognition_economy()
            .expect("read economy after restore"),
        economy_before,
        "restore fencing must not mutate Runtime economy"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn binding_changed_restore_releases_stale_lease_and_reconciles_checkpoint_retry() {
    let base_old_world = bound_provider_lease_test_world(&["agent-a"]).with_cognition_scheduler(
        serde_json::from_value(serde_json::json!({
            "schema_version": "scheduler-policy.v1",
            "max_total_wakes_per_tick": 8,
            "max_wakes_per_agent_per_tick": 1,
            "aging_after_ticks": 2,
            "max_starvation_ticks": 4,
            "initial_priority": 0,
            "comparator": "deadline_due_desc,next_wake_tick_asc,effective_priority_desc,starvation_deadline_tick_asc,cursor_distance_asc,agent_id_asc,continuation_id_asc,wake_seq_asc",
            "service_order": "stable_round_robin"
        }))
        .expect("decode binding-change scheduler policy"),
        8,
    );
    for inject_checkpoint_blocker in [false, true] {
        let mut old_world = base_old_world.clone();
        let old_context =
            valid_test_provider_context(&old_world, "agent-a", "turn-old", "request-old");
        let old_lease = reserve_test_provider_lease(&mut old_world, &old_context);
        let old_binding = old_world
            .current_cognition_runtime_binding()
            .expect("old Runtime cognition binding");
        let path = std::env::temp_dir().join(format!(
            "oasis7-viewer-provider-lineage-binding-{}-{}-{}.json",
            inject_checkpoint_blocker,
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let blocked_backup = path.with_extension(format!("blocked-backup-{}", std::process::id()));
        let mut first = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
        first.configure_provider_lineage_store(path.clone());
        first.provider_agent_ids.insert("agent-a".to_string());
        first
            .provider_contexts
            .insert("agent-a".to_string(), old_context);
        first
            .provider_cognition_leases
            .insert("agent-a".to_string(), old_lease.clone());
        first.provider_lineage_binding = Some(old_binding);
        first
            .persist_provider_lineage()
            .expect("persist stale binding checkpoint");

        let mut new_world = old_world.clone();
        new_world
            .invalidate_cognition_for_reorg(1)
            .expect("authorize binding change");
        new_world
            .bind_cognition_runtime(
                "lease-recovery-world",
                "lease-recovery-branch",
                0,
                None,
                "pending",
                1,
            )
            .expect("bind new Runtime cognition identity");

        let mut restarted = RuntimeLlmSidecar::new(ViewerLiveDecisionMode::Llm);
        restarted.configure_provider_lineage_store(path.clone());
        restarted
            .restore_provider_lineage(&new_world)
            .expect("restore binding-changed provider lineage");
        assert!(restarted.provider_stale_replans.contains_key("agent-a"));
        assert_eq!(
            restarted.provider_cognition_leases.get("agent-a"),
            Some(&old_lease)
        );

        let facts = AgentObservationView::empty();
        if inject_checkpoint_blocker {
            restarted
                .install_test_provider_lineage_checkpoint_blocker()
                .expect("install checkpoint blocker");
            let error = restarted
                .prepare_provider_request_contexts(&mut new_world, &facts, "lease-recovery-world")
                .expect_err("checkpoint failure must retain retryable stale identity");
            assert!(error.contains("stale provider cognition lease cleanup persistence failed"));
            assert_eq!(
                new_world
                    .cognition_economy()
                    .expect("read Runtime economy")
                    .leases[old_lease.lease_id.as_str()]
                .status,
                crate::runtime::CognitionLeaseStatusV1::Released
            );
            assert!(restarted.provider_cognition_leases.contains_key("agent-a"));
            std::fs::remove_dir(&path).expect("remove checkpoint blocker");
        }

        restarted
            .prepare_provider_request_contexts(&mut new_world, &facts, "lease-recovery-world")
            .expect("stale lease cleanup must complete before provider dispatch");
        let economy = new_world
            .cognition_economy()
            .expect("read economy after stale lease cleanup");
        assert_eq!(
            economy.leases[old_lease.lease_id.as_str()].status,
            crate::runtime::CognitionLeaseStatusV1::Released
        );
        assert_eq!(
            economy
                .receipts
                .values()
                .filter(|receipt| receipt.operation == "release")
                .count(),
            1
        );
        assert!(restarted.provider_cognition_leases.is_empty());
        let checkpoint: serde_json::Value = serde_json::from_slice(
            &std::fs::read(&path).expect("read cleaned binding-change checkpoint"),
        )
        .expect("decode cleaned binding-change checkpoint");
        assert!(
            checkpoint["provider_cognition_leases"]
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        );
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(blocked_backup);
    }
}

#[test]
fn stale_replan_exhaustion_cleans_restored_lease_before_terminal_return() {
    let _env_guard = crate::viewer::runtime_live::canonical_runtime_provider_env_lock()
        .lock()
        .expect("provider env lock");
    let mut world = bound_provider_lease_test_world(&["agent-a"]);
    let context =
        valid_test_provider_context(&world, "agent-a", "turn-stale-max", "request-stale-max");
    let lease = reserve_test_provider_lease(&mut world, &context);
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
    )
    .expect("Runtime live server");
    server.world.replace_test_world(world);
    server
        .llm_sidecar
        .provider_agent_ids
        .insert("agent-a".to_string());
    server
        .llm_sidecar
        .provider_contexts
        .insert("agent-a".to_string(), context);
    server
        .llm_sidecar
        .provider_cognition_leases
        .insert("agent-a".to_string(), lease.clone());
    for count in 1..=3 {
        assert!(server.llm_sidecar.schedule_provider_stale_replan(
            "agent-a",
            format!("turn-stale-max-{count}").as_str(),
            format!("request-stale-max-{count}").as_str(),
        ));
    }
    assert!(!server.llm_sidecar.schedule_provider_stale_replan(
        "agent-a",
        "turn-stale-max-overflow",
        "request-stale-max-overflow",
    ));

    server
        .enqueue_llm_action_from_sidecar()
        .expect_err("stale replan exhaustion must remain a terminal result");
    assert!(
        server.llm_sidecar.provider_cognition_leases.is_empty(),
        "exhaustion must clean the restored stale lease before returning"
    );
    assert_eq!(
        server
            .world
            .test_world()
            .cognition_economy()
            .expect("read economy after stale replan exhaustion")
            .leases
            .get(lease.lease_id.as_str())
            .expect("stale lease remains durable")
            .status,
        crate::runtime::CognitionLeaseStatusV1::Released,
        "stale replan exhaustion must release the old Runtime reservation"
    );
}

#[path = "llm_sidecar_service_orphan_recovery_tests.rs"]
mod service_orphan_recovery_tests;

#[path = "llm_sidecar_lineage_recovery_settlement_and_quarantine_tests.rs"]
mod llm_sidecar_lineage_recovery_settlement_and_quarantine_tests;
