//! Authenticated no-task cognition reaches the ordinary legacy business path.
use crate::service_admission::{CognitionIntentV1, SignedReadRequest, sign_read_request};
use crate::*;
use oasis7_agent_api::world_action::GeoPos;

const PRIVATE: &str = "0707070707070707070707070707070707070707070707070707070707070707";

fn fixture() -> World {
    fixture_with_formal_history(false)
}

fn fixture_with_formal_history(formal: bool) -> World {
    let public = sign_read_request("fixture", (), PRIVATE)
        .unwrap()
        .subject_public_key;
    let other_public = sign_read_request("fixture", (), &hex::encode([8; 32]))
        .unwrap()
        .subject_public_key;
    let mut world = World::new();
    if formal {
        world.initialize_empty_formal_history().unwrap();
    }
    for (agent, owner, key) in [
        ("agent-a", "owner-a", public.clone()),
        ("agent-b", "owner-b", other_public),
    ] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent.into(),
            pos: GeoPos::new(0, 0, 0),
        });
        world.step().unwrap();
        if agent == "agent-b" {
            let funding = world.state().starter_oc_claims["agent-a"].amount;
            let mut supply = world.main_token_supply().clone();
            supply.total_supply += funding;
            supply.total_issued += funding;
            world.set_main_token_supply(supply);
            world
                .set_main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, funding)
                .unwrap();
        }
        world.submit_action(Action::ClaimStarterOc {
            agent_id: agent.into(),
            player_id: owner.into(),
            public_key: Some(key),
            sybil_attestation: None,
        });
        world.step().unwrap();
        assert_eq!(world.current_agent_owner(agent).unwrap().player_id, owner);
    }
    let a = world.current_agent_owner("agent-a").unwrap();
    let b = world.current_agent_owner("agent-b").unwrap();
    assert_ne!(a.player_id, b.player_id);
    assert_ne!(a.public_key, b.public_key);
    assert_ne!(a.source_id, b.source_id);
    world
        .install_capability_agent_identity("agent-a", "owner-a", 1)
        .unwrap();
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: "location".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .unwrap();
    world
        .register_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: "owned-site".into(),
            location_id: "location".into(),
            owner_agent_id: "agent-a".into(),
            authorized_agent_ids: vec![],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: world.state().time,
        })
        .unwrap();
    for ledger in [
        MaterialLedgerId::agent("agent-a"),
        MaterialLedgerId::agent("agent-b"),
        MaterialLedgerId::site("owned-site"),
    ] {
        world
            .set_ledger_material_balance(ledger, "iron_ore", 10)
            .unwrap();
    }
    super::economy_factory_lifecycle::install_factory_authority(
        &mut world,
        "agent-a",
        "factory-site",
        "owned-factory",
        0,
    );
    let mut spec = super::economy_factory_lifecycle::factory_spec("owned-factory", 1, 1, 0);
    spec.build_cost.clear();
    world.submit_action(Action::BuildFactory {
        builder_agent_id: "agent-a".into(),
        site_id: "factory-site".into(),
        spec,
    });
    world.step().unwrap();
    world.step().unwrap();
    assert!(world.state().factories.contains_key("owned-factory"));
    world
        .set_ledger_material_balance(MaterialLedgerId::factory("owned-factory"), "iron_ore", 10)
        .unwrap();
    world
        .bind_cognition_runtime(
            "w1",
            "main",
            0,
            Some(format!("blake3:{}", "42".repeat(32))),
            "pending",
            0,
        )
        .unwrap();
    world
        .provision_cognition_for_agent("agent-a", "provision", "owner-a", 100)
        .unwrap();
    world
        .install_test_provider_capability_fixture_without_cognition_balance("agent-a")
        .unwrap();
    assert!(world.promote_cognition_runtime_finality().unwrap());
    world
}

fn transfer(source: MaterialLedgerId) -> Action {
    Action::TransferMaterial {
        requester_agent_id: "agent-a".into(),
        from_ledger: source,
        to_ledger: MaterialLedgerId::agent("agent-b"),
        kind: "iron_ore".into(),
        amount: 3,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    }
}

