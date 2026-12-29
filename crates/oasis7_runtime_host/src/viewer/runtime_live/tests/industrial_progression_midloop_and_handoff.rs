use super::*;
use crate::runtime::Action;

#[test]
fn runtime_gameplay_action_promotes_to_generic_midloop_after_governance_ready() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(51, 6);
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .expect("governance-ready agent")
        .clone();
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, i64::MAX)
        .expect("fund governance-ready agent electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, i64::MAX)
        .expect("fund governance-ready agent data");
    let smelter_site_ledger = MaterialLedgerId::site(
        server
            .world
            .state()
            .factories
            .get(FACTORY_SMELTER_MK1)
            .expect("governance-ready smelter")
            .site_id
            .as_str(),
    );
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(smelter_site_ledger.clone(), "iron_ingot", 200)
        .expect("seed governance alloy iron ingot");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(smelter_site_ledger, "copper_wire", 200)
        .expect("seed governance alloy copper wire");
    server
        .world
        .test_world_mut()
        .set_resource_balance(ResourceKind::Electricity, 2_000);
    let gameplay =
        expect_player_gameplay(&mut server, "player gameplay after governance-ready output");
    assert_eq!(gameplay.goal_id, "post_onboarding.choose_midloop_path");
    assert_eq!(
        gameplay.goal_kind,
        PlayerGameplayGoalKind::ChooseMidLoopPath
    );
    assert_eq!(gameplay.progress_percent, 100);
    assert_eq!(
        gameplay.small_player_lane_id.as_deref(),
        Some("regional_specialist")
    );
    assert_eq!(
        gameplay.major_power_dependency_status.as_deref(),
        Some("unverified")
    );
    let next_step_hint = gameplay.next_step_hint.to_lowercase();
    let branch_hint = gameplay
        .branch_hint
        .as_deref()
        .expect("regional-specialist snapshot must publish a branch hint")
        .to_lowercase();
    for (label, hint) in [
        ("next_step_hint", next_step_hint.as_str()),
        ("branch_hint", branch_hint.as_str()),
    ] {
        assert!(
            hint.contains("local") || hint.contains("regional"),
            "{label} must signal a local or regional route: {hint}",
        );
        assert!(
            hint.contains("specialist") || hint.contains("specialization"),
            "{label} must signal specialization: {hint}",
        );
        for prohibited_term in ["governance", "conflict"] {
            assert!(
                !hint.contains(prohibited_term),
                "{label} must not default to {prohibited_term}: {hint}",
            );
        }
    }
    assert!((1..=3).contains(&gameplay.branch_recommendations.len()));
    for recommendation in &gameplay.branch_recommendations {
        assert_eq!(
            recommendation.future_beats.len(),
            2,
            "each actionable branch recommendation must expose exactly two future beats"
        );
        assert!(
            recommendation
                .future_beats
                .iter()
                .all(|beat| !beat.trim().is_empty()),
            "future beats must be player-readable"
        );
        assert_ne!(
            recommendation.future_beats[0].trim(),
            recommendation.future_beats[1].trim(),
            "future beats must describe substantively distinct changes"
        );
        let published_claims = format!(
            "{} {} {} {} {} {}",
            recommendation.route_label,
            recommendation.immediate_gain,
            recommendation.future_beat_changed,
            recommendation.risk_or_lockin,
            recommendation.next_session_hook,
            recommendation.future_beats.join(" "),
        )
        .to_lowercase();
        for unsupported_claim in [
            "governance",
            "conflict",
            "vote",
            "voting",
            "territory",
            "territorial",
            "security",
        ] {
            assert!(
                !published_claims.contains(unsupported_claim),
                "regional-specialist recommendation must not claim unsupported {unsupported_claim} mechanics",
            );
        }
    }
    assert!(
        gameplay
            .branch_recommendations
            .iter()
            .any(|recommendation| {
                recommendation.action_id == "schedule_recipe_smelter_alloy_plate"
            })
    );
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(
                |action| action.action_id == "schedule_recipe_smelter_alloy_plate"
                    && action.disabled_reason.is_none()
            )
    );
}

