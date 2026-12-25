use super::super::*;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleOutput};
use serde_json::json;

pub(crate) fn captured_command_full_tail() -> (World, World) {
    let mut world = super::capability_grant_v2::fixture_world();
    let grant =
        super::capability_grant_v2::signed_grant(super::capability_grant_v2::grant_json(json!({})));
    let (catalog, response) = super::capability_grant_v2::prepared_invocation(
        &world,
        &grant,
        super::capability_grant_v2::catalog_json(json!({})),
        super::capability_grant_v2::response_json(json!({})),
    );
    super::capability_grant_v2::install_invocation_context(&mut world, &grant, &catalog, &response);
    let baseline = world.clone();
    let mut sandbox = super::capability_grant_v2::ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0x38]),
            effects: vec![ModuleEffectIntent {
                kind: "weather.publish".into(),
                params: json!({"station": "raw-command"}),
                cap_ref: super::capability_grant_v2::signed_effect_grant().grant_id,
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 32,
        },
    };
    super::capability_grant_v2::execute_without_invocation_context(
        &mut world,
        grant,
        catalog,
        response,
        &mut sandbox,
    )
    .expect("capture valid trusted command");
    (baseline, world)
}

pub(crate) fn captured_command() -> (World, CapabilityAuthorizationEvent) {
    let (mut precommit, world) = captured_command_full_tail();
    let command_start = precommit.journal().events.len();
    let command_events = &world.journal().events[command_start..];
    let event = command_events
        .last()
        .expect("command commit tail")
        .body
        .clone();
    let WorldEventBody::CapabilityAuthorization(
        event @ CapabilityAuthorizationEvent::CommandCommitted { .. },
    ) = event
    else {
        panic!("trusted command tail is not CommandCommitted");
    };
    for preceding in &command_events[..command_events.len() - 1] {
        precommit
            .append_event_for_test(preceding.body.clone(), preceding.caused_by.clone())
            .expect("replay trusted-command prefix into exact pre-commit world");
    }
    (precommit, event)
}

fn assert_unchanged(world: &World, before: &World, root: &str) {
    assert_eq!(world.snapshot(), before.snapshot());
    assert_eq!(world.capability_grants_v2(), before.capability_grants_v2());
    assert_eq!(
        world.capability_revocation_state(),
        before.capability_revocation_state()
    );
    assert_eq!(
        world.capability_nonce_records(),
        before.capability_nonce_records()
    );
    assert_eq!(
        world.capability_authorization_receipts(),
        before.capability_authorization_receipts()
    );
    assert_eq!(
        world.capability_invocation_contexts(),
        before.capability_invocation_contexts()
    );
    assert_eq!(
        world.capability_budget_accounts(),
        before.capability_budget_accounts()
    );
    assert_eq!(
        world.capability_effect_receipt_links(),
        before.capability_effect_receipt_links()
    );
    assert_eq!(
        world.capability_authorization_root(),
        before.capability_authorization_root()
    );
    assert_eq!(world.journal(), before.journal());
    assert_eq!(
        world.runtime_backpressure_stats(),
        before.runtime_backpressure_stats()
    );
    assert_eq!(
        world.tick_consensus_records(),
        before.tick_consensus_records()
    );
    assert_eq!(world.pending_effects_len(), before.pending_effects_len());
    assert_eq!(world.state().time, before.state().time);
    assert_eq!(world.current_state_root_hash().expect("root"), root);
}

#[test]
fn raw_command_commit_fails_atomically_after_prepare() {
    let (mut world, event) = captured_command();
    let before = world.clone();
    let baseline = world.snapshot();
    let root = world.current_state_root_hash().expect("root before");
    world.fail_next_append_after_publication_prepare_for_test();
    let error = world
        .append_event_for_test(
            WorldEventBody::CapabilityAuthorization(event.clone()),
            Some(CausedBy::Action(381)),
        )
        .expect_err("raw command commit must honor post-prepare failure");
    assert!(
        matches!(error, WorldError::ResourceBalanceInvalid { ref reason } if reason.contains("publication preparation"))
    );
    assert_unchanged(&world, &before, &root);

    let retry_cause = Some(CausedBy::Action(383));
    world
        .append_event_for_test(
            WorldEventBody::CapabilityAuthorization(event),
            retry_cause.clone(),
        )
        .expect("same-world retry succeeds after injected failure");
    assert_eq!(
        world
            .journal()
            .events
            .last()
            .and_then(|event| event.caused_by.clone()),
        retry_cause
    );
    let replay = World::from_snapshot(baseline, world.journal().clone())
        .expect("replay same-world command retry");
    assert_eq!(
        replay.capability_nonce_records(),
        world.capability_nonce_records()
    );
    assert_eq!(
        replay.capability_authorization_receipts(),
        world.capability_authorization_receipts()
    );
    assert_eq!(
        replay.capability_budget_accounts(),
        world.capability_budget_accounts()
    );
    assert_eq!(
        replay.capability_effect_receipt_links(),
        world.capability_effect_receipt_links()
    );
    assert_eq!(
        replay.capability_authorization_root(),
        world.capability_authorization_root()
    );
    assert_eq!(
        replay.current_state_root_hash().expect("replay root"),
        world.current_state_root_hash().expect("live root")
    );
}

