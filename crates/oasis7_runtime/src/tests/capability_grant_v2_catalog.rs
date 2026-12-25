//! World-owned capability catalog/context projection tests.

use super::super::*;
use super::capability_grant_v2::*;
use super::capability_grant_v2_fixture::fixture_world_with_provider_invocation;
use oasis7_wasm_abi::CapabilityPresenter;
use serde_json::json;

pub(super) fn budget_account_snapshot(world: &World) -> CapabilityBudgetAccount {
    assert_eq!(
        world.capability_budget_accounts().len(),
        1,
        "fixture has one subject/grant budget account"
    );
    world
        .capability_budget_accounts()
        .values()
        .next()
        .cloned()
        .expect("fixture budget account")
}

#[test]
fn world_emits_subject_bound_capability_context_from_live_grants() {
    let mut world = fixture_world();
    let command_grant = signed_grant(grant_json(json!({
        "grant_nonce": "command-grant-nonce-1"
    })));
    world
        .register_capability_grant_v2(command_grant.clone())
        .expect("register command grant for runtime catalog");
    let presenter = CapabilityPresenter {
        presenter_id: PRESENTER_ID.to_string(),
        presenter_kind: "provider".to_string(),
        session_id: Some("provider-session-1".to_string()),
        attestation_ref: None,
    };

    let (catalog, invocation) = world
        .capability_context_for_agent(SUBJECT_ID, presenter.clone(), "response-nonce-1")
        .expect("derive live capability catalog and invocation context");

    catalog.validate().expect("catalog is valid");
    assert_eq!(
        catalog.snapshot_id,
        catalog.canonical_hash().expect("catalog hash")
    );
    assert_eq!(catalog.world_id, WORLD_ID);
    assert_eq!(catalog.branch_id, BRANCH_ID);
    assert_eq!(catalog.finality_epoch, 4);
    assert_eq!(catalog.logical_tick, world.state().time);
    assert_eq!(catalog.subject, command_grant.subject);
    assert_eq!(catalog.presenter, presenter);
    assert!(
        catalog
            .entries
            .iter()
            .any(|entry| entry.module_id == MODULE_ID
                && entry.module_version == MODULE_VERSION
                && entry.command == "observe"
                && entry.eligible_grant_ids == vec![command_grant.grant_id.clone()])
    );
    assert_eq!(invocation.grant_id, command_grant.grant_id);
    assert_eq!(invocation.subject, catalog.subject);
    assert_eq!(invocation.presenter, catalog.presenter);
    assert_eq!(invocation.audience, catalog.audience);
    assert_eq!(invocation.catalog_snapshot_id, catalog.snapshot_id);
    assert_eq!(invocation.module_id, MODULE_ID);
    assert_eq!(invocation.module_version, MODULE_VERSION);
    assert_eq!(invocation.response_nonce, "response-nonce-1");
}

#[test]
fn world_rejects_capability_context_without_a_live_command_grant() {
    let world = fixture_world();
    let presenter = CapabilityPresenter {
        presenter_id: PRESENTER_ID.to_string(),
        presenter_kind: "provider".to_string(),
        session_id: Some("provider-session-1".to_string()),
        attestation_ref: None,
    };
    let error = world
        .capability_context_for_agent(SUBJECT_ID, presenter, "response-nonce-1")
        .expect_err("effect-only grants must not become command context");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
}

#[test]
fn minimal_provider_fixture_has_finalized_authority_and_persisted_invocation() {
    let (world, grant, catalog, invocation) = fixture_world_with_provider_invocation();
    assert_eq!(world.capability_grants_v2().len(), 2);
    assert_eq!(world.capability_authorization_root().len(), 64);
    assert_eq!(grant.status, "verified");
    assert_eq!(grant.audience.world_id, WORLD_ID);
    assert_eq!(catalog.world_id, WORLD_ID);
    assert!(
        world
            .capability_invocation_contexts()
            .values()
            .any(|stored| stored == &invocation)
    );
    assert_eq!(invocation.presenter.presenter_kind, "provider");
    assert_eq!(
        invocation.presenter.session_id.as_deref(),
        Some("provider-session-fixture")
    );
}