#[test]
fn runtime_gameplay_actions_expose_scale_out_and_governance_recipes_once_assembler_exists() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(52);
    let build_nonce = 52_u64;
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce,
    );
    complete_smelter_iron_ingot_jobs(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce + 1,
        6,
    );
    build_first_assembler_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce + 10,
    );
    let assembler_site_ledger = crate::runtime::MaterialLedgerId::site(
        server
            .world
            .state()
            .factories
            .get("factory.assembler.mk1")
            .expect("governance-ready assembler")
            .site_id
            .as_str(),
    );
    for (kind, amount) in [
        ("control_chip", 20),
        ("copper_wire", 20),
        ("sensor_pack", 10),
        ("module_rack", 4),
        ("alloy_plate", 10),
        ("hardware_part", 20),
    ] {
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(assembler_site_ledger.clone(), kind, amount)
            .expect("seed governance-ready assembler site ledger");
    }

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay after assembler build in governance stage",
    );
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(
                |action| action.action_id == "schedule_recipe_assembler_sensor_pack"
                    && action.disabled_reason.is_none()
            )
    );
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(
                |action| action.action_id == "schedule_recipe_assembler_module_rack"
                    && action.disabled_reason.is_none()
            )
    );
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(
                |action| action.action_id == "schedule_recipe_assembler_factory_core"
                    && action.disabled_reason.is_none()
            )
    );
}

#[test]
fn runtime_gameplay_action_drops_midloop_ready_after_last_capability_is_recycled() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(61, 6);
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("seed agent");
    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay before recycling the only output capability",
    );
    assert_eq!(gameplay.goal_id, "post_onboarding.choose_midloop_path");
    assert_eq!(
        server.world.state().industry_progress.stage,
        IndustryStage::Governance
    );

    server
        .world
        .test_world_mut()
        .submit_action(Action::RecycleFactory {
            operator_agent_id: agent_id,
            factory_id: "factory.smelter.mk1".to_string(),
        });
    server
        .world
        .test_world_mut()
        .step()
        .expect("recycle smelter capability");

    assert!(!server.world.test_world().has_factory("factory.smelter.mk1"));
    assert_eq!(
        server.world.state().industry_progress.stage,
        IndustryStage::Bootstrap
    );

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay after recycling the only output capability",
    );
    assert_ne!(gameplay.goal_id, "post_onboarding.choose_midloop_path");
    assert!(gameplay.progress_percent < 100);
    assert_ne!(
        gameplay.stage_status,
        PlayerGameplayStageStatus::BranchReady
    );
}

#[test]
fn runtime_gameplay_action_keeps_primary_goal_when_secondary_factory_blocks() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(71);
    let build_nonce = 71_u64;
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce,
    );
    complete_smelter_iron_ingot_jobs(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce + 1,
        3,
    );
    build_first_assembler_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce + 10,
    );
    block_secondary_assembler_via_missing_inputs(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        build_nonce + 11,
    );

    let smelter = server
        .world
        .state()
        .factories
        .get("factory.smelter.mk1")
        .expect("smelter state");
    assert!(smelter.production.current_blocker_kind.is_none());
    let assembler = server
        .world
        .state()
        .factories
        .get("factory.assembler.mk1")
        .expect("assembler state");
    assert!(assembler.production.current_blocker_kind.is_some());

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay with healthy smelter and blocked secondary assembler",
    );
    assert_eq!(
        gameplay.goal_id,
        "post_onboarding.choose_first_expansion_tradeoff"
    );
    assert_eq!(
        gameplay.stage_status,
        PlayerGameplayStageStatus::BranchReady
    );
    assert_eq!(gameplay.blocker_kind, None);
}