fn signed(world: &World, action: Action) -> SignedReadRequest<CognitionIntentV1> {
    let digest = |value| format!("blake3:{}", hex::encode([value; 32]));
    let root = world.capability_authorization_root().to_string();
    let request = RuntimeCognitionCommitRequestV1 {
        agent_id: "agent-a".into(),
        agent_session_id: "source-session".into(),
        agent_turn_id: "source-turn".into(),
        decision_request_id: "source-decision".into(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: digest(1),
        observation_digest: digest(2),
        context_digest: digest(3),
        capability_snapshot_hash: oasis7_agent_api::h_v1("oasis7.runtime.manifest.v1", &root)
            .to_string(),
        authority_context_hash: oasis7_agent_api::h_v1(
            "oasis7.runtime.authority-context.v1",
            &root,
        )
        .to_string(),
        captured_base_binding: world.current_cognition_base_binding().unwrap(),
    };
    let mut artifact = RuntimeCognitionResponseArtifactV1 {
        schema_version: 1,
        context_discriminator: RuntimeCognitionResponseArtifactV1::CONTEXT_DISCRIMINATOR.into(),
        context_version: 1,
        agent_session_id: request.agent_session_id.clone(),
        agent_turn_id: request.agent_turn_id.clone(),
        decision_request_id: request.decision_request_id.clone(),
        retry_seq: 1,
        transport_attempt: 1,
        request_digest: request.request_digest.clone(),
        response_digest: digest(4),
        artifact_digest: String::new(),
    };
    artifact.refresh_artifact_digest();
    sign_read_request(
        "cognition",
        CognitionIntentV1 {
            request,
            action,
            response_artifact: artifact,
            delegation_generation: 0,
            causal_proposal: None,
            task_fence: None,
        },
        PRIVATE,
    )
    .unwrap()
}

#[test]
fn authenticated_no_task_cognition_rejects_another_agents_material_source() {
    let mut world = fixture();
    let mut action = transfer(MaterialLedgerId::agent("agent-b"));
    if let Action::TransferMaterial { to_ledger, .. } = &mut action {
        *to_ledger = MaterialLedgerId::agent("agent-a");
    }
    let intent = signed(&world, action);
    crate::service_admission::agent_authority::validate_cognition(&world, &intent).unwrap();
    let before = serde_json::to_value(world.state()).unwrap();
    let receipts = world.cognition()["receipt_registry"].clone();
    let budget = world.cognition()["agent_delegation"]["spent"].clone();
    let outcome = world.commit_authenticated_cognition(intent);
    if outcome.is_ok() {
        // RED must prove the original business debit/credit, not merely an
        // accepted cognition whose action may have been rejected later.
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::agent("agent-b"), "iron_ore"),
            7
        );
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::agent("agent-a"), "iron_ore"),
            13
        );
        assert!(
            world
                .agent_causal_receipts("agent-a")
                .unwrap()
                .iter()
                .any(|r| r
                    .actual_consequence
                    .to_string()
                    .contains("MaterialTransferred"))
        );
    }
    let error = outcome.expect_err("another Agent source must be rejected");
    assert!(error.contains("asset_source_unsupported"), "{error}");
    assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
    assert_eq!(world.cognition()["receipt_registry"], receipts);
    assert_eq!(world.cognition()["agent_delegation"]["spent"], budget);
    assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
}

#[test]
fn authenticated_no_task_cognition_own_agent_and_site_transfer_once() {
    let base_world = fixture();
    for (source, inactive_site) in [
        (MaterialLedgerId::agent("agent-a"), false),
        (MaterialLedgerId::site("owned-site"), false),
        (MaterialLedgerId::factory("owned-factory"), false),
        (MaterialLedgerId::site("owned-site"), true),
    ] {
        let mut world = base_world.clone();
        if inactive_site {
            let mut authority = world.state().factory_site_authorities["owned-site"].clone();
            authority.active = false;
            authority.chunk_ready = false;
            authority.authority_revision += 1;
            world.register_factory_site_authority(authority).unwrap();
        }
        let intent = signed(&world, transfer(source.clone()));
        let receipt = world
            .commit_authenticated_cognition(intent.clone())
            .unwrap();
        assert_eq!(world.ledger_material_balance(&source, "iron_ore"), 7);
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::agent("agent-b"), "iron_ore"),
            13
        );
        let after = serde_json::to_value(world.snapshot()).unwrap();
        assert_eq!(
            world
                .commit_authenticated_cognition(intent.clone())
                .unwrap(),
            receipt
        );
        assert_eq!(serde_json::to_value(world.snapshot()).unwrap(), after);
        let mut restored = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
        assert_eq!(
            restored.commit_authenticated_cognition(intent).unwrap(),
            receipt
        );
        assert_eq!(restored.ledger_material_balance(&source, "iron_ore"), 7);
        assert_eq!(
            restored.ledger_material_balance(&MaterialLedgerId::agent("agent-b"), "iron_ore"),
            13
        );
    }
}

