use super::*;
use crate::runtime::{
    FactoryModuleSpec, FactoryProductionState, FactoryState, IndustryStage, MaterialLedgerId,
    MaterialStack, WorldState,
};
use crate::simulator::{
    PlayerGameplayGoalKind, PlayerGameplayRecentFeedback, PlayerGameplayStageStatus,
};
use crate::viewer::FACTORY_SMELTER_MK1;
use oasis7_agent_api::world_action::ResourceKind;

pub(super) fn setup_runtime_industrial_gameplay_session(
    signer_seed: u8,
) -> (ViewerRuntimeLiveServer, String, String, String) {
    let mut server = ViewerRuntimeLiveServer::new(
        ViewerRuntimeLiveServerConfig::new(WorldScenario::Minimal)
            .with_decision_mode(ViewerLiveDecisionMode::Llm),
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
    let (public_key, private_key) = test_signer(signer_seed);
    let register_ack = register_runtime_session(
        &mut server,
        "player-a",
        Some(agent_id.as_str()),
        u64::from(signer_seed.saturating_sub(1)),
        public_key.as_str(),
        private_key.as_str(),
    );
    assert_eq!(
        register_ack.status,
        AuthoritativeRecoveryStatus::SessionRegistered
    );
    (server, agent_id, public_key, private_key)
}

pub(super) fn build_first_smelter_via_gameplay_action(
    server: &mut ViewerRuntimeLiveServer,
    agent_id: &str,
    public_key: &str,
    private_key: &str,
    nonce: u64,
) {
    let build_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: "build_factory_smelter_mk1".to_string(),
            target_agent_id: agent_id.to_string(),
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        nonce,
        public_key,
        private_key,
    );
    let build_ack = server
        .handle_gameplay_action(build_request)
        .expect("queue smelter build");
    assert_eq!(build_ack.action_id, "build_factory_smelter_mk1");
    for _ in 0..2 {
        server
            .world
            .test_world_mut()
            .step()
            .expect("settle smelter build");
    }
    assert!(server.world.test_world().has_factory("factory.smelter.mk1"));
    let factory = server
        .world
        .state()
        .factories
        .get("factory.smelter.mk1")
        .expect("smelter factory state");
    let site_ledger = crate::runtime::MaterialLedgerId::site(factory.site_id.as_str());
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "iron_ore", 400)
        .expect("seed iron ore for repeated recipes");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "carbon_fuel", 120)
        .expect("seed carbon fuel for repeated recipes");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "copper_ore", 60)
        .expect("seed copper ore for smelter recipes");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger, "silicate_ore", 20)
        .expect("seed silicate ore for smelter recipes");
    server
        .world
        .test_world_mut()
        .set_material_balance("hardware_part", 200)
        .expect("seed maintenance parts for repeated recipes");
    server.world.test_world_mut().set_resource_balance(
        oasis7_agent_api::world_action::ResourceKind::Electricity,
        2_000,
    );
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(
            agent_id,
            oasis7_agent_api::world_action::ResourceKind::Electricity,
            2_000,
        )
        .expect("seed factory-builder electricity for repeated recipes");
}

pub(super) fn build_first_assembler_via_gameplay_action(
    server: &mut ViewerRuntimeLiveServer,
    agent_id: &str,
    public_key: &str,
    private_key: &str,
    nonce: u64,
) {
    let agent_ledger = crate::runtime::MaterialLedgerId::agent(agent_id);
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(agent_ledger.clone(), "structural_frame", 8)
        .expect("seed agent structural frame for assembler");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(agent_ledger.clone(), "iron_ingot", 10)
        .expect("seed agent iron ingot for assembler");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(agent_ledger, "copper_wire", 8)
        .expect("seed agent copper wire for assembler");

    let build_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: "build_factory_assembler_mk1".to_string(),
            target_agent_id: agent_id.to_string(),
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        nonce,
        public_key,
        private_key,
    );
    let build_ack = server
        .handle_gameplay_action(build_request)
        .expect("queue assembler build");
    assert_eq!(build_ack.action_id, "build_factory_assembler_mk1");
    for _ in 0..2 {
        server
            .world
            .test_world_mut()
            .step()
            .expect("settle assembler build");
    }
    assert!(
        server
            .world
            .test_world()
            .has_factory("factory.assembler.mk1")
    );
}