#[test]
fn raw_command_commit_preserves_late_validation_priority() {
    for expected in [
        "nonce journal record is invalid",
        "budget predecessor is invalid",
        "capability effect receipt journal binding is invalid",
    ] {
        let (mut world, mut event) = captured_command();
        let CapabilityAuthorizationEvent::CommandCommitted {
            budget_key,
            budget_account,
            nonce_record,
            effect_receipt_links,
            ..
        } = &mut event
        else {
            unreachable!()
        };
        match expected {
            "nonce journal record is invalid" => nonce_record.state = "pending".into(),
            "budget predecessor is invalid" => {
                let mut prior = budget_account.clone();
                prior.remaining_units -= 1;
                world.seed_capability_budget_account_for_test(budget_key.clone(), prior);
            }
            _ => {
                effect_receipt_links
                    .values_mut()
                    .next()
                    .expect("effect link")
                    .authorization_receipt_id = "wrong".into()
            }
        }
        let before = world.clone();
        let root = world.current_state_root_hash().expect("root before");
        let error = world
            .append_event_for_test(WorldEventBody::CapabilityAuthorization(event), None)
            .expect_err(expected);
        assert!(
            matches!(error, WorldError::CapabilityAuthorizationDenied { ref reason } if reason.contains(expected)),
            "{error:?}"
        );
        assert_unchanged(&world, &before, &root);
    }
}

#[test]
fn raw_command_commit_retry_preserves_cause_and_replays_projection() {
    let (mut world, event) = captured_command();
    let baseline = world.snapshot();
    let cause = Some(CausedBy::Action(382));
    world
        .append_event_for_test(
            WorldEventBody::CapabilityAuthorization(event),
            cause.clone(),
        )
        .expect("raw commit");
    assert_eq!(
        world
            .journal()
            .events
            .last()
            .and_then(|event| event.caused_by.clone()),
        cause
    );
    let replay =
        World::from_snapshot(baseline, world.journal().clone()).expect("replay raw commit");
    assert_eq!(
        replay.capability_nonce_records(),
        world.capability_nonce_records()
    );
    assert_eq!(
        replay.capability_authorization_receipts(),
        world.capability_authorization_receipts()
    );
    assert_eq!(
        replay.capability_budget_accounts(),
        world.capability_budget_accounts()
    );
    assert_eq!(
        replay.capability_effect_receipt_links(),
        world.capability_effect_receipt_links()
    );
    assert_eq!(
        replay.capability_authorization_root(),
        world.capability_authorization_root()
    );
    assert_eq!(
        replay.current_state_root_hash().expect("replay root"),
        world.current_state_root_hash().expect("live root")
    );
}

/// Real signed command and catalog inputs shared by the Cold whole-frame banks.
/// Limits and balances are fixture inputs; both Hot and Cold validate the same
/// live registry and derive fresh catalog/response commitments afterwards.
pub(crate) fn indexed_command_fixture(
    max_effects: u32,
    max_emits: u32,
) -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityCatalogSnapshot,
    oasis7_wasm_abi::AgentCommandResponse,
) {
    let world = super::capability_grant_v2::fixture_world_with_revocations_and_budget(
        std::collections::BTreeSet::new(),
        i64::MAX,
    );
    indexed_command_fixture_from_world(world, max_effects, max_emits)
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    feature = "wasmtime"
))]
pub(crate) fn indexed_command_fixture_with_artifact(
    max_effects: u32,
    max_emits: u32,
    wasm_bytes: &[u8],
) -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityCatalogSnapshot,
    oasis7_wasm_abi::AgentCommandResponse,
) {
    let world = super::capability_grant_v2::fixture_world_with_artifact(
        std::collections::BTreeSet::new(),
        i64::MAX,
        super::capability_grant_v2::signed_effect_grant(),
        wasm_bytes,
    );
    indexed_command_fixture_from_world(world, max_effects, max_emits)
}
fn indexed_command_fixture_from_world(
    mut world: World,
    max_effects: u32,
    max_emits: u32,
) -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityCatalogSnapshot,
    oasis7_wasm_abi::AgentCommandResponse,
) {
    use oasis7_agent_api::world_action::ResourceKind;
    for record in world.module_registry.records.values_mut() {
        record.manifest.limits.max_effects = max_effects;
        record.manifest.limits.max_emits = max_emits;
        record.manifest.limits.max_output_bytes = 1 << 20;
    }
    for kind in [ResourceKind::Data, ResourceKind::Electricity] {
        world
            .set_agent_resource_balance("agent-7", kind, i64::MAX)
            .unwrap();
    }
    let grant =
        super::capability_grant_v2::signed_grant(super::capability_grant_v2::grant_json(json!({})));
    let (catalog, response) = super::capability_grant_v2::prepared_invocation(
        &world,
        &grant,
        super::capability_grant_v2::catalog_json(json!({})),
        super::capability_grant_v2::response_json(json!({})),
    );
    super::capability_grant_v2::install_invocation_context(&mut world, &grant, &catalog, &response);
    (world, grant, catalog, response)
}

