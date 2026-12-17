use super::pos;
use crate::{Action, World};
use oasis7_agent_api::world_action::ResourceKind;

fn register_agents(world: &mut World, agent_ids: &[&str]) {
    for (index, agent_id) in agent_ids.iter().enumerate() {
        world.submit_action(Action::RegisterAgent {
            agent_id: (*agent_id).to_string(),
            pos: pos(index as i64, 0),
        });
    }
    world.step().expect("register agents");
}

fn form_war_alliances(world: &mut World) {
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "a".to_string(),
        alliance_id: "alliance.red".to_string(),
        members: vec!["b".to_string()],
        charter: "charter.red".to_string(),
    });
    world.step().expect("form aggressor alliance");
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "c".to_string(),
        alliance_id: "alliance.blue".to_string(),
        members: vec!["d".to_string(), "e".to_string()],
        charter: "charter.blue".to_string(),
    });
    world.step().expect("form defender alliance");
}

fn seed_declaration_resources(world: &mut World) {
    world
        .set_agent_resource_balance("a", ResourceKind::Electricity, 120)
        .expect("seed aggressor electricity");
    world
        .set_agent_resource_balance("a", ResourceKind::Data, 120)
        .expect("seed aggressor data");
}

#[test]
fn war_declaration_quote_is_deterministic_non_mutating_and_exposes_projected_core_outcome() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);

    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();
    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("declaring alliance can inspect a war quote before submission");
    let repeated_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("war quote remains available without submitting an action");

    assert_eq!(quote, repeated_quote);
    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(world.journal(), &journal_before);
    assert_eq!(quote.actor_alliance_id, "alliance.red");
    assert_eq!(quote.target_alliance_id, "alliance.blue");
    assert_eq!(quote.action_kind, "declare_war");
    assert_eq!(quote.intensity, 3);
    assert_eq!(quote.settlement_path, "core_fallback");
    assert_eq!(quote.war_duration_ticks, 12);
    assert_eq!(quote.aggressor_score_estimate, 23);
    assert_eq!(quote.defender_score_estimate, 30);
    assert_eq!(quote.likely_winner_before_action, "alliance.blue");
    assert_eq!(quote.victory_margin_estimate, -7);
    assert!(quote.conflict_window_blocked_until > world.state().time);
    assert!(quote.settlement_risk.contains("loss"));
    assert!(!quote.expected_narrative_or_module_reward.is_empty());
}

#[test]
fn war_declaration_quote_reports_minimum_winning_intensity_from_the_active_settlement_path() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("war quote for a reachable threshold");

    // Core score: red members 2 * 10 + intensity, blue members 3 * 10. A tie wins.
    assert_eq!(quote.minimum_winning_intensity, Some(10));
    assert!(!quote.mobilization_affordable);
    assert_eq!(quote.recommended_war_action, "gather_resources");
    assert_eq!(quote.alternative_action, "gather_resources");
    assert!(
        quote
            .why_this_war_is_worth_or_risky
            .contains("mobilization")
    );
}

#[test]
fn war_declaration_quote_blocks_a_recommended_declaration_until_mobilization_is_affordable() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 10)
        .expect("quote exposes the affordability blocker");

    assert_eq!(quote.mobilization_electricity_required, 52);
    assert_eq!(quote.mobilization_electricity_current, 0);
    assert_eq!(quote.mobilization_electricity_after, -52);
    assert_eq!(quote.mobilization_data_required, 38);
    assert_eq!(quote.mobilization_data_current, 0);
    assert_eq!(quote.mobilization_data_after, -38);
    assert!(!quote.mobilization_affordable);
    assert_eq!(quote.recommended_war_action, "gather_resources");
    assert!(
        quote
            .why_this_war_is_worth_or_risky
            .contains("mobilization")
    );
}

#[test]
fn war_declaration_quote_allows_an_exactly_affordable_winning_declaration() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    world
        .set_agent_resource_balance("a", ResourceKind::Electricity, 52)
        .expect("seed exact electricity cost");
    world
        .set_agent_resource_balance("a", ResourceKind::Data, 38)
        .expect("seed exact data cost");

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 10)
        .expect("quote accepts exact affordability");

    assert!(quote.mobilization_affordable);
    assert_eq!(quote.mobilization_electricity_after, 0);
    assert_eq!(quote.mobilization_data_after, 0);
    assert_eq!(quote.recommended_war_action, "declare_war");
}

