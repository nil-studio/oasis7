use super::*;

fn seed_test_smelter_factory(server: &mut ViewerRuntimeLiveServer) -> Result<(), String> {
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .ok_or_else(|| "test smelter fixture requires a seeded runtime agent".to_string())?;
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, 100)
        .map_err(|err| format!("seed smelter electricity failed: {err:?}"))?;
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, 100)
        .map_err(|err| format!("seed smelter data failed: {err:?}"))?;
    let build = crate::viewer::gameplay_actions::runtime_factory_build_action(
        agent_id.as_str(),
        "site-smelter",
        crate::viewer::FACTORY_SMELTER_MK1,
        crate::viewer::FACTORY_SMELTER_MK1,
    )
    .ok_or_else(|| "test smelter fixture could not construct smelter build action".to_string())?;
    server.world.test_world_mut().submit_action(build);
    server
        .world
        .test_world_mut()
        .step()
        .map_err(|err| format!("test smelter build failed: {err:?}"))?;
    if !server
        .world
        .test_world()
        .has_factory(crate::viewer::FACTORY_SMELTER_MK1)
    {
        server
            .world
            .test_world_mut()
            .step()
            .map_err(|err| format!("test smelter build settlement failed: {err:?}"))?;
    }
    if !server
        .world
        .test_world()
        .has_factory(crate::viewer::FACTORY_SMELTER_MK1)
    {
        return Err("test smelter fixture did not build the smelter".to_string());
    }
    let smelter_ledger = crate::runtime::MaterialLedgerId::site("site-smelter");
    for (material, amount) in [("iron_ore", 8), ("carbon_fuel", 2)] {
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(smelter_ledger.clone(), material, amount)
            .map_err(|err| format!("seed smelter recipe material failed: {err:?}"))?;
    }
    server
        .world
        .test_world_mut()
        .submit_action(RuntimeAction::ClaimStarterOc {
            agent_id: agent_id.clone(),
            player_id: "test-smelter-fixture-player".to_string(),
            public_key: Some("11".repeat(32)),
        });
    server
        .world
        .test_world_mut()
        .step()
        .map_err(|err| format!("seed starter OC failed: {err:?}"))?;
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, 0)
        .map_err(|err| format!("drain fixture electricity failed: {err:?}"))?;
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, 0)
        .map_err(|err| format!("drain fixture data failed: {err:?}"))?;
    Ok(())
}

fn signed_schedule_recipe_quote_request(
    factory_id: &str,
    recipe_id: &str,
    batches: i64,
    player_id: &str,
    nonce: u64,
    public_key_hex: &str,
    private_key_hex: &str,
) -> crate::viewer::ScheduleRecipeQuoteRequest {
    let mut request = crate::viewer::ScheduleRecipeQuoteRequest {
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        batches,
        player_id: player_id.to_string(),
        public_key: Some(public_key_hex.to_string()),
        auth: None,
    };
    request.auth = Some(
        crate::viewer::sign_schedule_recipe_quote_auth_proof(
            &request,
            nonce,
            public_key_hex,
            private_key_hex,
        )
        .expect("sign schedule recipe quote auth"),
    );
    request
}

