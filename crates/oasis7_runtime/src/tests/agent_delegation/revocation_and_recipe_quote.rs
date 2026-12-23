use super::*;

#[test]
fn agent_delegation_pending_revocation_publishes_exact_replan_terminal_without_effect() {
    let mut world = fixture();
    world.install_agent_delegation_grant(grant()).unwrap();
    let intent = accepted(&mut world);
    let prepared = prepare(
        &mut world,
        "pending-revoke",
        movement(10),
        0,
        AgentDecisionCausalContextV1 {
            intent_id: Some(intent.intent_id.clone()),
            ..Default::default()
        },
    );
    let before = world.journal().len();
    let mut revoked = grant();
    revoked.revision = 2;
    revoked.revoked = true;
    world.install_agent_delegation_grant(revoked).unwrap();
    let denied_error = world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap_err();
    assert!(
        format!("{denied_error:?}").contains("agent_delegation:"),
        "{denied_error:?}"
    );
    let terminal = world
        .state()
        .agent_intent_ledger
        .get(&intent.intent_id)
        .unwrap();
    assert_eq!(terminal.status, "rejected");
    assert!(
        terminal
            .reason_code
            .as_deref()
            .unwrap()
            .contains("replan_required")
    );
    assert!(
        world
            .journal()
            .events
            .iter()
            .skip(before)
            .all(|event| !matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::AgentMoved { .. })
                    | WorldEventBody::ReceiptAppended(_)
            ))
    );
    assert!(world.agent_causal_receipts(AGENT_ID).unwrap().is_empty());
    let restored = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    assert_eq!(
        restored.state().agent_intent_ledger[&intent.intent_id].status,
        "rejected"
    );
}

#[test]
fn agent_delegation_owner_override_is_authenticated_one_shot_and_interrupt_is_effect_free() {
    let mut world = fixture();
    world.install_agent_delegation_grant(grant()).unwrap();
    let intent = accepted(&mut world);
    let context = AgentDecisionCausalContextV1 {
        intent_id: Some(intent.intent_id.clone()),
        dissent: Some("prefer wait".into()),
        ..Default::default()
    };
    world
        .bind_agent_causal_decision("objection", AGENT_ID, &movement(10), context.clone())
        .expect("advisory dissent does not block an authorized intent");
    assert_eq!(
        world.state().agent_intent_ledger[&intent.intent_id].status,
        "accepted"
    );
    let control = override_control(&intent, "owner-override");
    assert_revocation_quote_err(
        &world.bind_agent_owner_control("other", control.clone()),
        "world .bind_agent_owner_control(\"other\", control.clone())",
    );
    assert!(
        world
            .agent_owner_control_replay("player", "absent")
            .unwrap()
            .is_none()
    );
    let acknowledged = world
        .bind_agent_owner_control("player", control.clone())
        .unwrap();
    assert_eq!(
        world
            .agent_owner_control_replay("player", "owner-override")
            .unwrap(),
        Some((control.clone(), acknowledged.clone()))
    );
    let prepared = prepare(
        &mut world,
        "after-override",
        movement(10),
        0,
        context.clone(),
    );
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    let receipt = world
        .agent_causal_receipts(AGENT_ID)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(receipt.override_actor.as_deref(), Some("player"));
    assert_eq!(receipt.dissent.as_deref(), Some("prefer wait"));
    assert_eq!(receipt.owner_control_refs, vec!["owner-override"]);
    assert_eq!(
        world.bind_agent_owner_control("player", control).unwrap(),
        acknowledged
    );
    let mut reused_override: AgentDelegationDecisionV1 = serde_json::from_value(
        world.cognition()["agent_delegation"]["decisions"]["request.after-override"].clone(),
    )
    .unwrap();
    reused_override.decision_request_id = "reused-override".into();
    assert_revocation_quote_err(
        &world.bind_agent_delegation_decision(reused_override, &movement(10)),
        "world .bind_agent_delegation_decision(reused_override, &movement(10))",
    );
    world
        .bind_agent_causal_decision("after-consumed", AGENT_ID, &movement(20), context)
        .expect("the grant still permits a new decision without reusing the override");
    let rebound = &world.cognition()["agent_delegation"]["decisions"]["after-consumed"]["context"];
    assert!(rebound["override_actor"].is_null());
    assert_eq!(rebound["owner_control_refs"], json!([]));
    let interrupt = AgentOwnerControlV1 {
        control_id: "owner-interrupt".into(),
        agent_id: AGENT_ID.into(),
        intent_id: intent.intent_id.clone(),
        request_digest: intent.request_digest,
        grant_id: None,
        expected_grant_revision: None,
        kind: AgentOwnerControlKindV1::Interrupt,
    };
    let count = world.agent_causal_receipts(AGENT_ID).unwrap().len();
    let terminal = world
        .bind_agent_owner_control("player", interrupt.clone())
        .unwrap();
    assert_eq!(terminal.status, "cancelled");
    assert_eq!(
        world.bind_agent_owner_control("player", interrupt).unwrap(),
        terminal
    );
    assert_eq!(world.agent_causal_receipts(AGENT_ID).unwrap().len(), count);
}