#[test]
fn trusted_and_governed_commands_isolate_dual_instances_and_reject_cross_instance_replay() {
    use oasis7_agent_api::{
        ContinuousAgentTurnContextV1, Digest32, GoalSnapshotV1, MemoryContextSnapshotV1,
    };
    use oasis7_wasm_abi::{ModuleCallFailure, ModuleCallInput, ModuleCallRequest, ModuleOutput};

    struct StatefulCaptureSandbox {
        inputs: Vec<ModuleCallInput>,
        outputs: std::collections::VecDeque<Vec<u8>>,
    }
    impl oasis7_wasm_abi::ModuleSandbox for StatefulCaptureSandbox {
        fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
            let decoded: ModuleCallInput =
                serde_cbor::from_slice(&request.input).expect("decode sandbox call input");
            self.inputs.push(decoded);
            let next_state = self.outputs.pop_front().expect("configured output state");
            Ok(ModuleOutput {
                new_state: Some(next_state),
                effects: Vec::new(),
                emits: Vec::new(),
                tick_lifecycle: None,
                output_bytes: 32,
            })
        }
    }

    let mut world = fixture_world();
    let wasm_hash = world
        .active_module_manifest(MODULE_ID)
        .expect("active weather module")
        .wasm_hash
        .clone();
    world.state.module_instances.clear();
    for (instance_id, owner) in [("inst-a", "owner-a"), ("inst-b", "owner-b")] {
        world.state.module_instances.insert(
            instance_id.to_string(),
            crate::state::ModuleInstanceState {
                instance_id: instance_id.to_string(),
                module_id: MODULE_ID.to_string(),
                module_version: MODULE_VERSION.to_string(),
                wasm_hash: wasm_hash.clone(),
                owner_agent_id: owner.to_string(),
                install_target: Default::default(),
                active: true,
                installed_at: world.state().time,
            },
        );
    }

    let grant_a = signed_grant(grant_json(json!({
        "grant_nonce": "dual-inst-grant-a",
        "audience": {
            "target_kind": "module_instance",
            "target_id": "inst-a"
        }
    })));
    let grant_b = signed_grant(grant_json(json!({
        "grant_nonce": "dual-inst-grant-b",
        "audience": {
            "target_kind": "module_instance",
            "target_id": "inst-b"
        }
    })));
    world
        .register_capability_grant_v2(grant_a.clone())
        .expect("register grant for inst-a");
    world
        .register_capability_grant_v2(grant_b.clone())
        .expect("register grant for inst-b");
    install_budget_for_grant(&mut world, &grant_a, 128);
    install_budget_for_grant(&mut world, &grant_b, 128);

    let presenter = CapabilityPresenter {
        presenter_id: PRESENTER_ID.to_string(),
        presenter_kind: "provider".to_string(),
        session_id: Some("provider-session-dual".to_string()),
        attestation_ref: None,
    };

    fn install_instance_context_bound(
        world: &mut World,
        mut catalog: oasis7_wasm_abi::CapabilityCatalogSnapshot,
        mut ctx: CapabilityInvocationContext,
    ) -> oasis7_wasm_abi::CapabilityCatalogSnapshot {
        let mut probe = world.clone();
        probe
            .install_capability_invocation_context(ctx.clone())
            .expect("probe install instance invocation context");
        let expected_head = probe
            .journal()
            .events
            .last()
            .map(|event| event.id)
            .unwrap_or(0);
        if catalog.world_head != expected_head {
            catalog.world_head = expected_head;
            catalog.snapshot_id = catalog
                .canonical_hash()
                .expect("recompute head-bound catalog snapshot hash");
            ctx.catalog_snapshot_id = catalog.snapshot_id.clone();
        }
        world
            .install_capability_invocation_context(ctx)
            .expect("install head-bound instance invocation context");
        catalog
    }

    // Multi-instance projection enumerates both audiences deterministically.
    let projected = world
        .capability_contexts_for_agent(SUBJECT_ID, presenter.clone(), "dual-turn")
        .expect("project per-instance capability catalogs for dual-instance agent");
    assert_eq!(projected.len(), 2);
    assert_eq!(projected[0].0.audience.target_id.as_deref(), Some("inst-a"));
    assert_eq!(projected[0].1.response_nonce, "dual-turn:instance:inst-a");
    assert_eq!(projected[1].0.audience.target_id.as_deref(), Some("inst-b"));
    assert_eq!(projected[1].1.response_nonce, "dual-turn:instance:inst-b");

    // World-scoped grant is rejected as ambiguous when two active instances exist.
    let mut never_called = RecordingSandbox::default();
    {
        let mut world_ambig = world.clone();
        let world_grant = signed_grant(grant_json(json!({
            "grant_nonce": "ambiguous-world-grant"
        })));
        install_budget_for_grant(&mut world_ambig, &world_grant, 128);
        let (world_cat, world_resp) = prepared_invocation(
            &world_ambig,
            &world_grant,
            catalog_json(json!({})),
            response_json(json!({ "response_nonce": "nonce-world-ambiguous" })),
        );
        install_invocation_context(&mut world_ambig, &world_grant, &world_cat, &world_resp);
        assert!(
            world_ambig
                .execute_trusted_module_command(
                    world_grant,
                    world_cat,
                    world_resp,
                    &mut (),
                    &mut never_called,
                )
                .is_err()
        );
        assert_eq!(never_called.calls, 0);
    }

    let baseline_snapshot = world.snapshot();

    // Derive and install explicit per-instance context for inst-a (turn 1).
    let (cat_a1, ctx_a1) = world
        .capability_context_for_agent_on_instance(
            SUBJECT_ID,
            "inst-a",
            presenter.clone(),
            "nonce-inst-a-1",
        )
        .expect("derive context for inst-a");
    let cat_a1 = install_instance_context_bound(&mut world, cat_a1, ctx_a1);
    let resp_a1 = prepared_response(
        response_json(json!({
            "response_nonce": "nonce-inst-a-1",
            "presenter": { "session_id": "provider-session-dual" },
            "audience": { "target_kind": "module_instance", "target_id": "inst-a" }
        })),
        &cat_a1,
    );

    // Cross-instance audience mismatch (grant_a presented for inst-b response) fails closed before sandbox.
    let mut mismatched_resp = resp_a1.clone();
    mismatched_resp.audience.target_id = Some("inst-b".to_string());
    assert!(
        world
            .execute_trusted_module_command(
                grant_a.clone(),
                cat_a1.clone(),
                mismatched_resp,
                &mut (),
                &mut never_called,
            )
            .is_err()
    );
    assert_eq!(never_called.calls, 0);

    // Execute inst-a -> b"a-state-1", then inst-b -> b"b-state-1", then inst-a (via governed lane) -> b"a-state-2".
    let mut sandbox = StatefulCaptureSandbox {
        inputs: Vec::new(),
        outputs: std::collections::VecDeque::from([
            b"a-state-1".to_vec(),
            b"b-state-1".to_vec(),
            b"a-state-2".to_vec(),
        ]),
    };
    let receipt_a1 = world
        .execute_trusted_module_command(grant_a.clone(), cat_a1, resp_a1, &mut (), &mut sandbox)
        .expect("commit trusted command on inst-a");
    assert_eq!(receipt_a1.decision, "accepted");

    let (cat_b1, ctx_b1) = world
        .capability_context_for_agent_on_instance(
            SUBJECT_ID,
            "inst-b",
            presenter.clone(),
            "nonce-inst-b-1",
        )
        .expect("derive context for inst-b");
    let cat_b1 = install_instance_context_bound(&mut world, cat_b1, ctx_b1);
    let resp_b1 = prepared_response(
        response_json(json!({
            "response_nonce": "nonce-inst-b-1",
            "presenter": { "session_id": "provider-session-dual" },
            "audience": { "target_kind": "module_instance", "target_id": "inst-b" }
        })),
        &cat_b1,
    );
    let receipt_b1 = world
        .execute_trusted_module_command(grant_b, cat_b1, resp_b1, &mut (), &mut sandbox)
        .expect("commit trusted command on inst-b");
    assert_eq!(receipt_b1.decision, "accepted");

    // Governed lane on inst-a: cross-instance quote (`instance_id: "inst-b"`) is rejected with 0 sandbox calls;
    // matching quote (`instance_id: "inst-a"`) sees b"a-state-1" and commits b"a-state-2".
    let (cat_a2, ctx_a2) = world
        .capability_context_for_agent_on_instance(SUBJECT_ID, "inst-a", presenter, "nonce-inst-a-2")
        .expect("derive second context for inst-a");
    let cat_a2 = install_instance_context_bound(&mut world, cat_a2, ctx_a2);
    let resp_a2 = prepared_response(
        response_json(json!({
            "response_nonce": "nonce-inst-a-2",
            "presenter": { "session_id": "provider-session-dual" },
            "audience": { "target_kind": "module_instance", "target_id": "inst-a" }
        })),
        &cat_a2,
    );
    let turn_ctx = ContinuousAgentTurnContextV1 {
        agent_id: SUBJECT_ID.to_string(),
        agent_session_id: "session.p3-1".to_string(),
        agent_turn_id: "turn.inst-a-2".to_string(),
        decision_request_id: "request.inst-a-2".to_string(),
        request_digest: Digest32::from(format!("blake3:{}", "b".repeat(64))),
        memory_snapshot: MemoryContextSnapshotV1::empty("session_private"),
        goal_snapshot: GoalSnapshotV1::empty(),
        continuation: None,
    };
    let wrong_instance_quote = json!({
        "schema_version": "module-command-cost-quote.v1",
        "quote_id": "quote.wrong-inst",
        "quote_digest": format!("blake3:{}", "1".repeat(64)),
        "units": 1,
        "valid_until_tick": 100,
        "module_id": MODULE_ID,
        "module_version": MODULE_VERSION,
        "instance_id": "inst-b",
        "schema_hash": SCHEMA_HASH
    });
    let omitted_instance_quote = json!({
        "schema_version": "module-command-cost-quote.v1",
        "quote_id": "quote.omitted-inst",
        "quote_digest": format!("blake3:{}", "3".repeat(64)),
        "units": 1,
        "valid_until_tick": 100,
        "module_id": MODULE_ID,
        "module_version": MODULE_VERSION,
        "schema_hash": SCHEMA_HASH
    });
    let omitted_rejected = world
        .execute_governed_module_command(
            grant_a.clone(),
            cat_a2.clone(),
            resp_a2.clone(),
            turn_ctx.clone(),
            omitted_instance_quote,
            &mut never_called,
        )
        .expect(
            "omitted-instance quote on module_instance audience returns deterministic rejection",
        );
    assert_eq!(omitted_rejected["disposition"], "rejected");
    assert_eq!(omitted_rejected["reject_reason"], "runtime_denied");
    assert_eq!(never_called.calls, 0);

    let rejected = world
        .execute_governed_module_command(
            grant_a.clone(),
            cat_a2.clone(),
            resp_a2.clone(),
            turn_ctx.clone(),
            wrong_instance_quote,
            &mut never_called,
        )
        .expect("wrong-instance quote returns deterministic rejection");
    assert_eq!(rejected["disposition"], "rejected");
    assert_eq!(rejected["reject_reason"], "runtime_denied");
    assert_eq!(never_called.calls, 0);

    let valid_instance_quote = json!({
        "schema_version": "module-command-cost-quote.v1",
        "quote_id": "quote.inst-a-2",
        "quote_digest": format!("blake3:{}", "2".repeat(64)),
        "units": 1,
        "valid_until_tick": 100,
        "module_id": MODULE_ID,
        "module_version": MODULE_VERSION,
        "instance_id": "inst-a",
        "schema_hash": SCHEMA_HASH
    });
    let preview = world
        .preview_governed_module_command(
            grant_a.clone(),
            cat_a2.clone(),
            resp_a2.clone(),
            turn_ctx.clone(),
            valid_instance_quote.clone(),
        )
        .expect("preview inst-a command");
    assert_eq!(preview["disposition"], "preview");

    let committed = world
        .execute_governed_module_command(
            grant_a,
            cat_a2,
            resp_a2,
            turn_ctx,
            valid_instance_quote,
            &mut sandbox,
        )
        .expect("commit governed command on inst-a");
    assert_eq!(committed["disposition"], "committed");

    assert_eq!(sandbox.inputs.len(), 3);
    assert_eq!(sandbox.inputs[0].state.as_deref(), Some([].as_slice()));
    assert_eq!(sandbox.inputs[1].state.as_deref(), Some([].as_slice()));
    assert_eq!(
        sandbox.inputs[2].state.as_deref(),
        Some(b"a-state-1".as_slice()),
        "inst-a must read its own prior state, isolated from inst-b"
    );
    assert_eq!(
        world.state().module_states.get("inst-a"),
        Some(&b"a-state-2".to_vec())
    );
    assert_eq!(
        world.state().module_states.get("inst-b"),
        Some(&b"b-state-1".to_vec())
    );
    assert!(!world.state().module_states.contains_key(MODULE_ID));

    // Snapshot restore + canonical journal replay preserves dual-instance state and authz root.
    let replayed = World::from_snapshot(baseline_snapshot, world.journal().clone())
        .expect("replay dual-instance trusted command journal");
    assert_eq!(
        replayed.state().module_states.get("inst-a"),
        Some(&b"a-state-2".to_vec())
    );
    assert_eq!(
        replayed.state().module_states.get("inst-b"),
        Some(&b"b-state-1".to_vec())
    );
    assert_eq!(
        replayed.capability_authorization_root(),
        world.capability_authorization_root()
    );
    assert_eq!(
        replayed.current_state_root_hash().unwrap(),
        world.current_state_root_hash().unwrap()
    );
}