#[test]
fn runtime_schedule_recipe_quote_is_authenticated_read_only_and_exposes_player_preflight() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Script),
    )
    .expect("runtime server");
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let (public_key, private_key) = test_signer(254);
    register_runtime_session_with_options(
        &mut server,
        "local-test-player-schedule-quote",
        Some(agent_id.as_str()),
        true,
        269,
        public_key.as_str(),
        private_key.as_str(),
    );
    seed_test_smelter_factory(&mut server).expect("seed smelter factory");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            32,
        )
        .expect("seed electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Data,
            16,
        )
        .expect("seed data");
    server.world.test_world_mut().set_resource_balance(
        oasis7_agent_api::world_action::ResourceKind::Electricity,
        32,
    );
    let site_ledger = crate::runtime::MaterialLedgerId::site("site-smelter");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "iron_ore", 8)
        .expect("seed local iron ore");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger, "carbon_fuel", 2)
        .expect("seed local carbon fuel");
    server
        .world
        .test_world_mut()
        .set_material_balance("iron_ore", 20)
        .expect("seed world iron ore fallback");
    server
        .world
        .test_world_mut()
        .set_material_balance("carbon_fuel", 20)
        .expect("seed world carbon fuel fallback");
    server
        .world
        .test_world_mut()
        .upsert_recipe_profile(crate::runtime::RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: "recipe.smelter.iron_ingot".to_string(),
            bottleneck_tags: vec!["iron_ore".to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["smelter".to_string()],
        })
        .expect("seed recipe scarcity profile");
    let state_before = server.world.state().clone();

    let request = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        2,
        "local-test-player-schedule-quote",
        270,
        public_key.as_str(),
        private_key.as_str(),
    );
    let quote = server
        .handle_schedule_recipe_quote(request.clone())
        .expect("authenticated schedule recipe quote");

    assert_eq!(quote.owner_agent_id, agent_id);
    assert_eq!(quote.factory_id, crate::viewer::FACTORY_SMELTER_MK1);
    assert_eq!(quote.recipe_id, "recipe.smelter.iron_ingot");
    assert_eq!(quote.batches, 2);
    assert_eq!(quote.electricity_cost, 16);
    assert_eq!(quote.electricity_after, 16);
    assert_eq!(quote.hardware_cost, 0);
    assert_eq!(quote.data_output, 0);
    assert_eq!(quote.finished_product_id, "iron_ingot");
    assert_eq!(quote.finished_product_units, 6);
    assert_eq!(quote.local_shortage_delay_ticks, 0);
    assert_eq!(quote.shortage_reason, "none");
    assert_eq!(quote.continue_production_risk, "low");
    assert_eq!(quote.recommended_pre_step, "schedule_now");
    assert_eq!(quote.recommended_maintenance_action, "continue_production");
    assert_eq!(
        server
            .handle_schedule_recipe_quote(request)
            .expect("repeat schedule recipe quote"),
        quote
    );
    assert_eq!(server.world.state(), &state_before);

    let runtime_action = crate::viewer::gameplay_actions::runtime_schedule_recipe_action(
        agent_id.as_str(),
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        2,
    )
    .expect("canonical runtime recipe plan");
    server.world.test_world_mut().submit_action(runtime_action);
    server
        .world
        .test_world_mut()
        .step()
        .expect("start scheduled recipe");

    let started = server
        .world
        .test_world()
        .journal()
        .events
        .last()
        .expect("recipe started");
    match &started.body {
        crate::runtime::WorldEventBody::Domain(crate::runtime::DomainEvent::RecipeStarted {
            power_required,
            power_owner_agent_id,
            duration_ticks,
            consume,
            produce,
            ready_at,
            ..
        }) => {
            assert_eq!(*power_required, quote.electricity_cost);
            assert_eq!(power_owner_agent_id.as_deref(), Some(agent_id.as_str()));
            assert_eq!(
                consume
                    .iter()
                    .find(|stack| stack.kind == "iron_ore")
                    .map(|stack| stack.amount),
                Some(8)
            );
            assert_eq!(
                produce
                    .iter()
                    .find(|stack| stack.kind == quote.finished_product_id)
                    .map(|stack| stack.amount),
                Some(quote.finished_product_units)
            );
            assert_eq!(
                i64::from(*duration_ticks),
                quote.base_duration_ticks + quote.local_shortage_delay_ticks,
                "quote total duration must equal emitted RecipeStarted duration"
            );
            assert_eq!(
                *ready_at,
                server
                    .world
                    .state()
                    .time
                    .saturating_add(u64::from(*duration_ticks))
            );
        }
        other => panic!("expected RecipeStarted, got {other:?}"),
    }
    assert_eq!(
        server
            .world
            .test_world()
            .agent_resource_balance(
                agent_id.as_str(),
                oasis7_agent_api::world_action::ResourceKind::Electricity
            )
            .expect("builder electricity after recipe start"),
        quote.electricity_after
    );
    assert_eq!(
        server
            .world
            .test_world()
            .resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity),
        32,
        "the world electricity pool is not the recipe payer"
    );
}

