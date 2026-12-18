use super::*;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_quote::{
    BUILTIN_FACTORY_KIND_IDS, DEFAULT_SITE_MINER_MK1, DEFAULT_SITE_RADIATION_POWER_MK1,
    DEFAULT_SITE_THERMAL_POWER_MK1, FACTORY_KIND_MINER_MK1, FACTORY_KIND_RADIATION_POWER_MK1,
    FACTORY_KIND_THERMAL_POWER_MK1, PowerGenerationSettlementBoundary, builtin_factory_spec,
    progression_factory_spec,
};

const OWNER: &str = "starter-agent-0";
const OTHER_AGENT: &str = "observer-agent-1";
const STARTER_LOC: &str = "loc-starter";
const M1_STORAGE_POWER_MODULE_ID: &str = "m1.power.storage";

fn configure_starter_and_progression_world() -> WorldState {
    let mut state = WorldState {
        time: 10,
        ..WorldState::default()
    };
    for agent_id in [OWNER, OTHER_AGENT] {
        state.agents.insert(
            agent_id.to_string(),
            AgentCell::new(AgentState::new(agent_id, GeoPos::new(0, 0, 0)), 1),
        );
    }
    // Populate M1 storage module state bytes and world electricity treasury to verify
    // strict 3-domain energy isolation across periodic power settlements.
    state
        .module_states
        .insert(M1_STORAGE_POWER_MODULE_ID.to_string(), vec![1, 2, 3, 4]);
    state.resources.insert(ResourceKind::Electricity, 0);

    state.location_anchors.insert(
        STARTER_LOC.to_string(),
        LocationAnchorV1 {
            location_id: STARTER_LOC.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    state.agent_location_authorities.insert(
        OWNER.to_string(),
        AgentLocationAuthorityV1 {
            agent_id: OWNER.to_string(),
            location_id: STARTER_LOC.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    for site_id in [
        "site-smelter",
        "site-assembler",
        DEFAULT_SITE_MINER_MK1,
        DEFAULT_SITE_RADIATION_POWER_MK1,
        DEFAULT_SITE_THERMAL_POWER_MK1,
    ] {
        state.factory_site_authorities.insert(
            site_id.to_string(),
            FactorySiteAuthorityV1 {
                site_id: site_id.to_string(),
                location_id: STARTER_LOC.to_string(),
                owner_agent_id: OWNER.to_string(),
                authorized_agent_ids: Vec::new(),
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
    }

    for &kind in BUILTIN_FACTORY_KIND_IDS {
        let spec = builtin_factory_spec(kind, kind).unwrap();
        state.factory_profiles.insert(
            kind.to_string(),
            FactoryProfileV1 {
                factory_id: spec.factory_id,
                tier: spec.tier,
                recipe_slots: spec.recipe_slots,
                tags: spec.tags,
            },
        );
        state.factory_construction_power_profiles.insert(
            kind.to_string(),
            FactoryConstructionPowerProfileV1 {
                factory_id: kind.to_string(),
                factory_kind: kind.to_string(),
                source_module_id: None,
                mode: FactoryConstructionPowerMode::StartOnlySink,
                electricity_amount: 10,
                active: true,
                authority_revision: 1,
            },
        );
    }
    for profile in default_progression_factory_profiles() {
        state
            .factory_profiles
            .insert(profile.factory_id.clone(), profile);
    }
    for power in default_progression_construction_power_profiles() {
        state
            .factory_construction_power_profiles
            .insert(power.factory_id.clone(), power);
    }
    for mat in default_progression_vein_material_profiles() {
        state.material_profiles.insert(mat.kind.clone(), mat);
    }
    for rec in default_progression_mining_recipe_profiles() {
        state.recipe_profiles.insert(rec.recipe_id.clone(), rec);
    }
    state.recipe_profiles.insert(
        STARTER_SMELTER_RECIPE_ID.to_string(),
        RecipeProfileV1 {
            substitution_rules: Vec::new(),
            recipe_id: STARTER_SMELTER_RECIPE_ID.to_string(),
            bottleneck_tags: vec!["iron_ore".to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: vec!["smelter".to_string()],
        },
    );
    state
}

fn mark_first_starter_product_settled(state: &mut WorldState) {
    state.industry_progress.starter_industrial_milestone = Some(StarterIndustrialMilestoneV1 {
        settlement_summary: None,
        committed_recipe_origin: None,
        profile_id: STARTER_INDUSTRIAL_PROFILE_ID.to_string(),
        profile_revision: STARTER_INDUSTRIAL_PROFILE_REVISION,
        factory_id: STARTER_SMELTER_FACTORY_ID.to_string(),
        recipe_id: STARTER_SMELTER_RECIPE_ID.to_string(),
        output_ledger: MaterialLedgerId::site("site-smelter"),
        settlement_job_id: 2,
        settled_at: 3,
    });
}

fn install_factory(
    state: &mut WorldState,
    factory_kind: &str,
    factory_id: &str,
    site_id: &str,
    built_at: WorldTime,
) {
    let spec = progression_factory_spec(factory_kind, factory_id).expect("progression spec");
    state.factories.insert(
        factory_id.to_string(),
        FactoryState {
            factory_id: factory_id.to_string(),
            site_id: site_id.to_string(),
            builder_agent_id: OWNER.to_string(),
            spec,
            input_ledger: MaterialLedgerId::site(site_id),
            output_ledger: MaterialLedgerId::site(site_id),
            durability_ppm: 1_000_000,
            production: FactoryProductionState::default(),
            site_authority_revision: Some(1),
            site_location_id: Some(STARTER_LOC.to_string()),
            location_anchor_revision: Some(1),
            construction_power_profile_key: Some(factory_id.to_string()),
            construction_power_profile_revision: Some(1),
            built_at,
        },
    );
}

#[test]
fn progression_facilities_are_gated_until_first_product_without_blocking_starter_smelter() {
    let mut state = configure_starter_and_progression_world();

    // First-product 0-10 min path remains completely unblocked.
    assert_eq!(
        state.progression_factory_build_blocker(STARTER_SMELTER_FACTORY_ID),
        None
    );
    for &kind in PROGRESSION_FACTORY_KIND_IDS {
        let blocker = state
            .progression_factory_build_blocker(kind)
            .expect("progression facility must be gated before first product");
        assert!(
            blocker.contains("post-first-product progression facility"),
            "unexpected blocker: {blocker}"
        );
    }

    let before_unlock = state.owner_energy_loop_projection(OWNER);
    assert!(!before_unlock.first_product_settled);
    assert!(before_unlock.candidates.iter().all(|c| !c.unlocked));

    // Settle the first starter iron_ingot product and move 6 iron_ingot to owner ledger.
    mark_first_starter_product_settled(&mut state);
    state.material_ledgers.insert(
        MaterialLedgerId::agent(OWNER),
        BTreeMap::from([("iron_ingot".to_string(), 6)]),
    );

    // Even if Assembler's construction power profile is deactivated later, settled first-product
    // evidence MUST keep mining & power generation unlocked.
    state
        .factory_construction_power_profiles
        .get_mut(STARTER_ASSEMBLER_FACTORY_ID)
        .unwrap()
        .active = false;

    for &kind in PROGRESSION_FACTORY_KIND_IDS {
        assert_eq!(state.progression_factory_build_blocker(kind), None);
    }

    let after_unlock = state.owner_energy_loop_projection(OWNER);
    assert!(after_unlock.first_product_settled);
    assert!(after_unlock.candidates.iter().all(|c| c.unlocked));
    // Even with 0 owner Electricity remaining, Radiation Power Plant MK1 is buildable from 6 iron_ingot!
    let radiation_candidate = after_unlock
        .candidates
        .iter()
        .find(|c| c.factory_kind == FACTORY_KIND_RADIATION_POWER_MK1)
        .unwrap();
    assert_eq!(radiation_candidate.construction_electricity_cost, 0);
    assert_eq!(radiation_candidate.blocker, None);

    // Non-owner / unauthorized agent without site grant and location authority reports authority blocker.
    state.material_ledgers.insert(
        MaterialLedgerId::agent(OTHER_AGENT),
        BTreeMap::from([("iron_ingot".to_string(), 20)]),
    );
    let unauthorized_projection = state.owner_energy_loop_projection(OTHER_AGENT);
    let unauthorized_rad = unauthorized_projection
        .candidates
        .iter()
        .find(|c| c.factory_kind == FACTORY_KIND_RADIATION_POWER_MK1)
        .unwrap();
    assert!(
        unauthorized_rad
            .blocker
            .as_deref()
            .is_some_and(|b| b.contains("not authorized for site")),
        "expected site authorization blocker, got {:?}",
        unauthorized_rad.blocker
    );

    // Grant site access to OTHER_AGENT without agent_location_authority -> still blocked by location authority!
    state
        .factory_site_authorities
        .get_mut(DEFAULT_SITE_RADIATION_POWER_MK1)
        .unwrap()
        .authorized_agent_ids
        .push(OTHER_AGENT.to_string());
    let missing_loc_projection = state.owner_energy_loop_projection(OTHER_AGENT);
    let missing_loc_rad = missing_loc_projection
        .candidates
        .iter()
        .find(|c| c.factory_kind == FACTORY_KIND_RADIATION_POWER_MK1)
        .unwrap();
    assert!(
        missing_loc_rad
            .blocker
            .as_deref()
            .is_some_and(|b| b.contains("builder location authority")),
        "expected builder location authority blocker, got {:?}",
        missing_loc_rad.blocker
    );
}

#[test]
fn isolated_non_starter_worlds_do_not_block_standalone_miner_or_power_tests() {
    let mut state = WorldState::default();
    for profile in default_progression_factory_profiles() {
        state
            .factory_profiles
            .insert(profile.factory_id.clone(), profile);
    }
    assert!(!state.has_starter_industrial_chain_configured());
    assert_eq!(
        state.progression_factory_build_blocker(FACTORY_KIND_MINER_MK1),
        None
    );
    assert_eq!(
        state.progression_factory_build_blocker(FACTORY_KIND_RADIATION_POWER_MK1),
        None
    );
}

#[test]
fn periodic_settlement_enforces_three_domain_isolation_fuel_stalls_overflow_and_replay_safety() {
    let mut state = configure_starter_and_progression_world();
    mark_first_starter_product_settled(&mut state);
    install_factory(
        &mut state,
        FACTORY_KIND_RADIATION_POWER_MK1,
        FACTORY_KIND_RADIATION_POWER_MK1,
        DEFAULT_SITE_RADIATION_POWER_MK1,
        5,
    );
    install_factory(
        &mut state,
        FACTORY_KIND_THERMAL_POWER_MK1,
        FACTORY_KIND_THERMAL_POWER_MK1,
        DEFAULT_SITE_THERMAL_POWER_MK1,
        5,
    );
    install_factory(
        &mut state,
        FACTORY_KIND_MINER_MK1,
        FACTORY_KIND_MINER_MK1,
        DEFAULT_SITE_MINER_MK1,
        6,
    );

    // Seed 1 unit of carbon_fuel on site-power-thermal.
    state.material_ledgers.insert(
        MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1),
        BTreeMap::from([("carbon_fuel".to_string(), 1)]),
    );

    let m1_storage_before = state.module_states.get(M1_STORAGE_POWER_MODULE_ID).cloned();
    let world_electricity_before = state.resources.get(&ResourceKind::Electricity).copied();
    let other_agent_electricity_before = state.agents[OTHER_AGENT]
        .state
        .resources
        .get(ResourceKind::Electricity);

    // Tick 1: Radiation credits +12 (no fuel), Thermal consumes 1 carbon_fuel and credits +24 => +36.
    let rad_tick1 = state
        .apply_power_plant_periodic_settlement_for_test(
            FACTORY_KIND_RADIATION_POWER_MK1,
            1_000_000,
            999_000,
            POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON,
        )
        .unwrap();
    assert_eq!(
        rad_tick1,
        PowerPlantTickSettlementOutcome::Credited(PowerPlantTickCreditV1 {
            factory_id: FACTORY_KIND_RADIATION_POWER_MK1.to_string(),
            owner_agent_id: OWNER.to_string(),
            electricity_before: 0,
            electricity_credited: 12,
            electricity_after: 12,
            fuel_debit: None,
        })
    );

    let thermal_tick1 = state
        .apply_power_plant_periodic_settlement_for_test(
            FACTORY_KIND_THERMAL_POWER_MK1,
            1_000_000,
            999_000,
            POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON,
        )
        .unwrap();
    assert_eq!(
        thermal_tick1,
        PowerPlantTickSettlementOutcome::Credited(PowerPlantTickCreditV1 {
            factory_id: FACTORY_KIND_THERMAL_POWER_MK1.to_string(),
            owner_agent_id: OWNER.to_string(),
            electricity_before: 12,
            electricity_credited: 24,
            electricity_after: 36,
            fuel_debit: Some(PowerPlantFuelDebitV1 {
                ledger: MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1),
                material_kind: "carbon_fuel".to_string(),
                amount: 1,
                balance_before: 1,
                balance_after: 0,
            }),
        })
    );

    // Verify 3-domain energy isolation: ONLY owner Electricity changed!
    assert_eq!(
        state.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        36
    );
    assert_eq!(
        state.module_states.get(M1_STORAGE_POWER_MODULE_ID).cloned(),
        m1_storage_before
    );
    assert_eq!(
        state.resources.get(&ResourceKind::Electricity).copied(),
        world_electricity_before
    );
    assert_eq!(
        state.agents[OTHER_AGENT]
            .state
            .resources
            .get(ResourceKind::Electricity),
        other_agent_electricity_before
    );
    assert_eq!(
        ledger_balance_for_state(
            &state,
            &MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1),
            "carbon_fuel"
        ),
        0
    );

    // Snapshot round-trip + duplicate replay of the same `1_000_000 -> 999_000` event MUST NOT double-credit!
    let snapshot_json = serde_json::to_vec(&state).expect("serialize world state");
    let mut restored: WorldState =
        serde_json::from_slice(&snapshot_json).expect("deserialize world state");
    let duplicate_replay = restored
        .apply_power_plant_periodic_settlement_for_test(
            FACTORY_KIND_RADIATION_POWER_MK1,
            1_000_000,
            999_000,
            POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON,
        )
        .unwrap();
    assert_eq!(
        duplicate_replay,
        PowerPlantTickSettlementOutcome::SkippedReplayOrNonDecrement
    );
    assert_eq!(
        restored.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        36
    );

    // Tick 2: Thermal power plant is now out of carbon_fuel -> deterministically stalls (0 credit, no negative inventory).
    let thermal_stalled = restored
        .apply_power_plant_periodic_settlement_for_test(
            FACTORY_KIND_THERMAL_POWER_MK1,
            999_000,
            998_000,
            POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON,
        )
        .unwrap();
    assert_eq!(
        thermal_stalled,
        PowerPlantTickSettlementOutcome::StalledInsufficientFuel {
            material_kind: "carbon_fuel".to_string(),
            required: 1,
            available: 0,
        }
    );
    assert_eq!(
        restored.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        36
    );

    // Read projection reflects 1 active power plant (+12/tick), 1 stalled thermal plant, 1 active miner => positive net self-sustaining!
    let projection = restored.owner_energy_loop_projection(OWNER);
    assert_eq!(projection.active_power_plant_count, 1);
    assert_eq!(projection.stalled_power_plant_count, 1);
    assert_eq!(projection.active_miner_count, 1);
    assert_eq!(projection.gross_generation_per_tick, 12);
    assert_eq!(projection.net_electricity_per_tick, 12);
    assert!(projection.positive_net_self_sustaining);
    assert_eq!(
        projection.domain_separation.settlement_boundary,
        PowerGenerationSettlementBoundary::PeriodicDepreciationTick
    );
    assert!(projection.domain_separation.owner_electricity_authoritative);
    assert!(projection.domain_separation.simulator_idle_battery_isolated);
    assert!(
        projection
            .domain_separation
            .retired_location_electricity_pool_disabled
    );

    // Non-settlement boundary reason & i64::MAX overflow protection.
    assert_eq!(
        restored.plan_power_plant_periodic_settlement(
            FACTORY_KIND_RADIATION_POWER_MK1,
            999_000,
            998_000,
            "manual_adjustment",
        ),
        PowerPlantTickSettlementOutcome::SkippedNonSettlementBoundary
    );
    restored
        .agents
        .get_mut(OWNER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, i64::MAX - 5)
        .unwrap();
    assert_eq!(
        restored.plan_power_plant_periodic_settlement(
            FACTORY_KIND_RADIATION_POWER_MK1,
            999_000,
            998_000,
            POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON,
        ),
        PowerPlantTickSettlementOutcome::StalledElectricityOverflow {
            owner_agent_id: OWNER.to_string(),
            electricity_before: i64::MAX - 5,
            attempted_credit: 12,
        }
    );
}

#[test]
fn apply_domain_event_factory_durability_changed_commits_power_plant_credit_and_fuel_debit_once() {
    let mut state = configure_starter_and_progression_world();
    mark_first_starter_product_settled(&mut state);
    install_factory(
        &mut state,
        FACTORY_KIND_RADIATION_POWER_MK1,
        FACTORY_KIND_RADIATION_POWER_MK1,
        DEFAULT_SITE_RADIATION_POWER_MK1,
        5,
    );
    install_factory(
        &mut state,
        FACTORY_KIND_THERMAL_POWER_MK1,
        FACTORY_KIND_THERMAL_POWER_MK1,
        DEFAULT_SITE_THERMAL_POWER_MK1,
        5,
    );
    state.material_ledgers.insert(
        MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1),
        BTreeMap::from([("carbon_fuel".to_string(), 1)]),
    );

    let rad_event = DomainEvent::FactoryDurabilityChanged {
        factory_id: FACTORY_KIND_RADIATION_POWER_MK1.to_string(),
        previous_durability_ppm: 1_000_000,
        durability_ppm: 999_000,
        reason: POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON.to_string(),
    };
    state.apply_domain_event(&rad_event, 6).unwrap();
    assert_eq!(
        state.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        12
    );

    // Duplicate replay of the same durability decrement must not double-credit.
    state.apply_domain_event(&rad_event, 6).unwrap();
    assert_eq!(
        state.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        12
    );

    let thermal_event = DomainEvent::FactoryDurabilityChanged {
        factory_id: FACTORY_KIND_THERMAL_POWER_MK1.to_string(),
        previous_durability_ppm: 1_000_000,
        durability_ppm: 999_000,
        reason: POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON.to_string(),
    };
    state.apply_domain_event(&thermal_event, 6).unwrap();
    assert_eq!(
        state.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        36
    );
    assert_eq!(
        state
            .material_ledgers
            .get(&MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1))
            .and_then(|b| b.get("carbon_fuel"))
            .copied()
            .unwrap_or(0),
        0
    );

    // Fuel-starved next tick decrements durability without crediting or underflowing fuel.
    let starved_event = DomainEvent::FactoryDurabilityChanged {
        factory_id: FACTORY_KIND_THERMAL_POWER_MK1.to_string(),
        previous_durability_ppm: 999_000,
        durability_ppm: 998_000,
        reason: POWER_PLANT_DEPRECIATION_SETTLEMENT_REASON.to_string(),
    };
    state.apply_domain_event(&starved_event, 7).unwrap();
    assert_eq!(
        state.agents[OWNER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        36
    );
    assert_eq!(
        state.factories[FACTORY_KIND_THERMAL_POWER_MK1].durability_ppm,
        998_000
    );
}