fn block_secondary_assembler_via_missing_inputs(
    server: &mut ViewerRuntimeLiveServer,
    agent_id: &str,
    public_key: &str,
    private_key: &str,
    nonce: u64,
) {
    let recipe_request = signed_gameplay_action_request(
        crate::viewer::GameplayActionRequest {
            action_id: "schedule_recipe_assembler_control_chip".to_string(),
            target_agent_id: agent_id.to_string(),
            actor_agent_id: None,
            player_id: "player-a".to_string(),
            public_key: None,
            auth: None,
        },
        nonce,
        public_key,
        private_key,
    );
    let recipe_ack = server
        .handle_gameplay_action(recipe_request)
        .expect("queue blocked assembler recipe");
    assert_eq!(
        recipe_ack.action_id,
        "schedule_recipe_assembler_control_chip"
    );
    for _ in 0..4 {
        server
            .world
            .test_world_mut()
            .step()
            .expect("settle blocked assembler recipe");
        if server
            .world
            .state()
            .factories
            .get("factory.assembler.mk1")
            .and_then(|factory| factory.production.current_blocker_kind.as_ref())
            .is_some()
        {
            break;
        }
    }
    assert!(
        server
            .world
            .state()
            .factories
            .get("factory.assembler.mk1")
            .and_then(|factory| factory.production.current_blocker_kind.as_ref())
            .is_some(),
        "expected assembler blocker after missing-input recipe attempt"
    );
}

fn complete_smelter_iron_ingot_jobs(
    server: &mut ViewerRuntimeLiveServer,
    agent_id: &str,
    public_key: &str,
    private_key: &str,
    start_nonce: u64,
    jobs: u64,
) {
    for offset in 0..jobs {
        let recipe_request = signed_gameplay_action_request(
            crate::viewer::GameplayActionRequest {
                action_id: "schedule_recipe_smelter_iron_ingot".to_string(),
                target_agent_id: agent_id.to_string(),
                actor_agent_id: None,
                player_id: "player-a".to_string(),
                public_key: None,
                auth: None,
            },
            start_nonce + offset,
            public_key,
            private_key,
        );
        let recipe_ack = server
            .handle_gameplay_action(recipe_request)
            .expect("queue iron ingot recipe");
        assert_eq!(recipe_ack.action_id, "schedule_recipe_smelter_iron_ingot");

        let completed_before = server.world.state().industry_progress.completed_recipe_jobs;
        for _ in 0..12 {
            server.world.test_world_mut().step().expect("settle recipe");
            if server.world.state().industry_progress.completed_recipe_jobs > completed_before {
                break;
            }
        }
        assert!(
            server.world.state().industry_progress.completed_recipe_jobs > completed_before,
            "expected one more completed recipe job"
        );
    }
}

pub(crate) fn setup_industrial_gameplay_with_completed_jobs(
    signer_seed: u8,
    jobs: u64,
) -> ViewerRuntimeLiveServer {
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(signer_seed);
    let build_nonce = u64::from(signer_seed);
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
        jobs,
    );
    server
}

pub(super) fn expect_player_gameplay(
    server: &mut ViewerRuntimeLiveServer,
    context: &'static str,
) -> crate::simulator::PlayerGameplaySnapshot {
    server
        .compat_snapshot(Some("player-a"))
        .player_gameplay
        .expect(context)
}