/// Two real signed command scopes and registered modules; the unused B artifact
/// is retained legally so A(hit), C(miss), A(miss) detects hit-recency drift.
pub(crate) fn indexed_command_cache_pair_fixture() -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityGrantV2,
) {
    let (mut world, a, _, _) = indexed_command_fixture(4, 4);
    let key =
        oasis7_wasm_abi::ModuleRegistry::record_key(&a.scope.module_id, &a.scope.module_version);
    let mut c = world.module_registry.records[&key].manifest.clone();
    c.module_id = "module.weather.cache-c".into();
    let c_bytes = b"mixed-cache-c-legacy-artifact";
    c.wasm_hash = util::sha256_hex(c_bytes);
    c.artifact_identity = Some(super::signed_test_artifact_identity(&c.wasm_hash));
    world
        .register_module_artifact(c.wasm_hash.clone(), c_bytes)
        .unwrap();
    let changes = oasis7_wasm_abi::ModuleChangeSet {
        register: vec![c.clone()],
        activate: vec![oasis7_wasm_abi::ModuleActivation {
            module_id: c.module_id.clone(),
            version: c.version.clone(),
        }],
        ..Default::default()
    };
    let proposal = world
        .propose_manifest_update(
            Manifest {
                version: world.manifest().version + 1,
                content: json!({"module_changes":changes}),
            },
            "tester",
        )
        .unwrap();
    world.shadow_proposal(proposal).unwrap();
    world
        .approve_proposal(proposal, "tester", ProposalDecision::Approve)
        .unwrap();
    world.apply_proposal(proposal).unwrap();
    let grant_c =
        super::capability_grant_v2::signed_grant(super::capability_grant_v2::grant_json(json!({
            "scope":{"module_id":c.module_id}, "grant_nonce":"mixed-cache-c-signed"
        })));
    world.register_capability_grant_v2(a.clone()).unwrap();
    world.register_capability_grant_v2(grant_c.clone()).unwrap();
    super::capability_grant_v2::install_budget_for_grant(&mut world, &grant_c, i64::MAX);
    let b_bytes = b"mixed-cache-b-retained-artifact";
    let b_hash = util::sha256_hex(b_bytes);
    world
        .register_module_artifact(b_hash.clone(), b_bytes)
        .unwrap();
    world.module_cache = oasis7_wasm_abi::ModuleCache::new(2);
    let a_hash = world.module_registry.records[&key]
        .manifest
        .wasm_hash
        .clone();
    for hash in [a_hash, b_hash] {
        world.module_cache.insert(oasis7_wasm_abi::ModuleArtifact {
            bytes: world.module_artifact_bytes[&hash].clone(),
            wasm_hash: hash,
        });
    }
    (world, a, grant_c)
}

pub(crate) fn indexed_command_fixture_with_budget(
    max_effects: u32,
    max_emits: u32,
    budget_units: i64,
) -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityCatalogSnapshot,
    oasis7_wasm_abi::AgentCommandResponse,
) {
    let world = super::capability_grant_v2::fixture_world_with_revocations_and_budget(
        std::collections::BTreeSet::new(),
        budget_units,
    );
    indexed_command_fixture_from_world(world, max_effects, max_emits)
}