#[test]
fn runtime_schedule_recipe_quote_uses_factory_site_materials_not_global_stock() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Script),
    )
    .expect("runtime server");
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let (public_key, private_key) = test_signer(249);
    register_runtime_session_with_options(
        &mut server,
        "local-test-player-schedule-quote-global-ledger",
        Some(agent_id.as_str()),
        true,
        273,
        public_key.as_str(),
        private_key.as_str(),
    );
    seed_test_smelter_factory(&mut server).expect("seed smelter factory");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            32,
        )
        .expect("seed builder electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Data,
            0,
        )
        .expect("seed low local data");
    server
        .world
        .test_world_mut()
        .set_resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity, 0);
    let site_ledger = crate::runtime::MaterialLedgerId::site("site-smelter");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "iron_ore", 8)
        .expect("seed local iron ore");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger, "carbon_fuel", 2)
        .expect("seed local carbon fuel");
    server
        .world
        .test_world_mut()
        .set_material_balance("iron_ore", 20)
        .expect("seed world iron ore fallback");
    server
        .world
        .test_world_mut()
        .set_material_balance("carbon_fuel", 20)
        .expect("seed world carbon fuel fallback");

    let request = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        2,
        "local-test-player-schedule-quote-global-ledger",
        274,
        public_key.as_str(),
        private_key.as_str(),
    );
    let quote = server
        .handle_schedule_recipe_quote(request)
        .expect("factory site materials should authorize quote");
    assert_eq!(quote.electricity_cost, 16);
    assert_eq!(quote.electricity_after, 16);
    assert_eq!(quote.hardware_cost, 0);
    assert_eq!(quote.data_output, 0);

    let runtime_action = crate::viewer::gameplay_actions::runtime_schedule_recipe_action(
        agent_id.as_str(),
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        2,
    )
    .expect("canonical runtime recipe plan");
    server.world.test_world_mut().submit_action(runtime_action);
    server
        .world
        .test_world_mut()
        .step()
        .expect("start scheduled recipe");
    assert!(matches!(
        server
            .world
            .test_world()
            .journal()
            .events
            .last()
            .map(|event| &event.body),
        Some(crate::runtime::WorldEventBody::Domain(
            crate::runtime::DomainEvent::RecipeStarted { .. }
        ))
    ));
    assert_eq!(
        server
            .world
            .test_world()
            .agent_resource_balance(
                agent_id.as_str(),
                oasis7_agent_api::world_action::ResourceKind::Electricity
            )
            .expect("builder electricity after recipe start"),
        16
    );
    assert_eq!(
        server
            .world
            .test_world()
            .resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity),
        0,
        "global electricity remains irrelevant to the owner-held power debit"
    );
}