pub(super) fn smelter_schedule_action<'a>(
    gameplay: &'a crate::simulator::PlayerGameplaySnapshot,
    action_id: &str,
) -> &'a crate::simulator::PlayerGameplayAction {
    gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == action_id)
        .unwrap_or_else(|| panic!("missing smelter schedule action {action_id}"))
}

#[test]
fn runtime_gameplay_snapshot_gates_every_smelter_schedule_by_authoritative_resource_affordability()
{
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(29);
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        29,
    );
    let unlocked_smelter_actions = [
        crate::viewer::ACTION_SCHEDULE_SMELTER_IRON_INGOT,
        crate::viewer::ACTION_SCHEDULE_SMELTER_COPPER_WIRE,
        crate::viewer::ACTION_SCHEDULE_SMELTER_POLYMER_RESIN,
    ];

    for (electricity, data, expected_reason) in [
        (0, i64::MAX, Some("insufficient factory-owner electricity")),
        (i64::MAX, 0, None),
        (i64::MAX, i64::MAX, None),
    ] {
        server
            .world
            .test_world_mut()
            .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, electricity)
            .expect("seed electricity");
        server
            .world
            .test_world_mut()
            .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, data)
            .expect("seed data");

        let gameplay = expect_player_gameplay(&mut server, "smelter affordability snapshot");
        for action_id in unlocked_smelter_actions {
            let action = smelter_schedule_action(&gameplay, action_id);
            match expected_reason {
                Some(expected_reason) => {
                    let disabled_reason = action.disabled_reason.as_deref().unwrap_or_else(|| {
                        panic!("insufficient-resource {action_id} should be disabled")
                    });
                    assert!(disabled_reason.contains(expected_reason));
                    assert!(disabled_reason.contains("replenish"));
                }
                None => {
                    assert_eq!(action.disabled_reason, None, "{action_id}");
                    assert!(
                        action.label.contains("Data estimate only")
                            && action.label.contains("non-authoritative"),
                        "{action_id} should retain Data only as an advisory label: {}",
                        action.label
                    );
                }
            }
        }
        assert_eq!(
            server
                .world
                .state()
                .agents
                .get(agent_id.as_str())
                .expect("bound agent")
                .state
                .resources
                .get(ResourceKind::Electricity),
            electricity,
            "availability snapshots must not debit electricity"
        );
        assert_eq!(
            server
                .world
                .state()
                .agents
                .get(agent_id.as_str())
                .expect("bound agent")
                .state
                .resources
                .get(ResourceKind::Data),
            data,
            "availability snapshots must not debit data"
        );
    }

    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, 0)
        .expect("drain electricity for stage precedence");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, 0)
        .expect("drain data for stage precedence");
    let bootstrap_gameplay = expect_player_gameplay(&mut server, "bootstrap alloy snapshot");
    let bootstrap_alloy = smelter_schedule_action(
        &bootstrap_gameplay,
        crate::viewer::ACTION_SCHEDULE_SMELTER_ALLOY_PLATE,
    );
    assert_eq!(
        bootstrap_alloy.disabled_reason.as_deref(),
        Some(
            "requires industry stage scale_out (current: bootstrap); complete additional smelter runs to unlock scale_out"
        ),
        "alloy stage gate takes precedence until the recipe is unlocked"
    );

    let mut scale_out_server = setup_industrial_gameplay_with_completed_jobs(30, 3);
    let scale_out_agent_id = scale_out_server
        .world
        .state()
        .agents
        .keys()
        .next()
        .cloned()
        .expect("scale-out agent");
    assert_eq!(
        scale_out_server.world.state().industry_progress.stage,
        IndustryStage::ScaleOut
    );
    let scale_out_site_ledger = MaterialLedgerId::site(
        scale_out_server
            .world
            .state()
            .factories
            .get(FACTORY_SMELTER_MK1)
            .expect("scale-out smelter")
            .site_id
            .as_str(),
    );
    scale_out_server
        .world
        .test_world_mut()
        .set_ledger_material_balance(scale_out_site_ledger.clone(), "iron_ingot", 200)
        .expect("seed alloy iron ingot");
    scale_out_server
        .world
        .test_world_mut()
        .set_ledger_material_balance(scale_out_site_ledger, "copper_wire", 200)
        .expect("seed alloy copper wire");
    for (electricity, data, expected_reason) in [
        (0, i64::MAX, Some("insufficient factory-owner electricity")),
        (i64::MAX, 0, None),
        (i64::MAX, i64::MAX, None),
    ] {
        scale_out_server
            .world
            .test_world_mut()
            .set_agent_resource_balance(
                scale_out_agent_id.as_str(),
                ResourceKind::Electricity,
                electricity,
            )
            .expect("seed scale-out electricity");
        scale_out_server
            .world
            .test_world_mut()
            .set_agent_resource_balance(scale_out_agent_id.as_str(), ResourceKind::Data, data)
            .expect("seed scale-out data");
        let gameplay = expect_player_gameplay(&mut scale_out_server, "scale-out alloy snapshot");
        let alloy = smelter_schedule_action(
            &gameplay,
            crate::viewer::ACTION_SCHEDULE_SMELTER_ALLOY_PLATE,
        );
        match expected_reason {
            Some(expected_reason) => {
                let disabled_reason = alloy
                    .disabled_reason
                    .as_deref()
                    .expect("insufficient-resource alloy schedule should be disabled");
                assert!(disabled_reason.contains(expected_reason));
                assert!(disabled_reason.contains("replenish"));
            }
            None => {
                assert_eq!(alloy.disabled_reason, None);
                assert!(
                    alloy.label.contains("Data estimate only")
                        && alloy.label.contains("non-authoritative"),
                    "alloy schedule should retain Data only as an advisory label: {}",
                    alloy.label
                );
            }
        }
        assert_eq!(
            scale_out_server
                .world
                .state()
                .agents
                .get(scale_out_agent_id.as_str())
                .expect("scale-out agent")
                .state
                .resources
                .get(ResourceKind::Electricity),
            electricity,
            "alloy availability snapshots must not debit electricity"
        );
        assert_eq!(
            scale_out_server
                .world
                .state()
                .agents
                .get(scale_out_agent_id.as_str())
                .expect("scale-out agent")
                .state
                .resources
                .get(ResourceKind::Data),
            data,
            "alloy availability snapshots must not debit data"
        );
    }
}