fn install_transfer_grant(world: &mut World, source: &MaterialLedgerId, destination: &str) {
    let owner = world.current_agent_owner("agent-a").unwrap();
    world
        .install_test_native_delegation_grant(AgentDelegationGrantV1 {
            grant_id: "material-grant".into(),
            source_id: owner.source_id,
            issuer_id: "owner-a".into(),
            owner_id: "owner-a".into(),
            organization_id: None,
            agent_id: "agent-a".into(),
            object_id: format!("{source}->agent:{destination}:iron_ore"),
            action_kinds: vec!["TransferMaterial".into()],
            revision: 1,
            period_id: "period".into(),
            valid_from_tick: 0,
            valid_until_tick: 1000,
            limit_units: 10,
            resource_kind: "electricity".into(),
            revoked: false,
        })
        .unwrap();
}

fn colocate_agent(world: &mut World) {
    let mut location = world.state().agent_location_authorities["agent-a"].clone();
    location.location_id = "location".into();
    location.authority_revision += 1;
    world.set_agent_location_authority(location).unwrap();
}

fn site_transfer_decision(
    world: &World,
    action: &Action,
    granted: bool,
) -> AgentDelegationDecisionV1 {
    AgentDelegationDecisionV1 {
        decision_request_id: "bound-site".into(),
        agent_id: "agent-a".into(),
        action_digest: crate::cognition_recovery::cognition_digest_v1(
            "oasis7.cognition.action.v1",
            &serde_json::to_value(action).unwrap(),
        ),
        grant_id: granted.then(|| "material-grant".into()),
        grant_revision: granted.then_some(1),
        quote_id: granted.then(|| "site-collection".into()),
        quoted_units: 0,
        quote_valid_until_tick: world.state().time + 1,
        context: Default::default(),
    }
}

// These inputs fail logistics before signed cognition can bind a decision.
// Also check the delegation boundary directly so a quote failure cannot
// conceal a regression in the site-source guard.
fn assert_unquotable_site_collection(world: &World, action: &Action, note: &str) {
    let Action::TransferMaterial {
        requester_agent_id,
        from_ledger,
        to_ledger,
        kind,
        amount,
        distance_km,
        priority,
        route_id,
        route_ids,
        auto_reroute,
    } = action
    else {
        panic!("expected site transfer")
    };
    let rejection = world
        .logistics_transfer_quote_with_route_id(
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            *amount,
            *distance_km,
            *priority,
            route_id.as_deref(),
            route_ids,
            *auto_reroute,
        )
        .unwrap_err();
    assert_eq!(
        rejection,
        RejectReason::RuleDenied {
            notes: vec![note.into()]
        }
    );
    let decision = site_transfer_decision(world, action, true);
    let error = world
        .clone()
        .bind_agent_delegation_decision(decision, action)
        .unwrap_err();
    assert!(
        matches!(&error, WorldError::ResourceBalanceInvalid { reason }
        if reason == "agent_delegation:asset_source_unsupported"),
        "{error:?}"
    );
}