#[test]
fn war_declaration_quote_fails_closed_when_the_m5_war_reducer_is_active() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    // This quote guard depends on a genuinely activated registry entry, not
    // execution of the canonical M5 bytecode. Register a local module through
    // the existing proposal lifecycle so this unit test cannot recursively
    // build/download the full bootstrap while its parent Cargo holds locks.
    // Canonical bootstrap and execution remain covered by the full-tier tests.
    use crate::{
        GameplayContract, GameplayModuleKind, M5_GAMEPLAY_MODULE_VERSION,
        M5_GAMEPLAY_WAR_MODULE_ID, ModuleAbiContract, ModuleKind, ModuleLimits, ModuleManifest,
        ModuleRole,
    };
    let bytes =
        hex::decode("0061736d0100000001040160000003020100070a010672656475636500000a040102000b")
            .expect("local valid module exporting reduce");
    let hash = super::super::util::sha256_hex(&bytes);
    world
        .register_module_artifact(hash.clone(), &bytes)
        .expect("register local module");
    super::modules::activate_module_manifest(
        &mut world,
        ModuleManifest {
            module_id: M5_GAMEPLAY_WAR_MODULE_ID.into(),
            name: "Local war quote guard fixture".into(),
            version: M5_GAMEPLAY_MODULE_VERSION.into(),
            kind: ModuleKind::Reducer,
            role: ModuleRole::Gameplay,
            wasm_hash: hash.clone(),
            interface_version: "wasm-1".into(),
            artifact_identity: Some(super::signed_test_artifact_identity(&hash)),
            abi_contract: ModuleAbiContract {
                abi_version: Some(1),
                input_schema: Some("gameplay.input@1".into()),
                output_schema: Some("gameplay.output@1".into()),
                gameplay: Some(GameplayContract {
                    kind: GameplayModuleKind::War,
                    game_modes: vec!["sandbox".into()],
                    min_players: 2,
                    max_players: None,
                }),
                ..Default::default()
            },
            exports: vec!["reduce".into()],
            subscriptions: vec![],
            required_caps: vec![],
            limits: ModuleLimits {
                max_mem_bytes: 64 * 1024,
                max_gas: 10_000,
                max_call_rate: 1,
                max_output_bytes: 1024,
                max_effects: 0,
                max_emits: 0,
            },
        },
    );
    assert!(
        world
            .module_registry()
            .active
            .contains_key(M5_GAMEPLAY_WAR_MODULE_ID)
    );

    assert_eq!(
        world.war_declaration_quote("a", "alliance.red", "alliance.blue", 3),
        Err("war_declaration_quote_missing")
    );
}

#[test]
fn war_declaration_quote_waits_for_a_related_queued_declaration() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    seed_declaration_resources(&mut world);
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.quote.pending".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "hold belt".to_string(),
        intensity: 3,
    });

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("queued action remains an advisory blocker");

    assert_eq!(quote.conflict_status, "pending_conflict");
    assert_eq!(quote.recommended_war_action, "wait");
    assert_eq!(quote.conflict_window_blocked_until, world.state().time);
    assert!(
        quote
            .why_this_war_is_worth_or_risky
            .contains("queued DeclareWar")
    );
}

#[test]
fn war_declaration_quote_does_not_promise_a_retry_tick_for_an_invalid_queued_declaration() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.quote.pending.invalid".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: String::new(),
        intensity: 1,
    });

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 10)
        .expect("queued declaration is an advisory blocker before admission");

    assert_eq!(quote.conflict_status, "pending_conflict");
    assert_eq!(quote.conflict_window_blocked_until, world.state().time);
}

#[test]
fn war_declaration_quote_does_not_use_a_queued_declaration_intensity_as_a_retry_promise() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    seed_declaration_resources(&mut world);
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.quote.pending.low-intensity".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "hold belt".to_string(),
        intensity: 1,
    });

    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 10)
        .expect("queued declaration is an advisory blocker before admission");

    assert_eq!(quote.conflict_status, "pending_conflict");
    assert_eq!(quote.conflict_window_blocked_until, world.state().time);
}

#[test]
fn war_declaration_quote_keeps_an_active_conflict_blocker_and_wait_alternative_visible() {
    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    seed_declaration_resources(&mut world);
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".to_string(),
        war_id: "war.quote.active".to_string(),
        aggressor_alliance_id: "alliance.red".to_string(),
        defender_alliance_id: "alliance.blue".to_string(),
        objective: "hold belt".to_string(),
        intensity: 3,
    });
    world.step().expect("declare active war");

    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();
    let quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 3)
        .expect("active-conflict quote must explain why another declaration is blocked");

    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(world.journal(), &journal_before);
    assert!(
        quote
            .reentry_cooldown_or_active_conflict_blocker
            .contains("active war")
    );
    assert_eq!(quote.alternative_action, "wait");
    assert_eq!(quote.recommended_war_action, "wait");
    let active_war = world
        .state()
        .wars
        .get("war.quote.active")
        .expect("declared war is active");
    assert_eq!(
        quote.conflict_window_blocked_until,
        active_war
            .declared_at
            .saturating_add(active_war.max_duration_ticks.max(1))
    );
    assert!(quote.why_this_war_is_worth_or_risky.contains("active"));
}