fn small_player_test_factory_spec(factory_id: &str) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.to_string(),
        display_name: "Test Smelter MK1".to_string(),
        tier: 2,
        tags: vec!["smelter".to_string(), "thermal".to_string()],
        build_cost: vec![MaterialStack::new("structural_frame", 12)],
        build_time_ticks: 1,
        base_power_draw: 20,
        recipe_slots: 2,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

#[test]
fn runtime_gameplay_action_promotes_first_output_into_resilient_production_goal() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(31, 1);
    let gameplay = expect_player_gameplay(&mut server, "player gameplay after industrial progress");
    assert_eq!(
        gameplay.goal_id,
        "post_onboarding.stabilize_first_line_after_output"
    );
    assert_eq!(
        gameplay.goal_title,
        "Harden your first output into resilient production"
    );
    assert_eq!(gameplay.progress_percent, 80);
    assert_eq!(gameplay.stage_status, PlayerGameplayStageStatus::Active);
}

#[test]
fn runtime_gameplay_snapshot_surfaces_same_loop_repeat_count_before_new_leverage() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(32, 2);
    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay after repeated first-line output",
    );
    assert_eq!(
        gameplay.goal_id,
        "post_onboarding.stabilize_first_line_after_output"
    );
    assert_eq!(gameplay.same_loop_repeat_count, 2);
    assert_eq!(gameplay.leverage_class.as_deref(), Some("throughput_only"));
    assert!(!gameplay.grind_only_flag);
}