#[test]
fn runtime_schedule_recipe_quote_enforces_owner_power_auth_alias_and_material_gates_on_shared_server()
 {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Script),
    )
    .expect("runtime server");
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let (public_key, private_key) = test_signer(180);
    let player_id = "local-test-player-schedule-quote-read-gates";
    register_runtime_session_with_options(
        &mut server,
        player_id,
        Some(agent_id.as_str()),
        true,
        280,
        public_key.as_str(),
        private_key.as_str(),
    );
    seed_test_smelter_factory(&mut server).expect("seed smelter factory");

    // 1. Auth proof, invalid signature, and non-canonical recipe alias gates leave world state untouched.
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            32,
        )
        .expect("seed electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Data,
            16,
        )
        .expect("seed data");
    let state_before_auth = server.world.state().clone();
    let unsigned = crate::viewer::ScheduleRecipeQuoteRequest {
        factory_id: crate::viewer::FACTORY_SMELTER_MK1.to_string(),
        recipe_id: "recipe.smelter.iron_ingot".to_string(),
        batches: 1,
        player_id: player_id.to_string(),
        public_key: None,
        auth: None,
    };
    let mut tampered = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        1,
        player_id,
        281,
        public_key.as_str(),
        private_key.as_str(),
    );
    tampered.auth.as_mut().expect("signed auth").signature = "00".repeat(64);
    let alias_request = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.iron_ingot",
        1,
        player_id,
        282,
        public_key.as_str(),
        private_key.as_str(),
    );
    for (req, expected_code) in [
        (unsigned, "auth_proof_required"),
        (tampered, "auth_signature_invalid"),
        (alias_request, "schedule_recipe_quote_rejected"),
    ] {
        let err = server
            .handle_schedule_recipe_quote(req)
            .expect_err("invalid schedule recipe quote request must be rejected");
        assert_eq!(err.code, expected_code);
        assert_eq!(err.action_id.as_deref(), Some("quote_schedule_recipe"));
    }
    assert_eq!(server.world.state(), &state_before_auth);

    // 2. Drained builder electricity (0) fails even when world electricity pool has 32.
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            0,
        )
        .expect("drain factory builder electricity");
    server.world.test_world_mut().set_resource_balance(
        oasis7_agent_api::world_action::ResourceKind::Electricity,
        32,
    );
    let zero_power_err = server
        .handle_schedule_recipe_quote(signed_schedule_recipe_quote_request(
            crate::viewer::FACTORY_SMELTER_MK1,
            "recipe.smelter.iron_ingot",
            2,
            player_id,
            283,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect_err("world electricity must not fund a quote for an unpowered builder");
    assert_eq!(zero_power_err.code, "schedule_recipe_quote_rejected");
    assert!(
        zero_power_err
            .message
            .contains("requires 16 electricity, available 0"),
        "owner-held power should be the quote affordability source: {}",
        zero_power_err.message
    );
    assert_eq!(
        zero_power_err.target_agent_id.as_deref(),
        Some(agent_id.as_str())
    );

    // 3. Builder-held electricity (32) authorizes quote and computes electricity_after (16) when world pool is 0.
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            32,
        )
        .expect("seed builder electricity");
    server
        .world
        .test_world_mut()
        .set_resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity, 0);
    let quote = server
        .handle_schedule_recipe_quote(signed_schedule_recipe_quote_request(
            crate::viewer::FACTORY_SMELTER_MK1,
            "recipe.smelter.iron_ingot",
            2,
            player_id,
            284,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect("builder-held electricity must authorize the quote");
    assert_eq!(quote.owner_agent_id, agent_id);
    assert_eq!(quote.electricity_cost, 16);
    assert_eq!(quote.electricity_after, 16);

    // 4. Boundary shortfall (15 < 16) rejects without debiting world pool (100), and material depletion gates next.
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            15,
        )
        .expect("seed insufficient builder electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Data,
            100,
        )
        .expect("seed high local data");
    server.world.test_world_mut().set_resource_balance(
        oasis7_agent_api::world_action::ResourceKind::Electricity,
        100,
    );
    let shortfall_err = server
        .handle_schedule_recipe_quote(signed_schedule_recipe_quote_request(
            crate::viewer::FACTORY_SMELTER_MK1,
            "recipe.smelter.iron_ingot",
            2,
            player_id,
            285,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect_err("builder-agent electricity must gate quote acceptance");
    assert_eq!(shortfall_err.code, "schedule_recipe_quote_rejected");
    assert!(
        shortfall_err
            .message
            .contains("requires 16 electricity, available 15")
    );
    assert_eq!(
        server
            .world
            .test_world()
            .agent_resource_balance(
                agent_id.as_str(),
                oasis7_agent_api::world_action::ResourceKind::Electricity,
            )
            .expect("builder electricity after rejected quote"),
        15
    );
    assert_eq!(
        server
            .world
            .test_world()
            .resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity),
        100
    );
    assert!(
        !server
            .world
            .test_world()
            .journal()
            .events
            .iter()
            .any(|event| matches!(
                event.body,
                crate::runtime::WorldEventBody::Domain(
                    crate::runtime::DomainEvent::RecipeStarted { .. }
                )
            ))
    );

    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id.as_str(),
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            32,
        )
        .expect("restore builder electricity");
    server
        .world
        .test_world_mut()
        .set_material_balance("iron_ore", 0)
        .expect("clear world iron ore");
    server
        .world
        .test_world_mut()
        .set_material_balance("carbon_fuel", 0)
        .expect("clear world carbon fuel");
    let site_ledger = crate::runtime::MaterialLedgerId::site("site-smelter");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "iron_ore", 0)
        .expect("clear local iron ore");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger, "carbon_fuel", 0)
        .expect("clear local carbon fuel");
    let material_err = server
        .handle_schedule_recipe_quote(signed_schedule_recipe_quote_request(
            crate::viewer::FACTORY_SMELTER_MK1,
            "recipe.smelter.iron_ingot",
            2,
            player_id,
            286,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect_err("runtime material ledger must gate quote acceptance");
    assert_eq!(material_err.code, "schedule_recipe_quote_rejected");
    assert!(material_err.message.contains("insufficient material"));
    assert_eq!(
        server
            .world
            .test_world()
            .agent_resource_balance(
                agent_id.as_str(),
                oasis7_agent_api::world_action::ResourceKind::Electricity,
            )
            .expect("builder electricity after material rejection"),
        32
    );
    assert_eq!(
        server
            .world
            .test_world()
            .resource_balance(oasis7_agent_api::world_action::ResourceKind::Electricity),
        100
    );
}

#[test]
fn runtime_schedule_recipe_quote_rejects_foreign_factory_ownership() {
    let _guard = lock_test_llm_env();
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::TwoBases)
            .with_decision_mode(ViewerLiveDecisionMode::Script),
    )
    .expect("runtime server");
    let agent_ids: Vec<_> = server.world.state().agents.keys().cloned().collect();
    assert!(agent_ids.len() >= 2, "two_bases must seed two agents");
    seed_test_smelter_factory(&mut server).expect("seed factory owned by the first agent");
    let foreign_owner = &agent_ids[1];
    let (public_key, private_key) = test_signer(253);
    register_runtime_session(
        &mut server,
        "player-foreign-schedule-quote",
        Some(foreign_owner.as_str()),
        254,
        public_key.as_str(),
        private_key.as_str(),
    );

    let err = server
        .handle_schedule_recipe_quote(signed_schedule_recipe_quote_request(
            crate::viewer::FACTORY_SMELTER_MK1,
            "recipe.smelter.iron_ingot",
            1,
            "player-foreign-schedule-quote",
            255,
            public_key.as_str(),
            private_key.as_str(),
        ))
        .expect_err("foreign player must not quote another agent's factory");

    assert_eq!(err.code, "schedule_recipe_quote_rejected");
    assert!(err.message.contains("factory owner mismatch"));
    assert_eq!(err.action_id.as_deref(), Some("quote_schedule_recipe"));
    assert_eq!(err.target_agent_id.as_deref(), Some(foreign_owner.as_str()));
}