#[test]
fn service_gameplay_rejection_does_not_initialize_local_model() {
    use crate::world_service::{SUBMIT_PATH, WorldServicePayloadV1, authority};
    use oasis7_client_api::world_service::{
        IntentOutcome, IntentResponse, SubmitIntentRequest, WORLD_SERVICE_CONTRACT_VERSION,
        WorldServiceErrorKind,
    };

    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(41);
    let service =
        super::super::mock_http::spawn_runtime_live_mock_http_server_until_drop(|request| {
            assert_eq!(request.path, SUBMIT_PATH);
            let original: SubmitIntentRequest<WorldServicePayloadV1> =
                serde_json::from_slice(&request.body).unwrap();
            let WorldServicePayloadV1::GameplayJson(signed_action) = &original.signed_payload
            else {
                panic!("expected original gameplay payload");
            };
            let action: crate::viewer::GameplayActionRequest =
                serde_json::from_slice(signed_action).unwrap();
            assert_eq!(action.action_id, "build_factory_smelter_mk1");
            crate::viewer::verify_gameplay_action_auth_proof(
                &action,
                action.auth.as_ref().unwrap(),
            )
            .expect("the service receives the original Viewer signature");
            let response = authority::sign_service_response(
                SUBMIT_PATH,
                authority::request_digest(SUBMIT_PATH, &original).unwrap(),
                IntentResponse::<serde_json::Value> {
                    gameplay_submit_tick: None,
                    terminal_recovery_authority: None,
                    formal_profile: None,
                    execution_evidence_scope: None,
                    contract_version: WORLD_SERVICE_CONTRACT_VERSION,
                    correlation: original.correlation,
                    outcome: IntentOutcome::Rejected {
                        reason: WorldServiceErrorKind::Unauthorized,
                        rejection_code: None,
                    },
                },
                &test_signer(9).1,
            )
            .unwrap();
            super::super::mock_http::MockHttpResponse {
                status_code: 200,
                body: serde_json::to_string(&response).unwrap(),
            }
        });
    server.config.world_service = Some(super::super::mock_http::test_world_service_config(
        service.base_url(),
        &server.config.world_id,
    ));

    let submit_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: "build_factory_smelter_mk1".to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        41,
        public_key.as_str(),
        private_key.as_str(),
    );
    // A service rejection may not cause local model or execution fallback.
    let before_world = serde_json::to_value(server.world.snapshot()).unwrap();
    let before_events = server.world.test_world().journal().events.clone();
    let before_provider = server.test_canonical_provider_summary();
    let before_session = serde_json::to_value(&server.session_policy).unwrap();
    let before_height = server.last_chain_committed_height;
    let error = server
        .handle_gameplay_action(submit_request)
        .expect_err("authenticated service rejected the original gameplay request");
    assert_eq!(error.code, "world_service_intent_rejected");
    assert_eq!(
        serde_json::to_value(server.world.snapshot()).unwrap(),
        before_world
    );
    assert_eq!(server.world.test_world().journal().events, before_events);
    assert_eq!(server.test_canonical_provider_summary(), before_provider);
    assert_eq!(
        serde_json::to_value(&server.session_policy).unwrap(),
        before_session
    );
    assert_eq!(server.last_chain_committed_height, before_height);
    assert!(!server.world.test_world().has_factory("factory.smelter.mk1"));
    assert!(server.pending_world_service_gameplay.is_empty());
}

#[test]
fn runtime_starter_causal_delta_surfaces_colocated_handoff_guidance_and_quote() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(67);
    let smelter = crate::runtime::MaterialLedgerId::site("site-smelter");
    let builder = crate::runtime::MaterialLedgerId::agent(agent_id.as_str());
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(builder.clone(), "iron_ingot", 6)
        .expect("seed causal builder delta");
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        67,
    );
    let smelter_run = crate::viewer::gameplay_actions::build_runtime_action_from_gameplay_request(
        &crate::viewer::GameplayActionRequest {
            action_id: crate::viewer::ACTION_SCHEDULE_SMELTER_IRON_INGOT.to_string(),
            target_agent_id: agent_id.clone(),
            actor_agent_id: None,
            player_id: "player-industrial-67".to_string(),
            public_key: None,
            auth: None,
        },
    )
    .expect("build smelter iron_ingot action");
    server.world.test_world_mut().submit_action(smelter_run);
    let completed_before = server.world.state().industry_progress.completed_recipe_jobs;
    for _ in 0..14 {
        server
            .world
            .test_world_mut()
            .step()
            .expect("advance smelter run");
        if server.world.state().industry_progress.completed_recipe_jobs > completed_before {
            break;
        }
    }
    let gameplay = expect_player_gameplay(&mut server, "causal colocated handoff guidance");
    let assembler_action = gameplay
        .available_actions
        .iter()
        .find(|item| item.action_id == crate::viewer::ACTION_BUILD_ASSEMBLER_MK1)
        .expect("assembler build action");
    let reason = assembler_action
        .disabled_reason
        .as_deref()
        .expect("causal builder delta disables assembler build until handoff");
    assert!(
        reason.contains("direct_colocated handoff"),
        "reason={reason}"
    );
    assert!(reason.contains("need +4"), "reason={reason}");

    let quote = server
        .world
        .test_world()
        .logistics_transfer_quote(
            agent_id.as_str(),
            &smelter,
            &builder,
            "iron_ingot",
            4,
            0,
            None,
        )
        .expect("colocated quote");
    assert!(quote.submission_feasible);
    assert_eq!(quote.recommendation, "submit_direct_colocated_handoff");
}