#[test]
fn war_declaration_quote_exposes_versioned_checkpoint_logistics_runway_and_preserves_default_defer()
{
    use crate::{MaterialLedgerId, MaterialTransitPriority};
    use oasis7_agent_api::conflict_logistics::{
        ConflictResolutionOutcomeV1, ConflictSettlementProfileV1,
    };
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, SpatialCrisisAnchor,
    };

    let mut world = World::new();
    register_agents(&mut world, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut world);
    seed_declaration_resources(&mut world);

    // Default War=Defer profile leaves versioned fields None and settlement_path == core_fallback.
    let default_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 10)
        .expect("default quote");
    assert_eq!(default_quote.settlement_path, "core_fallback");
    assert!(default_quote.estimated_supply_runway_windows.is_none());
    assert!(default_quote.route_loss_sensitivity_bps.is_none());
    assert!(default_quote.defender_hold_threshold.is_none());

    // Opt into explicit versioned CheckpointLogisticsV1 profile.
    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .expect("enable versioned profile");

    // Supply-starved aggressor (even at intensity 10): runway == 0 -> defender_holds_status_quo!
    let starved_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 2)
        .expect("starved checkpoint quote");
    assert_eq!(starved_quote.settlement_path, "checkpoint_logistics_v1");
    assert_eq!(starved_quote.estimated_supply_runway_windows, Some(0));
    assert_eq!(starved_quote.defender_hold_threshold, Some(15));
    assert_eq!(starved_quote.projected_outcome, "defender_holds_status_quo");
    assert_eq!(starved_quote.likely_winner_before_action, "alliance.blue");
    assert_eq!(
        starved_quote.recommended_war_action,
        "stage_checkpoint_supply"
    );
    assert_eq!(
        starved_quote
            .conflict_logistics_preview
            .as_ref()
            .map(|p| p.tie_or_starvation_outcome),
        Some(ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo)
    );

    // Stage physical alloy_plate & hardware_part for aggressor and register an active logistics route.
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("a"), "alloy_plate", 60)
        .expect("seed alloy_plate");
    world
        .set_ledger_material_balance(MaterialLedgerId::agent("b"), "hardware_part", 40)
        .expect("seed hardware_part");
    world.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "a".to_string(),
        from_ledger: MaterialLedgerId::agent("a"),
        to_ledger: MaterialLedgerId::agent("b"),
        kind: "alloy_plate".to_string(),
        distance_km: 10,
        priority: MaterialTransitPriority::Urgent,
        capacity_units: 100,
        tariff_electricity_per_unit: 0,
    });
    world.step().expect("register route");
    let edge_id = world
        .state()
        .logistics_routes
        .keys()
        .next()
        .cloned()
        .expect("registered route id");

    let supplied_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 2)
        .expect("supplied checkpoint quote");
    assert!(supplied_quote.estimated_supply_runway_windows.unwrap_or(0) > 0);
    assert_eq!(supplied_quote.projected_outcome, "attacker_wins_control");
    assert_eq!(supplied_quote.likely_winner_before_action, "alliance.red");

    // Register a CrisisInstanceV2 on edge-red-front: forecast phase keeps route_loss_sensitivity_bps unchanged,
    // while active phase raises route_loss_sensitivity_bps and lowers runway_windows!
    let now = world.state().time;
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-edge-front",
        "debris_shear",
        4,
        SpatialCrisisAnchor::LogisticsEdge(edge_id),
        now,
        2,
        now + 2,
        now + 6,
        CrisisRuleModifier {
            route_loss_multiplier_bps: 40_000,
            route_loss_surcharge_bps_per_km: 300,
            power_attenuation_bps: 0,
            ambient_wear_multiplier_bps: 10_000,
        },
        now,
    )
    .expect("valid edge crisis");
    world
        .register_spatial_crisis_v2(crisis)
        .expect("register edge crisis");

    let forecast_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 2)
        .expect("forecast edge crisis quote");
    assert_eq!(
        forecast_quote.route_loss_sensitivity_bps,
        supplied_quote.route_loss_sensitivity_bps
    );

    world.step().expect("advance tick +1");
    world.step().expect("advance tick +2 (active_from_tick)");
    let active_crisis_quote = world
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 2)
        .expect("active edge crisis quote");
    assert!(
        active_crisis_quote.route_loss_sensitivity_bps > forecast_quote.route_loss_sensitivity_bps
    );
    assert!(
        active_crisis_quote.estimated_supply_runway_windows
            < forecast_quote.estimated_supply_runway_windows
    );
    assert_ne!(
        active_crisis_quote.state_fingerprint,
        forecast_quote.state_fingerprint
    );
}