#[test]
fn runtime_schedule_recipe_liquidity_quote_exposes_three_presets_and_durability_thresholds() {
    let _guard = lock_test_llm_env();
    let cfg = ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
        .with_decision_mode(ViewerLiveDecisionMode::Script);
    let mut server = ViewerRuntimeLiveServer::new(cfg).expect("runtime server");
    let agent_id = server.world.state().agents.keys().next().cloned().unwrap();
    let (pub_k, priv_k) = test_signer(181);
    let player = "local-test-player-liquidity-quote";
    register_runtime_session_with_options(
        &mut server,
        player,
        Some(&agent_id),
        true,
        282,
        &pub_k,
        &priv_k,
    );
    seed_test_smelter_factory(&mut server).unwrap();
    use oasis7_agent_api::world_action::ResourceKind::Electricity;
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(&agent_id, Electricity, 132)
        .unwrap();
    let site = crate::runtime::MaterialLedgerId::site("site-smelter");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site.clone(), "iron_ore", 64)
        .unwrap();
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site, "carbon_fuel", 20)
        .unwrap();
    let set_smelter = |srv: &mut ViewerRuntimeLiveServer, ppm: i64| {
        // Each durability setting is a fresh quote fixture. The original
        // journal commits to the pre-edit state and cannot certify this one.
        let mut state = srv.world.state().clone();
        let f = state
            .factories
            .get_mut(crate::viewer::FACTORY_SMELTER_MK1)
            .unwrap();
        let tag = oasis7_agent_api::world_quote::BATCH_LADDER_ACTIVE_TAG.to_string();
        if !f.spec.tags.contains(&tag) {
            f.spec.tags.push(tag);
        }
        f.durability_ppm = ppm;
        srv.world
            .replace_test_world(crate::world::new_with_state(state));
    };
    set_smelter(&mut server, 499_999);

    let req = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        6,
        player,
        283,
        &pub_k,
        &priv_k,
    );
    let view = server.handle_schedule_recipe_liquidity_quote(req).unwrap();
    let wire = serde_json::to_value(&view).unwrap();
    assert_eq!(wire["throughput_quantum_k"], 2);
    assert_eq!(wire["durability_tier"], "mild_degradation");
    assert_eq!(
        (
            view.base.base_duration_ticks,
            view.base_electricity_cost,
            view.durability_power_surcharge,
            view.base.electricity_cost
        ),
        (3, 48, 12, 60)
    );
    let tiers: Vec<_> = view
        .batch_presets
        .iter()
        .map(|p| {
            (
                p.batches,
                p.effective_duration_ticks,
                p.finished_product_units,
                p.electricity_cost,
                p.can_afford_build_and_transfer,
            )
        })
        .collect();
    assert_eq!(
        tiers,
        vec![
            (2, 1, 6, 20, true),
            (6, 3, 18, 60, true),
            (12, 6, 36, 120, false)
        ]
    );

    set_smelter(&mut server, 0);
    let req0 = signed_schedule_recipe_quote_request(
        crate::viewer::FACTORY_SMELTER_MK1,
        "recipe.smelter.iron_ingot",
        2,
        player,
        284,
        &pub_k,
        &priv_k,
    );
    let err = server
        .handle_schedule_recipe_liquidity_quote(req0)
        .unwrap_err();
    assert!(err.message.contains("FactoryDurabilityExhausted"));
}

#[test]
fn default_runtime_session_registration_does_not_auto_bind_local_test_player() {
    let mut server = lock_shared_script_minimal_server();
    let (public_key, private_key) = test_signer(83);

    let ack = register_runtime_session(
        &mut server,
        "local-test-player-default",
        None,
        82,
        public_key.as_str(),
        private_key.as_str(),
    );

    assert_eq!(ack.agent_id, None);
    assert_eq!(
        server
            .llm_sidecar
            .bound_agent_for_player("local-test-player-default"),
        None
    );
}
