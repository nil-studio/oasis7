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
fn war_declaration_quote_exposes_versioned_checkpoint_logistics_runway_tie_and_crisis_sensitivity()
{
    use crate::{Action, MaterialLedgerId, MaterialTransitPriority};
    use oasis7_agent_api::conflict_logistics::{
        ConflictResolutionOutcomeV1 as Out, ConflictSettlementProfileV1 as Prof,
    };
    use oasis7_agent_api::spatial_beacon::{CrisisInstanceV2, SpatialCrisisAnchor};
    let mut w = World::new();
    register_agents(&mut w, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut w);
    // Exact intensity-2 mobilization electricity (20) leaves 0 post-mobilization electricity for checkpoint supply.
    w.set_agent_resource_balance("a", ResourceKind::Electricity, 20)
        .unwrap();
    w.set_agent_resource_balance("a", ResourceKind::Data, 120)
        .unwrap();
    let q = |w: &World, i| {
        w.war_declaration_quote("a", "alliance.red", "alliance.blue", i)
            .unwrap()
    };
    let dq = q(&w, 10);
    assert!(dq.settlement_path == "core_fallback" && dq.estimated_supply_runway_windows.is_none());
    w.set_versioned_conflict_settlement_profile(Prof::CheckpointLogisticsV1)
        .unwrap();
    let sq = q(&w, 2);
    assert_eq!(
        (
            sq.settlement_path.as_str(),
            sq.minimum_winning_intensity,
            sq.estimated_supply_runway_windows,
            sq.defender_hold_threshold,
            sq.aggressor_score_estimate,
            sq.defender_score_estimate,
            sq.victory_margin_estimate,
            sq.projected_outcome.as_str(),
            sq.likely_winner_before_action.as_str(),
            sq.recommended_war_action.as_str(),
            sq.alternative_action.as_str(),
            sq.settlement_risk_code.as_str(),
        ),
        (
            "checkpoint_logistics_v1",
            None,
            Some(0),
            Some(15),
            0,
            0,
            0,
            "defender_holds_status_quo",
            "alliance.blue",
            "stage_checkpoint_supply",
            "negotiate",
            "loss_resource_and_reputation",
        )
    );
    assert!(
        !sq.why_this_war_is_worth_or_risky.contains("recruit")
            && !sq
                .why_this_war_is_worth_or_risky
                .contains("minimum winning intensity")
    );
    assert_eq!(
        sq.conflict_logistics_preview
            .as_ref()
            .map(|p| p.tie_or_starvation_outcome),
        Some(Out::DefenderHoldsStatusQuo)
    );
    w.set_agent_resource_balance("a", ResourceKind::Electricity, 120)
        .unwrap();
    w.set_ledger_material_balance(MaterialLedgerId::agent("a"), "alloy_plate", 60)
        .unwrap();
    w.set_ledger_material_balance(MaterialLedgerId::agent("b"), "hardware_part", 40)
        .unwrap();
    w.submit_action(Action::RegisterLogisticsRoute {
        requester_agent_id: "a".into(),
        from_ledger: MaterialLedgerId::agent("a"),
        to_ledger: MaterialLedgerId::agent("b"),
        kind: "alloy_plate".into(),
        distance_km: 10,
        priority: MaterialTransitPriority::Urgent,
        capacity_units: 100,
        tariff_electricity_per_unit: 0,
    });
    w.step().unwrap();
    let edge = w.state().logistics_routes.keys().next().cloned().unwrap();
    let pq = q(&w, 2);
    let atk_rw = pq.estimated_supply_runway_windows.unwrap();
    assert!(atk_rw > 0);
    assert_eq!(
        (
            pq.minimum_winning_intensity,
            pq.aggressor_score_estimate,
            pq.defender_score_estimate,
            pq.victory_margin_estimate,
            pq.projected_outcome.as_str(),
            pq.recommended_war_action.as_str(),
            pq.alternative_action.as_str(),
            pq.settlement_risk_code.as_str(),
        ),
        (
            None,
            i64::from(atk_rw),
            0,
            i64::from(atk_rw),
            "attacker_wins_control",
            "declare_war",
            "negotiate",
            "resource_and_reputation_change",
        )
    );
    assert!(
        !pq.why_this_war_is_worth_or_risky.contains("recruit")
            && !pq
                .why_this_war_is_worth_or_risky
                .contains("minimum winning intensity")
            && !pq.expected_narrative_or_module_reward.contains("Core ")
            && q(&w, 8).estimated_supply_runway_windows < pq.estimated_supply_runway_windows
    );
    // Exact runway tie (rw == drw > 0) must still project defender_holds_status_quo.
    w.set_ledger_material_balance(
        MaterialLedgerId::agent("d"),
        "hardware_part",
        i64::from(atk_rw) * 3,
    )
    .unwrap();
    let tq = q(&w, 2);
    assert_eq!(
        (
            tq.estimated_supply_runway_windows,
            tq.defender_estimated_supply_runway_windows,
            tq.victory_margin_estimate,
            tq.projected_outcome.as_str(),
            tq.recommended_war_action.as_str(),
            tq.alternative_action.as_str(),
            tq.settlement_risk_code.as_str(),
        ),
        (
            Some(atk_rw),
            Some(atk_rw),
            0,
            "defender_holds_status_quo",
            "stage_checkpoint_supply",
            "negotiate",
            "loss_resource_and_reputation",
        )
    );
    w.set_ledger_material_balance(MaterialLedgerId::agent("d"), "hardware_part", 0)
        .unwrap();
    let (now, m) = (
        w.state().time,
        serde_json::from_str(
            r#"{"route_loss_multiplier_bps":40000,"route_loss_surcharge_bps_per_km":300,"power_attenuation_bps":0,"ambient_wear_multiplier_bps":10000}"#,
        )
        .unwrap(),
    );
    w.register_spatial_crisis_v2(
        CrisisInstanceV2::new_checked(
            "c-edge",
            "debris_shear",
            4,
            SpatialCrisisAnchor::LogisticsEdge(edge),
            now,
            2,
            now + 2,
            now + 6,
            m,
            now,
        )
        .unwrap(),
    )
    .unwrap();
    let fq = q(&w, 2);
    assert_eq!(fq.route_loss_sensitivity_bps, pq.route_loss_sensitivity_bps);
    w.step().unwrap();
    w.step().unwrap();
    let aq = q(&w, 2);
    assert!(
        aq.route_loss_sensitivity_bps > fq.route_loss_sensitivity_bps
            && aq.estimated_supply_runway_windows < fq.estimated_supply_runway_windows
            && aq.state_fingerprint != fq.state_fingerprint
    );

    // Regression (PRRT_kwDORHhWec7GrflL): 17 electricity at intensity 1 consumes 16 for mobilization,
    // leaving 1 electricity (0 supply windows), so the quote must NOT double-spend mobilization electricity!
    let mut uw = World::new();
    register_agents(&mut uw, &["a", "b", "c", "d", "e"]);
    form_war_alliances(&mut uw);
    uw.set_agent_resource_balance("a", ResourceKind::Electricity, 17)
        .unwrap();
    uw.set_agent_resource_balance("a", ResourceKind::Data, 120)
        .unwrap();
    uw.set_versioned_conflict_settlement_profile(Prof::CheckpointLogisticsV1)
        .unwrap();
    let uq = uw
        .war_declaration_quote("a", "alliance.red", "alliance.blue", 1)
        .unwrap();
    assert_eq!(
        (
            uq.mobilization_affordable,
            uq.mobilization_electricity_after,
            uq.estimated_supply_runway_windows,
            uq.settlement_path.as_str(),
            uq.likely_winner_before_action.as_str(),
            uq.recommended_war_action.as_str(),
        ),
        (
            true,
            1,
            Some(0),
            "checkpoint_logistics_v1",
            "alliance.blue",
            "stage_checkpoint_supply",
        )
    );
    uw.submit_action(Action::DeclareWar {
        initiator_agent_id: "a".into(),
        war_id: "war.quoted.direct".into(),
        aggressor_alliance_id: "alliance.red".into(),
        defender_alliance_id: "alliance.blue".into(),
        objective: "site-cp-direct".into(),
        intensity: 1,
    });
    while uw
        .state()
        .wars
        .get("war.quoted.direct")
        .is_none_or(|x| x.active)
    {
        uw.step().unwrap();
    }
    assert_eq!(
        uw.state().wars["war.quoted.direct"]
            .winner_alliance_id
            .as_deref(),
        Some("alliance.blue")
    );
}