#[test]
fn granted_site_collection_requires_matching_owned_colocated_endpoints_and_replays_once() {
    let mut base = fixture();
    let source = MaterialLedgerId::site("owned-site");
    let destination = MaterialLedgerId::agent("agent-a");
    let mut collect = transfer(source.clone());
    if let Action::TransferMaterial { to_ledger, .. } = &mut collect {
        *to_ledger = destination.clone();
    }
    install_transfer_grant(&mut base, &source, "agent-a");
    let mut colocated = base.clone();
    colocate_agent(&mut colocated);

    let mut access_only = colocated.clone();
    let mut site = access_only.state().factory_site_authorities["owned-site"].clone();
    site.owner_agent_id = "agent-b".into();
    site.authorized_agent_ids = vec!["agent-a".into()];
    site.authority_revision += 1;
    access_only.register_factory_site_authority(site).unwrap();

    let mut routed = collect.clone();
    if let Action::TransferMaterial { distance_km, .. } = &mut routed {
        *distance_km = 1;
    }
    let mut reroute = collect.clone();
    if let Action::TransferMaterial { auto_reroute, .. } = &mut reroute {
        *auto_reroute = true;
    }
    let mut wrong_material = collect.clone();
    if let Action::TransferMaterial { kind, .. } = &mut wrong_material {
        *kind = "iron_ingot".into();
    }
    assert_unquotable_site_collection(
        &base,
        &collect,
        oasis7_world_state::state::ColocatedHandoffDenial::CrossLocationZeroDistance.rule_note(),
    );
    assert_unquotable_site_collection(
        &colocated,
        &reroute,
        "no available logistics path to destination",
    );
    for (mut world, action, reason) in [
        (base, collect.clone(), "domain_quote_unavailable"),
        (access_only, collect.clone(), "asset_source_unsupported"),
        (colocated.clone(), routed, "asset_source_unsupported"),
        (colocated.clone(), reroute, "domain_quote_unavailable"),
        (colocated.clone(), wrong_material, "grant_scope_mismatch"),
    ] {
        let intent = signed(&world, action);
        let before = serde_json::to_value(world.state()).unwrap();
        let budget = world.agent_delegation_authorizations("agent-a").unwrap();
        let err = world.commit_authenticated_cognition(intent).unwrap_err();
        assert!(err.contains(reason), "expected {reason}, got {err}");
        assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
        assert_eq!(
            world.agent_delegation_authorizations("agent-a").unwrap(),
            budget
        );
        assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
    }

    let original = signed(&colocated, collect);
    let receipt = colocated
        .commit_authenticated_cognition(original.clone())
        .unwrap();
    let mut restored =
        World::from_snapshot(colocated.snapshot(), colocated.journal().clone()).unwrap();
    assert_eq!(
        restored.commit_authenticated_cognition(original).unwrap(),
        receipt
    );
    assert_eq!(restored.ledger_material_balance(&source, "iron_ore"), 7);
    assert_eq!(
        restored.ledger_material_balance(&destination, "iron_ore"),
        13
    );
    assert_eq!(restored.agent_causal_receipts("agent-a").unwrap().len(), 1);
}

#[test]
fn authenticated_cognition_material_source_keeps_native_grant_restrictions() {
    let base_world = fixture();
    for source in [
        MaterialLedgerId::agent("agent-a"),
        MaterialLedgerId::agent("agent-b"),
        MaterialLedgerId::site("owned-site"),
    ] {
        let mut world = base_world.clone();
        let mut action = transfer(source.clone());
        let destination = if source == MaterialLedgerId::agent("agent-b") {
            "agent-a"
        } else {
            "agent-b"
        };
        if let Action::TransferMaterial { to_ledger, .. } = &mut action {
            *to_ledger = MaterialLedgerId::agent(destination);
        }
        install_transfer_grant(&mut world, &source, destination);
        let intent = signed(&world, action);
        let before = serde_json::to_value(world.state()).unwrap();
        let budget = world.agent_delegation_authorizations("agent-a").unwrap();
        let outcome = world.commit_authenticated_cognition(intent);
        if source == MaterialLedgerId::agent("agent-a") {
            outcome.unwrap();
            assert_eq!(world.ledger_material_balance(&source, "iron_ore"), 7);
        } else {
            let error = outcome.unwrap_err();
            assert!(error.contains("asset_source_"), "{error}");
            assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
            assert_eq!(
                world.agent_delegation_authorizations("agent-a").unwrap(),
                budget
            );
            assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
        }
    }
}

#[test]
fn authenticated_cognition_rejects_unowned_site_access_only_and_unknown_sources() {
    let mut base_world = fixture();
    let registered_at = base_world.state().time;
    base_world
        .register_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: "access-only".into(),
            location_id: "location".into(),
            owner_agent_id: "agent-b".into(),
            authorized_agent_ids: vec!["agent-a".into()],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at,
        })
        .unwrap();
    for source in [
        MaterialLedgerId::site("access-only"),
        MaterialLedgerId::site("missing"),
        MaterialLedgerId::factory("missing"),
        MaterialLedgerId::world(),
    ] {
        let mut world = base_world.clone();
        world
            .set_ledger_material_balance(source.clone(), "iron_ore", 10)
            .unwrap();
        let intent = signed(&world, transfer(source));
        let before = serde_json::to_value(world.state()).unwrap();
        let error = world.commit_authenticated_cognition(intent).unwrap_err();
        assert!(error.contains("asset_source_unsupported"), "{error}");
        assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
        assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
    }
}