#[test]
fn agent_delegation_provider_artifact_cannot_replace_authority_namespace() {
    let mut world = fixture();
    world.install_agent_delegation_grant(grant()).unwrap();
    let before = world.agent_delegation_authorizations(AGENT_ID).unwrap();
    let mut artifact = response_artifact_for_envelope(&envelope(&world));
    artifact["agent_delegation"] = json!({"grants":{"forged":{"limit_units":u64::MAX}},"spent":{}});
    let _ = world.prepare_cognition_envelope(envelope(&world), Some(artifact));
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap(),
        before
    );
    assert!(
        world
            .agent_owner_control_replay("player", "forged")
            .unwrap()
            .is_none()
    );
}

#[test]
fn agent_delegation_unsupported_scope_cannot_install_or_publish_effects() {
    let mut world = fixture();
    for kind in ["ScheduleRecipeWithModule", "UnknownAction"] {
        let mut unsupported = grant();
        unsupported.action_kinds = vec![kind.into()];
        assert!(
            format!(
                "{:?}",
                world
                    .install_agent_delegation_grant(unsupported)
                    .unwrap_err()
            )
            .contains("grant_invalid")
        );
    }
    world.install_agent_delegation_grant(grant()).unwrap();
    let module = Action::ScheduleRecipeWithModule {
        requester_agent_id: AGENT_ID.into(),
        factory_id: "factory".into(),
        recipe_id: "recipe".into(),
        module_id: "module".into(),
        desired_batches: 1,
        deterministic_seed: 1,
    };
    assert_revocation_quote_err(
        &world.bind_agent_causal_decision("unsupported", AGENT_ID, &module, Default::default()),
        "world .bind_agent_causal_decision(\"unsupported\", AGENT_ID, &module,...",
    );
    let foreign = Action::TransferMaterial {
        requester_agent_id: AGENT_ID.into(),
        from_ledger: MaterialLedgerId::site("foreign-site"),
        to_ledger: MaterialLedgerId::agent(AGENT_ID),
        kind: "iron".into(),
        amount: 1,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: vec![],
        auto_reroute: false,
    };
    assert_revocation_quote_err(
        &world.bind_agent_causal_decision("foreign", AGENT_ID, &foreign, Default::default()),
        "world .bind_agent_causal_decision(\"foreign\", AGENT_ID, &foreign, De...",
    );
    assert!(world.agent_causal_receipts(AGENT_ID).unwrap().is_empty());
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        0
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::agent(AGENT_ID), "iron"),
        0
    );
}

