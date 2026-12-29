use super::*;
use crate::simulator::{PlayerGameplayGoalKind, PlayerGameplayStageStatus};

#[test]
fn runtime_gameplay_action_unlocks_first_expansion_tradeoff_after_scale_out() {
    let _guard = lock_test_llm_env();
    let mut server = setup_industrial_gameplay_with_completed_jobs(41, 4);
    let agent_id = server
        .world
        .state()
        .agents
        .keys()
        .next()
        .expect("scale-out agent")
        .clone();
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, i64::MAX)
        .expect("fund scale-out agent electricity");
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, i64::MAX)
        .expect("fund scale-out agent data");
    let smelter_site_ledger = crate::runtime::MaterialLedgerId::site(
        server
            .world
            .state()
            .factories
            .get(crate::viewer::FACTORY_SMELTER_MK1)
            .expect("scale-out smelter")
            .site_id
            .as_str(),
    );
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(smelter_site_ledger.clone(), "iron_ingot", 200)
        .expect("seed scale-out alloy iron ingot");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(smelter_site_ledger, "copper_wire", 200)
        .expect("seed scale-out alloy copper wire");
    let builder_ledger = crate::runtime::MaterialLedgerId::agent(agent_id.as_str());
    for (kind, amount) in [
        ("structural_frame", 8),
        ("iron_ingot", 10),
        ("copper_wire", 8),
    ] {
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(builder_ledger.clone(), kind, amount)
            .expect("seed scale-out assembler construction material");
    }
    server
        .world
        .test_world_mut()
        .set_resource_balance(ResourceKind::Electricity, 2_000);
    let gameplay = expect_player_gameplay(&mut server, "player gameplay after scale-out");
    assert_eq!(
        gameplay.goal_id,
        "post_onboarding.choose_first_expansion_tradeoff"
    );
    assert_eq!(
        gameplay.goal_kind,
        PlayerGameplayGoalKind::ChooseFirstExpansionTradeoff
    );
    assert_eq!(
        gameplay.stage_status,
        PlayerGameplayStageStatus::BranchReady
    );
    assert_eq!(gameplay.progress_percent, 92);
    assert!(
        gameplay
            .branch_hint
            .as_deref()
            .is_some_and(|hint| hint.contains("throughput expansion"))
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
    assert!(
        gameplay
            .available_actions
            .iter()
            .any(|action| action.action_id == "build_factory_assembler_mk1")
    );
    assert!((1..=3).contains(&gameplay.branch_recommendations.len()));
    assert_eq!(
        gameplay
            .branch_recommendations
            .iter()
            .map(|recommendation| recommendation.action_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "schedule_recipe_smelter_alloy_plate",
            "build_factory_assembler_mk1",
        ]
    );
    for recommendation in &gameplay.branch_recommendations {
        assert!(!recommendation.route_label.trim().is_empty());
        assert!(!recommendation.immediate_gain.trim().is_empty());
        assert!(!recommendation.future_beat_changed.trim().is_empty());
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
        assert!(!recommendation.risk_or_lockin.trim().is_empty());
        assert!(!recommendation.next_session_hook.trim().is_empty());
        assert!(
            gameplay
                .available_actions
                .iter()
                .any(|action| action.action_id == recommendation.action_id
                    && action.disabled_reason.is_none())
        );
    }
    assert_eq!(
        gameplay.small_player_lane_id.as_deref(),
        Some("local_operator")
    );
    assert_eq!(
        gameplay.leverage_class.as_deref(),
        Some("regional_specialization_option")
    );
    assert_eq!(gameplay.same_loop_repeat_count, 4);
    assert!(!gameplay.grind_only_flag);
    assert_eq!(
        gameplay.major_power_dependency_status.as_deref(),
        Some("unverified")
    );
    assert_eq!(gameplay.recovery_path_kind.as_deref(), Some("unverified"));
    assert!(
        gameplay
            .recovery_path_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("unknown"))
    );
}

#[test]
fn runtime_gameplay_actions_gate_assembler_build_on_complete_authoritative_builder_ledger() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(35);
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        35,
    );
    settle_one_smelter_iron_ingot_job(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        36,
    );
    let agent_ledger = crate::runtime::MaterialLedgerId::agent(agent_id.as_str());
    for (structural_frames, expect_enabled) in [(8, true), (0, false)] {
        for (material, amount) in [
            ("iron_ingot", 10),
            ("copper_wire", 8),
            ("structural_frame", structural_frames),
        ] {
            server
                .world
                .test_world_mut()
                .set_ledger_material_balance(agent_ledger.clone(), material, amount)
                .expect("seed builder ledger material");
        }
        let gameplay = expect_player_gameplay(&mut server, "assembler builder ledger check");
        let assembler_action = gameplay
            .available_actions
            .iter()
            .find(|action| action.action_id == "build_factory_assembler_mk1")
            .expect("assembler build action");
        if expect_enabled {
            assert_eq!(assembler_action.disabled_reason, None);
        } else {
            let reason = assembler_action
                .disabled_reason
                .as_deref()
                .expect("split ledger cost should keep assembler action disabled");
            assert!(reason.contains("insufficient builder material"));
            assert!(reason.contains("structural_frame"));
            assert!(reason.contains("replenish"));
        }
    }
}