#[test]
fn runtime_gameplay_snapshot_does_not_infer_recovery_from_english_feedback() {
    let make = |reason: &str| {
        let feedback = PlayerGameplayRecentFeedback {
            request_auth_nonce: None,
            action: "step".into(),
            stage: "blocked".into(),
            effect: "no committed recovery".into(),
            intent_summary: None,
            target_agent_id: None,
            reason: Some(reason.into()),
            hint: None,
            delta_logical_time: 0,
            delta_event_seq: 0,
        };
        super::super::gameplay_snapshot::build_player_gameplay_snapshot(
            &WorldState::default(),
            None,
            true,
            Some(&feedback),
            None,
            None,
            true,
            None,
            false,
            true,
            None,
            false,
        )
    };
    let english = make(
        "only viable continuation requires major power sponsorship; no independent path remains",
    );
    let translated = make("当前观察没有恢复证据");
    assert_eq!(
        english.requires_major_power_sponsorship,
        translated.requires_major_power_sponsorship
    );
    assert_eq!(english.repair_available, None);
    assert_eq!(english.rebuild_available, None);
    assert_eq!(english.pivot_available, None);
    assert!(english.recovery_options.is_empty());
}

#[test]
fn runtime_gameplay_snapshot_keeps_unsupported_recovery_unknown() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(42, 4);
    let gameplay = expect_player_gameplay(&mut server, "canonical recovery query");
    assert_eq!(gameplay.repair_available, None);
    assert_eq!(gameplay.rebuild_available, None);
    assert_eq!(gameplay.pivot_available, None);
    assert!(gameplay.recovery_options.is_empty());
    let query = gameplay.gameplay_capability.expect("actual server query");
    for kind in ["repair", "rebuild", "pivot"] {
        let option = query["recovery"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["kind"] == kind)
            .unwrap();
        assert_eq!(option["status"], "unknown");
        assert_eq!(option["reason_code"], "unsupported_recovery_action");
        assert!(option["action"].is_null());
    }
}

#[test]
fn runtime_gameplay_snapshot_does_not_borrow_retired_agent_factory_for_branch_progress() {
    let mut state = WorldState::default();
    state.industry_progress.stage = IndustryStage::ScaleOut;
    state.industry_progress.completed_recipe_jobs = 4;
    state.factories.insert(
        FACTORY_SMELTER_MK1.to_string(),
        FactoryState {
            factory_id: FACTORY_SMELTER_MK1.to_string(),
            site_id: "runtime:10:20:0".to_string(),
            builder_agent_id: "retired-agent".to_string(),
            spec: small_player_test_factory_spec(FACTORY_SMELTER_MK1),
            input_ledger: MaterialLedgerId::world(),
            output_ledger: MaterialLedgerId::world(),
            durability_ppm: 1_000_000,
            production: FactoryProductionState {
                completed_jobs: 4,
                last_completed_at: Some(12),
                last_completed_recipe_id: Some("recipe.smelter.iron_ingot".to_string()),
                ..FactoryProductionState::default()
            },
            location_anchor_revision: None,
            site_authority_revision: None,
            site_location_id: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 1,
        },
    );
    let gameplay = super::super::gameplay_snapshot::build_player_gameplay_snapshot(
        &state,
        Some("missing-agent"),
        true,
        None,
        None,
        None,
        true,
        None,
        false,
        true,
        None,
        false,
    );
    assert_eq!(gameplay.stage_status, PlayerGameplayStageStatus::Active);
    assert_eq!(
        gameplay.execution_state,
        crate::simulator::PlayerGameplayExecutionState::Executing
    );
    assert!(gameplay.branch_recommendations.is_empty());
    assert_eq!(gameplay.blocker_kind, None);
    assert_eq!(
        gameplay.goal_kind,
        PlayerGameplayGoalKind::EstablishFirstCapability
    );
    assert_eq!(gameplay.branch_hint, None);
}

#[path = "industrial_progression_midloop_and_handoff.rs"]
mod midloop_and_handoff;