#[test]
fn builtin_recipe_quote_is_read_only_and_matches_native_production() {
    let mut world = recipe_fixture();
    let mut allowance = grant();
    allowance.object_id = "factory".into();
    allowance.action_kinds = vec!["ScheduleRecipe".into()];
    allowance.limit_units = 12;
    world.install_agent_delegation_grant(allowance).unwrap();
    let before = serde_json::to_value(world.snapshot()).unwrap();
    let journal = world.journal().clone();
    let quote = world
        .builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 1)
        .unwrap();
    assert_eq!(
        world
            .builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 1)
            .unwrap(),
        quote
    );
    assert_eq!(serde_json::to_value(world.snapshot()).unwrap(), before);
    assert_eq!(world.journal(), &journal);
    assert!(quote.rejection.is_none(), "{:?}", quote.rejection);
    assert_eq!(quote.authorization.cost_units, 8);
    assert_eq!(quote.electricity_after, Some(quote.electricity_before - 8));
    let preview = quote.preview.unwrap();
    assert_eq!(
        preview.produce,
        vec![oasis7_agent_api::MaterialStack::new("iron_ingot", 3)]
    );
    assert_eq!(
        preview.byproducts,
        vec![oasis7_agent_api::MaterialStack::new("slag", 1)]
    );
    let prepared = prepare(
        &mut world,
        "quoted-production",
        quote.action,
        8,
        Default::default(),
    );
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    assert_eq!(
        world.agent_delegation_authorizations(AGENT_ID).unwrap()[0].spent_units,
        8
    );
}

#[test]
fn builtin_recipe_quote_rejects_authority_and_reports_domain_shortage_without_mutation() {
    let mut world = recipe_fixture();
    assert_revocation_quote_err(
        &world.builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 1),
        "world .builtin_recipe_quote(AGENT_ID, \"factory\", \"recipe.smelter.i...",
    );
    let mut allowance = grant();
    allowance.object_id = "factory".into();
    allowance.action_kinds = vec!["ScheduleRecipe".into()];
    allowance.limit_units = 12;
    world.install_agent_delegation_grant(allowance).unwrap();
    let input = world.state().factories["factory"].input_ledger.clone();
    world
        .set_ledger_material_balance(input, "iron_ore", 0)
        .unwrap();
    let before = serde_json::to_value(world.snapshot()).unwrap();
    let quote = world
        .builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 1)
        .unwrap();
    assert!(quote.rejection.is_some());
    assert!(quote.preview.is_none());
    assert!(quote.electricity_after.is_none());
    assert_eq!(serde_json::to_value(world.snapshot()).unwrap(), before);
    assert_revocation_quote_err(
        &world.builtin_recipe_quote(AGENT_ID, "factory", "iron_ingot", 1),
        "world .builtin_recipe_quote(AGENT_ID, \"factory\", \"iron_ingot\", 1)",
    );
    assert_revocation_quote_err(
        &world.builtin_recipe_quote(AGENT_ID, "factory", "recipe.smelter.iron_ingot", 0),
        "world .builtin_recipe_quote(AGENT_ID, \"factory\", \"recipe.smelter.i...",
    );
}

#[test]
fn trusted_custom_recipe_plan_keeps_legacy_execution_and_receipt_recovery() {
    let mut world = recipe_fixture();
    let action = Action::ScheduleRecipe {
        requester_agent_id: AGENT_ID.into(),
        factory_id: "factory".into(),
        recipe_id: "trusted.custom".into(),
        plan: oasis7_agent_api::RecipeExecutionPlan::accepted(
            1,
            vec![],
            vec![oasis7_agent_api::MaterialStack::new("custom_product", 1)],
            vec![],
            2,
            1,
        ),
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let prepared = prepare(&mut world, "trusted-custom", action, 0, Default::default());
    world
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    let receipts = world.agent_causal_receipts(AGENT_ID).unwrap();
    assert_eq!(receipts[0].disposition, "applied");
    assert!(receipts[0].authorization.is_none());
    let mut restored = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    restored
        .finalize_cognition_commit(&prepared.commit_id)
        .unwrap();
    assert_eq!(restored.agent_causal_receipts(AGENT_ID).unwrap(), receipts);
}

fn assert_revocation_quote_err<T, E: std::fmt::Debug>(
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
