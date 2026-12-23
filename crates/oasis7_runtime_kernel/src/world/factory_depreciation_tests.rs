use super::*;
use oasis7_agent_api::FactoryModuleSpec;

fn factory(
    built_at: WorldTime,
    durability_ppm: i64,
    maintenance_per_tick: i64,
    recipe_slots: u16,
) -> FactoryState {
    FactoryState {
        factory_id: "factory.test".to_owned(),
        site_id: "site.test".to_owned(),
        builder_agent_id: "builder.test".to_owned(),
        spec: FactoryModuleSpec {
            factory_id: "factory.test".to_owned(),
            display_name: "Test Factory".to_owned(),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots,
            throughput_bps: 10_000,
            maintenance_per_tick,
        },
        input_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        durability_ppm,
        production: crate::FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at,
    }
}

#[test]
fn single_factory_formula_preserves_idle_and_loaded_decay() {
    let factory = factory(4, 1_000_000, 3, 2);
    assert_eq!(
        for_factory(&factory, 5, || 0),
        Some(FactoryDepreciation {
            factory_id: "factory.test",
            previous_durability_ppm: 1_000_000,
            durability_ppm: 997_000,
            reason: "depreciation_tick",
        })
    );
    assert_eq!(
        for_factory(&factory, 5, || 1).map(|change| change.durability_ppm),
        Some(995_500)
    );
    assert_eq!(
        for_factory(&factory, 5, || i64::MAX).map(|change| change.durability_ppm),
        Some(994_000)
    );
}

#[test]
fn single_factory_filters_and_clamps_match_the_original_event_contract() {
    let same_tick = factory(5, 1_000_000, 3, 2);
    let mut looked_up_jobs = false;
    assert_eq!(
        for_factory(&same_tick, 5, || {
            looked_up_jobs = true;
            0
        }),
        None
    );
    assert!(
        !looked_up_jobs,
        "same-tick factories skip active-job lookup"
    );
    assert_eq!(for_factory(&factory(4, 0, 3, 2), 5, || 0), None);
    assert_eq!(for_factory(&factory(4, 1_000_000, 0, 2), 5, || 0), None);
    assert_eq!(for_factory(&factory(4, 1_000_000, -3, 2), 5, || 0), None);
    assert_eq!(
        for_factory(&factory(4, 1, 3, 2), 5, || 0).map(|change| change.durability_ppm),
        Some(0)
    );

    let out_of_range = factory(4, 1_100_000, 1, 0);
    assert_eq!(
        for_factory(&out_of_range, 5, || -10),
        Some(FactoryDepreciation {
            factory_id: "factory.test",
            previous_durability_ppm: 1_000_000,
            durability_ppm: 999_000,
            reason: "depreciation_tick",
        })
    );
}