#[test]
fn authenticated_cognition_material_source_formal_sequence_guard_is_separate() {
    struct EmptyNodes;
    impl oasis7_formal_protocol::controlled_authority::formal::business_index::BusinessIndexNodeReader for EmptyNodes {
        fn read_node(&self, _: &str) -> Result<Option<Vec<u8>>, String> { Ok(None) }
    }
    let mut world = fixture_with_formal_history(true);
    let bytes = serde_cbor::to_vec(&world.snapshot()).unwrap();
    // Test-only qualified parent exercises the sequencing guard, not production
    // finality or remote profile reachability.
    let parent = crate::world::formal_parent_test_support::verified_parent_for_snapshot(&bytes);
    world
        .attach_verified_formal_history(parent, std::sync::Arc::new(EmptyNodes))
        .unwrap();
    let context = RuntimeCommittedTickContext {
        height: world.state().time + 1,
        slot: world.state().time,
        epoch: 0,
        node_block_hash: "a".repeat(64),
        action_root: "fixture".into(),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: 0,
    };
    world.begin_formal_execution_tick(&context).unwrap();
    // Use an owned source: an ownership rejection must not mask this guard.
    let intent = signed(&world, transfer(MaterialLedgerId::agent("agent-a")));
    let before = serde_json::to_value(world.state()).unwrap();
    let error = world.commit_authenticated_cognition(intent).unwrap_err();
    assert!(
        error.contains("formal successor requires its exact committed context step"),
        "{error}"
    );
    assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
    assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
}

#[test]
fn cognition_material_source_revalidates_current_owner_for_bound_decision() {
    let base = fixture();
    for granted in [false, true] {
        let mut world = base.clone();
        let source = MaterialLedgerId::site("owned-site");
        let mut action = transfer(source.clone());
        if granted {
            colocate_agent(&mut world);
            install_transfer_grant(&mut world, &source, "agent-a");
            if let Action::TransferMaterial { to_ledger, .. } = &mut action {
                *to_ledger = MaterialLedgerId::agent("agent-a");
            }
        }
        let decision = site_transfer_decision(&world, &action, granted);
        world
            .bind_agent_delegation_decision(decision.clone(), &action)
            .unwrap();
        let mut authority = world.state().factory_site_authorities["owned-site"].clone();
        authority.owner_agent_id = "agent-b".into();
        authority.authorized_agent_ids = vec!["agent-a".into()];
        authority.authority_revision += 1;
        world.register_factory_site_authority(authority).unwrap();
        let before = serde_json::to_value(world.state()).unwrap();
        let error = world
            .bind_agent_delegation_decision(decision, &action)
            .unwrap_err();
        assert!(format!("{error:?}").contains("asset_source_unsupported"));
        assert_eq!(serde_json::to_value(world.state()).unwrap(), before);
    }
}

#[test]
fn cognition_material_source_denial_keeps_existing_intent_audit_without_business_effect() {
    let mut world = fixture();
    world
        .record_agent_chat_intent("owner-a", "agent-a", 1, "deliver owned materials")
        .unwrap();
    let mut action = transfer(MaterialLedgerId::agent("agent-b"));
    if let Action::TransferMaterial { to_ledger, .. } = &mut action {
        *to_ledger = MaterialLedgerId::agent("agent-a");
    }
    let intent = signed(&world, action);
    let before = world.state().material_ledgers.clone();
    let transits = world.state().pending_material_transits.clone();
    let receipts = world.cognition()["receipt_registry"].clone();
    let error = world.commit_authenticated_cognition(intent).unwrap_err();
    assert!(error.contains("asset_source_unsupported"), "{error}");
    assert_eq!(world.state().material_ledgers, before);
    assert_eq!(world.state().pending_material_transits, transits);
    assert_eq!(world.cognition()["receipt_registry"], receipts);
    assert!(world.agent_causal_receipts("agent-a").unwrap().is_empty());
    let intent = world
        .state()
        .agent_intent_ledger
        .values()
        .find(|i| i.agent_id == "agent-a")
        .unwrap();
    assert_eq!(intent.status, "rejected");
    assert_eq!(
        intent.reason_code.as_deref(),
        Some("agency_asset_source_unsupported_replan_required")
    );
}

