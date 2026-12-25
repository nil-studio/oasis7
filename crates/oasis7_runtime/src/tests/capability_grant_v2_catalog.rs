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

    let baseline = world.snapshot();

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
    let catalog_v2 = install_instance_context_bound(&mut world, catalog_v2, ctx_v2);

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
        .execute_trusted_module_command(grant_v2, catalog_v2, response_v2, &mut (), &mut sandbox)
        .expect("execute trusted command on pinned non-active v2 instance");
    assert_eq!(receipt.decision, "accepted");
    assert_eq!(receipt.module_version.as_deref(), Some("2.0.0"));
    assert_eq!(
        world.state().module_states.get("inst-v2"),
        Some(&vec![0x42])
    );
    assert!(!world.state().module_states.contains_key("inst-v1"));

    let replayed = World::from_snapshot(baseline, world.journal().clone())
        .expect("replay pinned v2 module_instance command commit");
    assert_eq!(
        replayed.state().module_states.get("inst-v2"),
        Some(&vec![0x42])
    );
    assert_eq!(
        replayed.capability_authorization_root(),
        world.capability_authorization_root()
    );
}

#[test]
fn owner_bound_budget_quote_verifies_four_states_and_three_ledger_isolation_across_subjects() {
    use oasis7_agent_api::owner_budget_quote::BudgetAffordabilityV1;
    use oasis7_agent_api::world_action::{GeoPos, ResourceKind};

    let quote_req = |subject: oasis7_wasm_abi::CapabilitySubject,
                     grant_id: &str,
                     instance_id: Option<&str>,
                     expected_owner_binding: Option<&str>,
                     degraded_detail: Option<&str>| {
        crate::WorldOwnerBudgetQuoteRequestV1 {
            catalog_snapshot_id: "c".repeat(64),
            subject: subject.clone(),
            expected_owner_binding: expected_owner_binding.map(str::to_owned),
            budget_payer: Some(subject),
            explicit_resource_payer: Some(SUBJECT_ID.to_string()),
            grant_id: grant_id.to_string(),
            module_id: MODULE_ID.to_string(),
            module_version: MODULE_VERSION.to_string(),
            instance_id: instance_id.map(str::to_owned),
            namespace: "weather".to_string(),
            command: "observe".to_string(),
            payload_bytes_hint: Some(32),
            degraded_detail: degraded_detail.map(str::to_owned),
        }
    };

    let mut world = fixture_world();
    let manifest = world
        .active_module_manifest(MODULE_ID)
        .expect("active weather manifest")
        .clone();

    world.state.module_instances.clear();
    world.state.module_instances.insert(
        "inst-budget-a".to_string(),
        crate::state::ModuleInstanceState {
            instance_id: "inst-budget-a".to_string(),
            module_id: MODULE_ID.to_string(),
            module_version: MODULE_VERSION.to_string(),
            wasm_hash: manifest.wasm_hash.clone(),
            owner_agent_id: SUBJECT_ID.to_string(),
            install_target: Default::default(),
            active: true,
            installed_at: world.state().time,
        },
    );
    world
        .state
        .module_states
        .insert("inst-budget-a".to_string(), vec![0xab; 4_096]);
    let mut rich_owner = crate::agent_cell::AgentCell::new(
        oasis7_world_state::agent_state::AgentState::new(
            "unrelated-rich-owner",
            GeoPos::new(0, 0, 0),
        ),
        0,
    );
    rich_owner
        .state
        .resources
        .set(ResourceKind::Electricity, 99_999)
        .unwrap();
    rich_owner
        .state
        .resources
        .set(ResourceKind::Data, 99_999)
        .unwrap();
    world
        .state
        .agents
        .insert("unrelated-rich-owner".to_string(), rich_owner);
    world.state.module_artifact_owners.insert(
        manifest.wasm_hash.clone(),
        "unrelated-rich-owner".to_string(),
    );

    let set_payer_stock = |world: &mut World, elec: i64, data: i64| {
        let payer = world
            .state
            .agents
            .get_mut(SUBJECT_ID)
            .expect("live agent-7");
        payer
            .state
            .resources
            .set(ResourceKind::Electricity, elec)
            .unwrap();
        payer.state.resources.set(ResourceKind::Data, data).unwrap();
    };
    set_payer_stock(&mut world, 500, 500);

    world
        .install_capability_invocation_context(CapabilityInvocationContext {
            grant_id: "system-identity-seed-grant".to_string(),
            subject: oasis7_wasm_abi::CapabilitySubject::System {
                system_id: "system.settlement".to_string(),
                epoch: 2,
            },
            presenter: CapabilityPresenter {
                presenter_id: PRESENTER_ID.to_string(),
                presenter_kind: "provider".to_string(),
                session_id: Some("session-system-seed".to_string()),
                attestation_ref: None,
            },
            audience: oasis7_wasm_abi::CapabilityAudience {
                world_id: WORLD_ID.to_string(),
                branch_id: BRANCH_ID.to_string(),
                finality_epoch: 4,
                target_kind: "module_instance".to_string(),
                target_id: Some("inst-budget-a".to_string()),
            },
            catalog_snapshot_id: "a".repeat(64),
            module_id: MODULE_ID.to_string(),
            module_version: MODULE_VERSION.to_string(),
            response_nonce: "nonce-system-seed".to_string(),
        })
        .expect("install system subject identity");

    let inst_audience = json!({ "target_kind": "module_instance", "target_id": "inst-budget-a" });
    let agent_grant = signed_grant(grant_json(json!({
        "grant_nonce": "sc32-verify-002-agent",
        "audience": inst_audience
    })));
    let world_agent_grant = signed_grant(grant_json(json!({
        "grant_nonce": "sc32-verify-002-world-agent"
    })));
    let module_grant = signed_grant(grant_json(json!({
        "grant_nonce": "sc32-verify-002-module",
        "subject": {
            "kind": "module",
            "module_id": MODULE_ID,
            "module_version": MODULE_VERSION,
            "instance_id": "inst-budget-a"
        },
        "audience": inst_audience
    })));
    let system_grant = signed_grant(grant_json(json!({
        "grant_nonce": "sc32-verify-002-system",
        "subject": { "kind": "system", "system_id": "system.settlement", "epoch": 2 },
        "audience": inst_audience
    })));

    for grant in [
        &agent_grant,
        &world_agent_grant,
        &module_grant,
        &system_grant,
    ] {
        world
            .register_capability_grant_v2(grant.clone())
            .expect("register subject grant");
        install_budget_for_grant(&mut world, grant, 128);
    }

    let expected_owner_for_agent = world
        .current_agent_identity(SUBJECT_ID)
        .expect("agent-7 identity")
        .owner_binding;

    for (label, grant, expected_owner) in [
        ("agent", &agent_grant, expected_owner_for_agent.as_str()),
        ("module", &module_grant, expected_owner_for_agent.as_str()),
        ("system", &system_grant, "system:system.settlement"),
    ] {
        let affordable = world
            .derive_owner_budget_quote(quote_req(
                grant.subject.clone(),
                &grant.grant_id,
                Some("inst-budget-a"),
                Some(expected_owner),
                None,
            ))
            .expect("affordable quote");
        assert_eq!(
            affordable.affordability,
            BudgetAffordabilityV1::Affordable,
            "subject={label}"
        );
        assert_eq!(affordable.owner_binding, expected_owner, "subject={label}");
        assert_eq!(affordable.budget_payer, grant.subject, "subject={label}");
        assert_eq!(
            affordable.resource_payer.as_deref(),
            Some(SUBJECT_ID),
            "subject={label}"
        );
        assert!(affordable.quoted_budget_units > 0);
        assert_eq!(affordable.remaining_budget_units, Some(128));
        assert_eq!(affordable.remaining_electricity, Some(500));
        assert_eq!(affordable.remaining_data, Some(500));

        let degraded = world
            .derive_owner_budget_quote(quote_req(
                grant.subject.clone(),
                &grant.grant_id,
                Some("inst-budget-a"),
                Some(expected_owner),
                Some("local_recommendation_index_lagging"),
            ))
            .expect("degraded quote");
        assert_eq!(
            degraded.affordability,
            BudgetAffordabilityV1::Degraded,
            "subject={label}"
        );
        assert_eq!(
            degraded.degraded_detail.as_deref(),
            Some("local_recommendation_index_lagging"),
            "subject={label}"
        );
    }

    // `"world"` audience with sole active instance must quote the same reducer state upper bounds as explicit instance target.
    let explicit_inst_quote = world
        .derive_owner_budget_quote(quote_req(
            agent_grant.subject.clone(),
            &agent_grant.grant_id,
            Some("inst-budget-a"),
            None,
            None,
        ))
        .unwrap();
    let world_sole_inst_quote = world
        .derive_owner_budget_quote(quote_req(
            world_agent_grant.subject.clone(),
            &world_agent_grant.grant_id,
            None,
            None,
            None,
        ))
        .unwrap();
    assert_eq!(
        (
            world_sole_inst_quote.quoted_electricity,
            world_sole_inst_quote.quoted_data
        ),
        (
            explicit_inst_quote.quoted_electricity,
            explicit_inst_quote.quoted_data
        )
    );

    // Case 2: CapabilityBudgetAccount insufficient (while Electricity/Data remain abundant).
    let low_budget_grant = signed_grant(grant_json(json!({
        "grant_nonce": "sc32-verify-002-low-budget",
        "audience": inst_audience
    })));
    world
        .register_capability_grant_v2(low_budget_grant.clone())
        .expect("register low budget grant");
    install_budget_for_grant(&mut world, &low_budget_grant, 1);
    let budget_short = world
        .derive_owner_budget_quote(quote_req(
            low_budget_grant.subject.clone(),
            &low_budget_grant.grant_id,
            Some("inst-budget-a"),
            None,
            None,
        ))
        .expect("budget insufficient quote");
    assert_eq!(
        budget_short.affordability,
        BudgetAffordabilityV1::Insufficient
    );
    assert_eq!(budget_short.reason_code, "capability_budget_insufficient");
    assert!(budget_short.budget_shortfall_units > 0);
    assert_eq!(budget_short.electricity_shortfall, 0);
    assert_eq!(budget_short.data_shortfall, 0);

    // Case 3: Electricity / Data runtime resource insufficient on explicit resource_payer.
    set_payer_stock(&mut world, 0, 0);
    let resource_short = world
        .derive_owner_budget_quote(quote_req(
            agent_grant.subject.clone(),
            &agent_grant.grant_id,
            Some("inst-budget-a"),
            None,
            None,
        ))
        .expect("resource insufficient quote");
    assert_eq!(
        resource_short.affordability,
        BudgetAffordabilityV1::Insufficient
    );
    assert_eq!(resource_short.budget_shortfall_units, 0);
    assert!(resource_short.electricity_shortfall > 0 || resource_short.data_shortfall > 0);

    // Case 4: Unknown when live subject generation / epoch rotates (never guessed Affordable or 0).
    set_payer_stock(&mut world, 500, 500);
    world
        .install_capability_agent_identity(SUBJECT_ID, "rotated-owner-7", 2)
        .expect("rotate live agent identity generation");
    let unknown_agent = world
        .derive_owner_budget_quote(quote_req(
            agent_grant.subject.clone(),
            &agent_grant.grant_id,
            Some("inst-budget-a"),
            None,
            None,
        ))
        .expect("rotated agent generation quote");
    assert_eq!(unknown_agent.affordability, BudgetAffordabilityV1::Unknown);
    assert_eq!(
        unknown_agent.reason_code,
        "subject_generation_or_owner_unproven"
    );

    let unknown_system = world
        .derive_owner_budget_quote(quote_req(
            oasis7_wasm_abi::CapabilitySubject::System {
                system_id: "system.settlement".to_string(),
                epoch: 99,
            },
            &system_grant.grant_id,
            Some("inst-budget-a"),
            None,
            None,
        ))
        .expect("unproven system epoch quote");
    assert_eq!(unknown_system.affordability, BudgetAffordabilityV1::Unknown);
    assert_eq!(unknown_system.reason_code, "system_subject_epoch_unproven");
}