#[test]
fn trusted_command_executes_and_replays_against_pinned_non_active_version_instance() {
    let mut world = fixture_world();
    let v1_manifest = world
        .active_module_manifest(MODULE_ID)
        .expect("active v1 weather module")
        .clone();
    let mut v2_manifest = v1_manifest.clone();
    v2_manifest.version = "2.0.0".to_string();
    let v2_bytes = b"weather-module-v2-pinned-instance-artifact";
    v2_manifest.wasm_hash = util::sha256_hex(v2_bytes);
    v2_manifest.artifact_identity =
        Some(super::signed_test_artifact_identity(&v2_manifest.wasm_hash));
    world
        .register_module_artifact(v2_manifest.wasm_hash.clone(), v2_bytes)
        .expect("register v2 artifact");
    let register_only = oasis7_wasm_abi::ModuleChangeSet {
        register: vec![v2_manifest.clone()],
        ..Default::default()
    };
    let proposal = world
        .propose_manifest_update(
            Manifest {
                version: world.manifest().version + 1,
                content: json!({ "module_changes": register_only }),
            },
            "tester",
        )
        .expect("propose v2 module registration");
    world.shadow_proposal(proposal).unwrap();
    world
        .approve_proposal(proposal, "tester", ProposalDecision::Approve)
        .unwrap();
    world.apply_proposal(proposal).unwrap();
    assert_eq!(
        world
            .active_module_manifest(MODULE_ID)
            .expect("global active remains v1")
            .version,
        MODULE_VERSION
    );

    world.state.module_instances.clear();
    world.state.module_instances.insert(
        "inst-v1".to_string(),
        crate::state::ModuleInstanceState {
            instance_id: "inst-v1".to_string(),
            module_id: MODULE_ID.to_string(),
            module_version: MODULE_VERSION.to_string(),
            wasm_hash: v1_manifest.wasm_hash.clone(),
            owner_agent_id: "owner-v1".to_string(),
            install_target: Default::default(),
            active: true,
            installed_at: world.state().time,
        },
    );
    world.state.module_instances.insert(
        "inst-v2".to_string(),
        crate::state::ModuleInstanceState {
            instance_id: "inst-v2".to_string(),
            module_id: MODULE_ID.to_string(),
            module_version: "2.0.0".to_string(),
            wasm_hash: v2_manifest.wasm_hash.clone(),
            owner_agent_id: "owner-v2".to_string(),
            install_target: Default::default(),
            active: true,
            installed_at: world.state().time,
        },
    );

    let grant_v2 = signed_grant(grant_json(json!({
        "grant_nonce": "pinned-v2-instance-grant",
        "scope": {
            "module_id": MODULE_ID,
            "module_version": "2.0.0"
        },
        "audience": {
            "target_kind": "module_instance",
            "target_id": "inst-v2"
        }
    })));
    world
        .register_capability_grant_v2(grant_v2.clone())
        .expect("register grant for pinned v2 instance");
    install_budget_for_grant(&mut world, &grant_v2, 64);

    let presenter = CapabilityPresenter {
        presenter_id: PRESENTER_ID.to_string(),
        presenter_kind: "provider".to_string(),
        session_id: Some("provider-session-v2".to_string()),
        attestation_ref: None,
    };
    let (catalog_v2, ctx_v2) = world
        .capability_context_for_agent_on_instance(
            SUBJECT_ID,
            "inst-v2",
            presenter,
            "nonce-pinned-v2",
        )
        .expect("derive context for pinned v2 instance");
    let baseline = world.snapshot();

    let response_v2 = prepared_response(
        response_json(json!({
            "response_nonce": "nonce-pinned-v2",
            "presenter": { "session_id": "provider-session-v2" },
            "audience": { "target_kind": "module_instance", "target_id": "inst-v2" },
            "selected_entry": { "module_version": "2.0.0" }
        })),
        &catalog_v2,
    );
    let mut sandbox = RecordingSandbox::default();
    let receipt = world
        .execute_trusted_module_command_with_context(
            grant_v2,
            catalog_v2,
            response_v2,
            ctx_v2,
            &mut (),
            &mut sandbox,
        )
        .expect("execute trusted command on pinned non-active v2 instance");
    assert_eq!(receipt.decision, "accepted");
    assert_eq!(receipt.module_version.as_deref(), Some("2.0.0"));
    assert_eq!(
        world.state().module_states.get("inst-v2"),
        Some(&vec![0x42, 0x99])
    );
    assert!(!world.state().module_states.contains_key("inst-v1"));

    let replayed = World::from_snapshot(baseline, world.journal().clone())
        .expect("replay pinned v2 module_instance command commit");
    assert_eq!(
        replayed.state().module_states.get("inst-v2"),
        Some(&vec![0x42, 0x99])
    );
    assert_eq!(
        replayed.capability_authorization_root(),
        world.capability_authorization_root()
    );
}