pub(crate) fn indexed_dual_instance_pinned_version_fixture() -> (
    World,
    oasis7_wasm_abi::CapabilityGrantV2,
    oasis7_wasm_abi::CapabilityCatalogSnapshot,
    oasis7_wasm_abi::AgentCommandResponse,
) {
    let (mut world, base_grant, _, _) = indexed_command_fixture(4, 4);
    let module_id = base_grant.scope.module_id.clone();
    let v1_version = base_grant.scope.module_version.clone();
    let v1_manifest = world.active_module_manifest(&module_id).unwrap().clone();
    let mut v2_manifest = v1_manifest.clone();
    v2_manifest.version = "2.0.0".into();
    let v2_bytes = b"paged-command-pinned-v2-instance-artifact";
    v2_manifest.wasm_hash = util::sha256_hex(v2_bytes);
    v2_manifest.artifact_identity =
        Some(super::signed_test_artifact_identity(&v2_manifest.wasm_hash));
    world
        .register_module_artifact(v2_manifest.wasm_hash.clone(), v2_bytes)
        .unwrap();
    let changes = oasis7_wasm_abi::ModuleChangeSet {
        register: vec![v2_manifest.clone()],
        ..Default::default()
    };
    let proposal = world
        .propose_manifest_update(
            Manifest {
                version: world.manifest().version + 1,
                content: json!({ "module_changes": changes }),
            },
            "tester",
        )
        .unwrap();
    world.shadow_proposal(proposal).unwrap();
    world
        .approve_proposal(proposal, "tester", ProposalDecision::Approve)
        .unwrap();
    world.apply_proposal(proposal).unwrap();

    world.state.module_instances.clear();
    world.state.module_instances.insert(
        "inst-a".into(),
        crate::state::ModuleInstanceState {
            instance_id: "inst-a".into(),
            module_id: module_id.clone(),
            module_version: v1_version,
            wasm_hash: v1_manifest.wasm_hash.clone(),
            owner_agent_id: "agent-7".into(),
            install_target: Default::default(),
            active: true,
            installed_at: world.state.time,
        },
    );
    world.state.module_instances.insert(
        "inst-b".into(),
        crate::state::ModuleInstanceState {
            instance_id: "inst-b".into(),
            module_id: module_id.clone(),
            module_version: "2.0.0".into(),
            wasm_hash: v2_manifest.wasm_hash.clone(),
            owner_agent_id: "agent-7".into(),
            install_target: Default::default(),
            active: true,
            installed_at: world.state.time,
        },
    );
    world
        .state
        .module_states
        .insert("inst-a".into(), b"prior-a".to_vec());
    world
        .state
        .module_states
        .insert("inst-b".into(), b"prior-b".to_vec());

    let grant_b =
        super::capability_grant_v2::signed_grant(super::capability_grant_v2::grant_json(json!({
            "grant_nonce": "paged-dual-inst-b",
            "scope": {
                "module_id": module_id,
                "module_version": "2.0.0"
            },
            "audience": {
                "target_kind": "module_instance",
                "target_id": "inst-b"
            }
        })));
    world.register_capability_grant_v2(grant_b.clone()).unwrap();
    // The cloned manifest admits 1 MiB output, four effects and four emits.
    // Reserve one input KiB + 1024 output KiB + 2 * 4 effects + 4 emits.
    // The positive isolation fixture must fund this bound, not the tiny actual output.
    const INSTANCE_B_BUDGET: i64 = 1 + 1024 + 2 * 4 + 4;
    super::capability_grant_v2::install_budget_for_grant(&mut world, &grant_b, INSTANCE_B_BUDGET);
    let presenter = oasis7_wasm_abi::CapabilityPresenter {
        presenter_id: super::capability_grant_v2::PRESENTER_ID.into(),
        presenter_kind: "provider".into(),
        session_id: Some("provider-session-1".into()),
        attestation_ref: None,
    };
    let (mut catalog_b, mut ctx_b) = world
        .capability_context_for_agent_on_instance(
            "agent-7",
            "inst-b",
            presenter,
            "nonce-paged-inst-b",
        )
        .unwrap();
    let mut probe = world.clone();
    probe
        .install_capability_invocation_context(ctx_b.clone())
        .unwrap();
    let expected_head = probe
        .journal()
        .events
        .last()
        .map(|event| event.id)
        .unwrap_or(0);
    if catalog_b.world_head != expected_head {
        catalog_b.world_head = expected_head;
        catalog_b.snapshot_id = catalog_b.canonical_hash().unwrap();
        ctx_b.catalog_snapshot_id = catalog_b.snapshot_id.clone();
    }
    world.install_capability_invocation_context(ctx_b).unwrap();
    let response_b = super::capability_grant_v2::prepared_response(
        super::capability_grant_v2::response_json(json!({
            "response_nonce": "nonce-paged-inst-b",
            "presenter": { "session_id": "provider-session-1" },
            "audience": { "target_kind": "module_instance", "target_id": "inst-b" },
            "selected_entry": { "module_version": "2.0.0" }
        })),
        &catalog_b,
    );
    // An exact-bound positive fixture must remain admissible without raising live limits.
    assert!(matches!(
        world
            .preview_trusted_module_command(&grant_b, &catalog_b, &response_b)
            .expect("preview instance B command"),
        crate::world::TrustedCommandFreeGateOutcome::Preview {
            reservation_units: INSTANCE_B_BUDGET,
            remaining_budget_units: INSTANCE_B_BUDGET,
            ..
        }
    ));
    (world, grant_b, catalog_b, response_b)
}