#[test]
fn runtime_gameplay_actions_allow_build_when_profile_kind_differs_from_factory_id() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(42);
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        42,
    );
    settle_one_smelter_iron_ingot_job(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        43,
    );

    let mut profile = server
        .world
        .state()
        .factory_construction_power_profiles
        .get(crate::viewer::FACTORY_ASSEMBLER_MK1)
        .cloned()
        .expect("assembler construction power profile");
    profile.factory_kind = "assembler_mk1_profile_kind".to_string();
    profile.authority_revision = profile.authority_revision.saturating_add(1);
    server
        .world
        .test_world_mut()
        .set_factory_construction_power_profile(profile)
        .expect("update assembler construction power profile kind");

    let agent_ledger = crate::runtime::MaterialLedgerId::agent(agent_id.as_str());
    for (kind, amount) in [
        ("structural_frame", 8),
        ("iron_ingot", 10),
        ("copper_wire", 8),
    ] {
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(agent_ledger.clone(), kind, amount)
            .expect("seed assembler build material");
    }

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay with valid exact-id profile and distinct profile kind",
    );
    let assembler_action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "build_factory_assembler_mk1")
        .expect("assembler build action");
    assert_eq!(
        assembler_action.disabled_reason, None,
        "runtime-valid profile kind metadata must not disable exact factory-id build"
    );
}

#[test]
fn runtime_gameplay_actions_do_not_enable_assembler_build_from_world_ledger() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(37);
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        37,
    );
    settle_one_smelter_iron_ingot_job(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        38,
    );
    let builder_ledger = crate::runtime::MaterialLedgerId::agent(agent_id.as_str());
    let world_ledger = crate::runtime::MaterialLedgerId::world();
    for (kind, amount) in [
        ("structural_frame", 8),
        ("iron_ingot", 10),
        ("copper_wire", 8),
    ] {
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(builder_ledger.clone(), kind, 0)
            .expect("drain authoritative builder ledger");
        server
            .world
            .test_world_mut()
            .set_ledger_material_balance(world_ledger.clone(), kind, amount)
            .expect("seed world compatibility ledger");
    }

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay with construction materials only on world ledger",
    );
    let assembler_action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "build_factory_assembler_mk1")
        .expect("assembler build action");
    let disabled_reason = assembler_action
        .disabled_reason
        .as_deref()
        .expect("world ledger must not enable builder construction");
    assert!(disabled_reason.contains("insufficient builder material"));
    assert!(disabled_reason.contains(builder_ledger.to_string().as_str()));
    assert!(disabled_reason.contains("replenish"));
}

#[test]
fn runtime_gameplay_actions_disable_factory_build_when_builder_power_is_insufficient() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, _, _) = setup_runtime_industrial_gameplay_session(38);
    server
        .world
        .test_world_mut()
        .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, 0)
        .expect("drain builder construction power");

    let gameplay = expect_player_gameplay(&mut server, "builder power readiness snapshot");
    let action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "build_factory_smelter_mk1")
        .expect("smelter build action");
    let disabled_reason = action
        .disabled_reason
        .as_deref()
        .expect("missing builder power must disable construction");
    assert!(disabled_reason.contains("insufficient builder electricity"));
    assert!(disabled_reason.contains("replenish electricity"));
}

#[test]
fn runtime_gameplay_actions_disable_factory_build_when_site_authority_is_inactive() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, _, _) = setup_runtime_industrial_gameplay_session(39);
    let mut site_authority = server
        .world
        .state()
        .factory_site_authorities
        .get("site-smelter")
        .expect("smelter site authority")
        .clone();
    site_authority.authority_revision = site_authority.authority_revision.saturating_add(1);
    site_authority.active = false;
    server
        .world
        .test_world_mut()
        .set_factory_site_authority(site_authority)
        .expect("deactivate smelter site authority");

    let gameplay = expect_player_gameplay(&mut server, "inactive site readiness snapshot");
    let action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "build_factory_smelter_mk1")
        .expect("smelter build action");
    let disabled_reason = action
        .disabled_reason
        .as_deref()
        .expect("inactive site authority must disable construction");
    assert!(disabled_reason.contains("site authority inactive_or_stale"));
    assert!(disabled_reason.contains("chunk_ready=true"));
    assert!(
        disabled_reason.contains(agent_id.as_str()) || disabled_reason.contains("site-smelter")
    );
}

#[test]
fn runtime_gameplay_actions_do_not_enable_assembler_schedule_from_world_ledger() {
    let _guard = lock_test_llm_env();
    let (mut server, agent_id, public_key, private_key) =
        setup_runtime_industrial_gameplay_session(40);
    build_first_smelter_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        40,
    );
    settle_one_smelter_iron_ingot_job(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        41,
    );
    build_first_assembler_via_gameplay_action(
        &mut server,
        agent_id.as_str(),
        public_key.as_str(),
        private_key.as_str(),
        50,
    );
    let assembler_site = server
        .world
        .state()
        .factories
        .get("factory.assembler.mk1")
        .expect("assembler factory state")
        .site_id
        .clone();
    let site_ledger = crate::runtime::MaterialLedgerId::site(assembler_site);
    let world_ledger = crate::runtime::MaterialLedgerId::world();
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(site_ledger.clone(), "iron_ingot", 0)
        .expect("drain authoritative assembler site ledger");
    server
        .world
        .test_world_mut()
        .set_ledger_material_balance(world_ledger, "iron_ingot", 8)
        .expect("seed world compatibility ledger");

    let gameplay = expect_player_gameplay(
        &mut server,
        "player gameplay with assembler inputs only on world ledger",
    );
    let gear_action = gameplay
        .available_actions
        .iter()
        .find(|action| action.action_id == "schedule_recipe_assembler_gear")
        .expect("assembler gear schedule action");
    let disabled_reason = gear_action
        .disabled_reason
        .as_deref()
        .expect("world ledger must not enable assembler scheduling");
    assert!(disabled_reason.contains("insufficient iron_ingot"));
    assert!(disabled_reason.contains(site_ledger.to_string().as_str()));
    assert!(disabled_reason.contains("replenish"));
}