#[test]
fn granted_site_collection_accepts_explicit_priority_and_rejects_invalid_variants() {
    let mut ungranted_base = fixture();
    colocate_agent(&mut ungranted_base);
    let source = MaterialLedgerId::site("owned-site");
    let destination = MaterialLedgerId::agent("agent-a");
    let mut base = ungranted_base.clone();
    install_transfer_grant(&mut base, &source, "agent-a");

    for priority in [
        MaterialTransitPriority::Standard,
        MaterialTransitPriority::Urgent,
    ] {
        let mut world = base.clone();
        let mut collect = transfer(source.clone());
        if let Action::TransferMaterial {
            to_ledger,
            priority: action_priority,
            ..
        } = &mut collect
        {
            *to_ledger = destination.clone();
            *action_priority = Some(priority);
        }
        let intent = signed(&world, collect);
        world
            .commit_authenticated_cognition(intent)
            .unwrap_or_else(|err| panic!("expected priority {priority:?} to succeed, got {err}"));
        assert_eq!(world.ledger_material_balance(&source, "iron_ore"), 7);
        assert_eq!(world.ledger_material_balance(&destination, "iron_ore"), 13);
    }

    // Negative 1: foreign site owned by another agent even with explicit priority and matching grant.
    let mut foreign = ungranted_base.clone();
    let foreign_source = MaterialLedgerId::site("foreign-site");
    foreign
        .register_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: "foreign-site".into(),
            location_id: "location".into(),
            owner_agent_id: "agent-b".into(),
            authorized_agent_ids: vec!["agent-a".into()],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: foreign.state().time,
        })
        .unwrap();
    foreign
        .set_ledger_material_balance(foreign_source.clone(), "iron_ore", 10)
        .unwrap();
    install_transfer_grant(&mut foreign, &foreign_source, "agent-a");
    let foreign_action = Action::TransferMaterial {
        requester_agent_id: "agent-a".into(),
        from_ledger: foreign_source,
        to_ledger: destination.clone(),
        kind: "iron_ore".into(),
        amount: 3,
        distance_km: 0,
        priority: Some(MaterialTransitPriority::Standard),
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    };

    // Negative 2: site -> other_site (e.g. site:civic-micro-depot-0) with explicit priority.
    let mut to_depot = ungranted_base;
    to_depot
        .register_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: "civic-micro-depot-0".into(),
            location_id: "location".into(),
            owner_agent_id: "agent-b".into(),
            authorized_agent_ids: vec!["agent-a".into()],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: to_depot.state().time,
        })
        .unwrap();
    let owner = to_depot.current_agent_owner("agent-a").unwrap();
    to_depot
        .install_test_native_delegation_grant(AgentDelegationGrantV1 {
            grant_id: "material-grant".into(),
            source_id: owner.source_id,
            issuer_id: "owner-a".into(),
            owner_id: "owner-a".into(),
            organization_id: None,
            agent_id: "agent-a".into(),
            object_id: format!("{source}->site:civic-micro-depot-0:iron_ore"),
            action_kinds: vec!["TransferMaterial".into()],
            revision: 1,
            period_id: "period".into(),
            valid_from_tick: 0,
            valid_until_tick: 1000,
            limit_units: 10,
            resource_kind: "electricity".into(),
            revoked: false,
        })
        .unwrap();
    let depot_action = Action::TransferMaterial {
        requester_agent_id: "agent-a".into(),
        from_ledger: source.clone(),
        to_ledger: MaterialLedgerId::site("civic-micro-depot-0"),
        kind: "iron_ore".into(),
        amount: 3,
        distance_km: 0,
        priority: Some(MaterialTransitPriority::Standard),
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    };

    // Negative 3: distance_km > 0 with explicit priority.
    let positive_distance = Action::TransferMaterial {
        requester_agent_id: "agent-a".into(),
        from_ledger: source.clone(),
        to_ledger: destination.clone(),
        kind: "iron_ore".into(),
        amount: 3,
        distance_km: 1,
        priority: Some(MaterialTransitPriority::Standard),
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    };

    // Negative 4: non-empty route_ids with explicit priority.
    let with_route_ids = Action::TransferMaterial {
        requester_agent_id: "agent-a".into(),
        from_ledger: source,
        to_ledger: destination,
        kind: "iron_ore".into(),
        amount: 3,
        distance_km: 0,
        priority: Some(MaterialTransitPriority::Standard),
        route_id: None,
        route_ids: vec!["route-1".into()],
        auto_reroute: false,
    };

    for (mut world, action) in [
        (foreign, foreign_action),
        (to_depot, depot_action),
        (base.clone(), positive_distance),
        (base, with_route_ids),
    ] {
        let decision = site_transfer_decision(&world, &action, true);
        let err = world
            .bind_agent_delegation_decision(decision, &action)
            .unwrap_err();
        assert!(
            matches!(&err, WorldError::ResourceBalanceInvalid { reason }
                if reason == "agent_delegation:asset_source_unsupported"),
            "expected asset_source_unsupported for {action:?}, got {err:?}"
        );
    }
}
