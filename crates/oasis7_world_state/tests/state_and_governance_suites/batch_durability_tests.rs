use crate::*;
use oasis7_agent_api::world_action::GeoPos;
use oasis7_agent_api::world_quote::{
    BATCH_LADDER_ACTIVE_TAG, BatchPreset, FactoryDurabilityTier,
    encode_degraded_power_surcharge_tag, encode_throughput_quantum_tag,
};
use oasis7_agent_api::{
    FactoryModuleSpec, MaterialStack, RecipeProfileV1, world_action::ResourceKind,
};
use oasis7_world_state::state::industry_transition::batch_durability::*;
use std::collections::BTreeMap;

const BUILDER: &str = "starter-agent-0";
const SMELTER: &str = "factory.smelter.mk1";
const IRON_RECIPE: &str = "recipe.smelter.iron_ingot";

fn starter_world_state(durability_ppm: i64) -> WorldState {
    let mut state = WorldState::default();
    let mut agent = AgentCell::new(AgentState::new(BUILDER, GeoPos::new(0, 0, 0)), 1);
    agent
        .state
        .resources
        .set(ResourceKind::Electricity, 122)
        .unwrap();
    state.agents.insert(BUILDER.into(), agent);
    let ledger = MaterialLedgerId::site("site-smelter");
    state.factories.insert(
        SMELTER.into(),
        FactoryState {
            factory_id: SMELTER.into(),
            site_id: "site-smelter".into(),
            builder_agent_id: BUILDER.into(),
            spec: FactoryModuleSpec {
                factory_id: SMELTER.into(),
                display_name: "Smelter MK1".into(),
                tier: 1,
                tags: vec!["smelter".into()],
                build_cost: Vec::new(),
                build_time_ticks: 1,
                base_power_draw: 6,
                recipe_slots: 2,
                throughput_bps: 10_000,
                maintenance_per_tick: 1,
            },
            input_ledger: ledger.clone(),
            output_ledger: ledger.clone(),
            durability_ppm,
            production: FactoryProductionState::default(),
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_profile_key: None,
            construction_power_profile_revision: None,
            built_at: 1,
        },
    );
    state.material_ledgers.insert(
        ledger,
        BTreeMap::from([("iron_ore".into(), 64), ("carbon_fuel".into(), 24)]),
    );
    state
}

#[test]
fn starter_electricity_comparison_across_three_presets_differentiates_downstream_affordability() {
    // Initial 132 Electricity minus 10 Electricity to build Smelter MK1 leaves 122,
    // or starting from 108 Electricity after an exploration/transfer step:
    // Small (b=2 => 16E), Balanced (b=6 => 48E), FullLoad (b=12 => 96E).
    let state = starter_world_state(1_000_000);
    let electricity_before = 108_i64;

    let small =
        build_world_preset_builtin_recipe_plan(&state, SMELTER, IRON_RECIPE, BatchPreset::Small)
            .unwrap();
    assert_eq!(small.accepted_batches, 2);
    assert_eq!(small.duration_ticks, 1);
    assert_eq!(small.power_required, 16);
    let small_after = evaluate_world_downstream_affordability(
        &state,
        electricity_before.checked_sub(small.power_required),
    );
    assert!(small_after.can_afford_next_factory_build);
    assert!(small_after.can_afford_build_and_transfer);

    let balanced =
        build_world_preset_builtin_recipe_plan(&state, SMELTER, IRON_RECIPE, BatchPreset::Balanced)
            .unwrap();
    assert_eq!(balanced.accepted_batches, 6);
    assert_eq!(balanced.duration_ticks, 3);
    assert_eq!(balanced.power_required, 48);
    let balanced_after = evaluate_world_downstream_affordability(
        &state,
        electricity_before.checked_sub(balanced.power_required),
    );
    assert!(balanced_after.can_afford_next_factory_build);
    assert!(balanced_after.can_afford_build_and_transfer);

    let full_load =
        build_world_preset_builtin_recipe_plan(&state, SMELTER, IRON_RECIPE, BatchPreset::FullLoad)
            .unwrap();
    assert_eq!(full_load.accepted_batches, 12);
    assert_eq!(full_load.duration_ticks, 6);
    assert_eq!(full_load.power_required, 96);
    // 108 - 96 = 12: affords 10E build alone, but not 10E build + 4E follow-up transfer (14E)!
    let full_after = evaluate_world_downstream_affordability(
        &state,
        electricity_before.checked_sub(full_load.power_required),
    );
    assert!(full_after.can_afford_next_factory_build);
    assert!(!full_after.can_afford_build_and_transfer);
}

#[test]
fn world_durability_thresholds_and_profile_overrides_evaluate_deterministically() {
    let mut state = starter_world_state(500_000);
    let normal = evaluate_world_factory_durability_for_recipe(&state, SMELTER, IRON_RECIPE, 16)
        .expect("500k step");
    assert_eq!(normal.tier, FactoryDurabilityTier::Normal);
    assert_eq!(normal.effective_electricity_cost, 16);
    assert_eq!(normal.effective_concurrent_job_slots, 2);

    state.factories.get_mut(SMELTER).unwrap().durability_ppm = 499_999;
    let mild = evaluate_world_factory_durability_for_recipe(&state, SMELTER, IRON_RECIPE, 16)
        .expect("499_999 step");
    assert_eq!(mild.tier, FactoryDurabilityTier::MildDegradation);
    assert_eq!(mild.durability_power_surcharge, 4);
    assert_eq!(mild.effective_electricity_cost, 20);
    assert_eq!(mild.effective_concurrent_job_slots, 2);

    state.factories.get_mut(SMELTER).unwrap().durability_ppm = 199_999;
    let critical = evaluate_world_factory_durability_for_recipe(&state, SMELTER, IRON_RECIPE, 16)
        .expect("199_999 step");
    assert_eq!(critical.tier, FactoryDurabilityTier::CriticalWear);
    assert_eq!(critical.effective_electricity_cost, 20);
    assert_eq!(critical.effective_concurrent_job_slots, 1);

    state.factories.get_mut(SMELTER).unwrap().durability_ppm = 0;
    let exhausted = evaluate_world_factory_durability_for_recipe(&state, SMELTER, IRON_RECIPE, 16)
        .expect("0 step");
    assert_eq!(exhausted.tier, FactoryDurabilityTier::Exhausted);
    assert_eq!(exhausted.effective_concurrent_job_slots, 0);
    assert!(!exhausted.admission_allowed);

    // Activate profile pacing & custom surcharge on world state.
    state.factories.get_mut(SMELTER).unwrap().durability_ppm = 450_000;
    state.recipe_profiles.insert(
        IRON_RECIPE.into(),
        RecipeProfileV1 {
            recipe_id: IRON_RECIPE.into(),
            substitution_rules: Vec::new(),
            bottleneck_tags: vec![
                encode_throughput_quantum_tag(3).unwrap(),
                encode_degraded_power_surcharge_tag(1_000),
            ],
            stage_gate: "bootstrap".into(),
            preferred_factory_tags: vec!["smelter".into()],
        },
    );
    let custom_plan =
        build_world_paced_builtin_recipe_plan(&state, SMELTER, IRON_RECIPE, 7).expect("paced plan");
    // ceil(7 / 3) = 3 ticks; base power = 56, +10% => ceil(56 * 1.1) = 62.
    assert_eq!(custom_plan.duration_ticks, 3);
    assert_eq!(custom_plan.power_required, 62);
}

#[test]
fn historical_in_flight_recipe_job_keeps_frozen_duration_and_power_after_pacing_upgrade() {
    let mut state = starter_world_state(1_000_000);
    let legacy_started = DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        job_id: 91,
        requester_agent_id: BUILDER.into(),
        factory_id: SMELTER.into(),
        recipe_id: IRON_RECIPE.into(),
        accepted_batches: 12,
        consume: vec![
            MaterialStack::new("iron_ore", 48),
            MaterialStack::new("carbon_fuel", 12),
        ],
        produce: vec![MaterialStack::new("iron_ingot", 36)],
        byproducts: vec![MaterialStack::new("slag", 12)],
        power_required: 96,
        power_owner_agent_id: Some(BUILDER.into()),
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::site("site-smelter"),
        output_ledger: MaterialLedgerId::site("site-smelter"),
        bottleneck_tags: Vec::new(),
        market_quotes: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 11,
    };
    state.apply_domain_event(&legacy_started, 10).unwrap();

    // Snapshot round-trip + rule upgrade to batch ladder + degraded durability before completion.
    let encoded = serde_json::to_vec(&state).unwrap();
    let mut restored: WorldState = serde_json::from_slice(&encoded).unwrap();
    restored.recipe_profiles.insert(
        IRON_RECIPE.into(),
        RecipeProfileV1 {
            recipe_id: IRON_RECIPE.into(),
            substitution_rules: Vec::new(),
            bottleneck_tags: vec![BATCH_LADDER_ACTIVE_TAG.into()],
            stage_gate: "bootstrap".into(),
            preferred_factory_tags: vec!["smelter".into()],
        },
    );
    restored.factories.get_mut(SMELTER).unwrap().durability_ppm = 0;

    // Newly built plans at tick 11 now use D = ceil(12 / 2) = 6 ticks,
    // while the historical job 91 still settles cleanly at its frozen ready_at == 11!
    let next_plan =
        build_world_paced_builtin_recipe_plan(&restored, SMELTER, IRON_RECIPE, 12).unwrap();
    assert_eq!(next_plan.duration_ticks, 6);
    assert_eq!(restored.pending_recipe_jobs[&91].duration_ticks, 1);
    assert_eq!(restored.pending_recipe_jobs[&91].power_required, 96);
    assert_eq!(restored.pending_recipe_jobs[&91].ready_at, 11);

    let completed = DomainEvent::RecipeCompleted {
        committed_recipe_origin: None,
        job_id: 91,
        requester_agent_id: BUILDER.into(),
        factory_id: SMELTER.into(),
        recipe_id: IRON_RECIPE.into(),
        accepted_batches: 12,
        produce: vec![MaterialStack::new("iron_ingot", 36)],
        byproducts: vec![MaterialStack::new("slag", 12)],
        output_ledger: MaterialLedgerId::site("site-smelter"),
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    restored.apply_domain_event(&completed, 11).unwrap();
    assert!(restored.settled_recipe_job_ids.contains(&91));
    assert_eq!(
        restored.material_ledgers[&MaterialLedgerId::site("site-smelter")]["iron_ingot"],
        36
    );
}
