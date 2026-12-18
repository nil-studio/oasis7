use super::*;

#[test]
fn thermal_power_plant_and_miner_recipes_isolate_idle_battery_debit_deposits_and_replay() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 4;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.radiation_power_plant_output_per_tick = 12;
    config.economy.recipe_electricity_cost_per_batch = 6;
    let mut kernel = WorldKernel::with_config(config);

    // Shadow location with 0 radiation proves thermal power plant relies on carbon_fuel, not radiation.
    let profile = LocationProfile {
        radiation_emission_per_tick: 0,
        ..LocationProfile::default()
    };
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-shadow".to_string(),
        name: "shadow".to_string(),
        pos: pos(0, 0),
        profile,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-shadow".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-1".to_string(),
    };
    let site_owner = ResourceOwner::Location {
        location_id: "loc-shadow".to_string(),
    };
    assert!(kernel.seed_location_deposit("loc-shadow", "fragment_carbon_vein", 3));
    assert!(kernel.seed_location_deposit("loc-shadow", "fragment_iron_vein", 8));
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 11);

    let idle_battery_before = kernel.model().agents["agent-1"].power.level;
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-shadow".to_string(),
        factory_id: "factory.power.thermal.mk1".to_string(),
        factory_kind: "factory.power.thermal.mk1".to_string(),
    });
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-shadow".to_string(),
        factory_id: "factory.miner.mk1".to_string(),
        factory_kind: "factory.miner.mk1".to_string(),
    });
    kernel.step_until_empty();
    assert_eq!(
        kernel.model().agents["agent-1"]
            .resources
            .get(ResourceKind::Electricity),
        3
    );
    let mid_snapshot = kernel.kernel_snapshot();

    // Initially fuel-starved thermal power plant stalls cleanly with 0 output and 0 events.
    assert!(kernel.process_power_generation_tick().is_empty());
    assert_eq!(
        kernel.model().power_plants["factory.power.thermal.mk1"].current_output,
        0
    );

    // Extract carbon_fuel via Miner MK1 using mixed-case whitespace-padded recipe_id to verify replay normalization.
    kernel.submit_action(Action::ScheduleRecipe {
        owner: owner.clone(),
        factory_id: "factory.miner.mk1".to_string(),
        recipe_id: "  Recipe.Miner.Extract_Carbon_Fuel  ".to_string(),
        batches: 1,
    });
    let fuel_event = kernel.step().expect("extract carbon_fuel");
    assert!(matches!(
        fuel_event.kind,
        WorldEventKind::RecipeScheduled { .. }
    ));
    assert_eq!(
        kernel.owner_material_balance(&site_owner, "fragment_carbon_vein"),
        0
    );
    assert_eq!(kernel.owner_material_balance(&owner, "carbon_fuel"), 6);

    // Run all 6 fueled ticks (6 * 24 = 144 Electricity, carbon_fuel 6 -> 0), taking a pre-exhaustion snapshot.
    for _ in 0..5 {
        assert_eq!(kernel.process_power_generation_tick().len(), 1);
    }
    let pre_exhaustion_snapshot = kernel.kernel_snapshot();
    assert_eq!(kernel.process_power_generation_tick().len(), 1);
    assert_eq!(kernel.owner_material_balance(&owner, "carbon_fuel"), 0);
    assert_eq!(
        kernel.model().power_plants["factory.power.thermal.mk1"].current_output,
        24
    );

    // Next tick exhausts fuel and journals the transition back to current_output == 0 once.
    assert_eq!(kernel.process_power_generation_tick().len(), 1);
    assert_eq!(
        kernel.model().power_plants["factory.power.thermal.mk1"].current_output,
        0
    );
    assert!(kernel.process_power_generation_tick().is_empty());

    // Depleted fragment_carbon_vein site must reject further carbon mining without deducting Electricity!
    let elec_before_depleted = kernel.model().agents["agent-1"]
        .resources
        .get(ResourceKind::Electricity);
    kernel.submit_action(Action::ScheduleRecipe {
        owner: owner.clone(),
        factory_id: "factory.miner.mk1".to_string(),
        recipe_id: "recipe.miner.extract_carbon_fuel".to_string(),
        batches: 1,
    });
    let depleted_reject = kernel.step().expect("reject depleted carbon vein");
    assert!(matches!(
        depleted_reject.kind,
        WorldEventKind::ActionRejected {
            reason: RejectReason::RuleDenied { .. }
        }
    ));
    assert_eq!(
        kernel.model().agents["agent-1"]
            .resources
            .get(ResourceKind::Electricity),
        elec_before_depleted
    );
    assert_eq!(
        kernel.model().agents["agent-1"].power.level,
        idle_battery_before
    );
    assert_eq!(
        kernel.model().locations["loc-shadow"]
            .resources
            .get(ResourceKind::Electricity),
        0
    );

    // Miner MK1 iron_ore extraction debits finite fragment_iron_vein (2 batches: -8 -> 0).
    kernel.submit_action(Action::ScheduleRecipe {
        owner: owner.clone(),
        factory_id: "factory.miner.mk1".to_string(),
        recipe_id: "recipe.miner.extract_iron_ore".to_string(),
        batches: 2,
    });
    let scheduled = kernel.step().expect("schedule miner extraction");
    assert!(matches!(
        scheduled.kind,
        WorldEventKind::RecipeScheduled { .. }
    ));
    assert_eq!(
        kernel.owner_material_balance(&site_owner, "fragment_iron_vein"),
        0
    );
    assert_eq!(
        kernel.model().agents["agent-1"]
            .resources
            .get(ResourceKind::Electricity),
        138
    );

    let journal = kernel.kernel_journal_snapshot();
    let replayed_mid = WorldKernel::replay_from_kernel_snapshot(mid_snapshot, journal.clone())
        .expect("replay simulator journal from mid snapshot");
    assert_eq!(replayed_mid.model(), kernel.model());

    let replayed_exhaustion =
        WorldKernel::replay_from_kernel_snapshot(pre_exhaustion_snapshot, journal)
            .expect("replay simulator journal across fuel exhaustion zero-output transition");
    assert_eq!(replayed_exhaustion.model(), kernel.model());
}

#[test]
fn power_plant_electricity_overflow_journals_zero_output_and_replays_deterministically() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.radiation_power_plant_output_per_tick = 12;
    let mut kernel = WorldKernel::with_config(config);

    let profile = LocationProfile {
        radiation_emission_per_tick: 100,
        ..LocationProfile::default()
    };
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-rad".to_string(),
        name: "rad".to_string(),
        pos: pos(0, 0),
        profile,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-rad".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-1".to_string(),
    };
    seed_owner_resource(
        &mut kernel,
        owner.clone(),
        ResourceKind::Electricity,
        i64::MAX - 20,
    );
    kernel.submit_action(Action::BuildFactory {
        owner,
        location_id: "loc-rad".to_string(),
        factory_id: "factory.power.radiation.mk1".to_string(),
        factory_kind: "factory.power.radiation.mk1".to_string(),
    });
    kernel.step_until_empty();

    // First tick credits +12 (leaving 8 headroom below i64::MAX) and sets current_output = 12.
    assert_eq!(kernel.process_power_generation_tick().len(), 1);
    assert_eq!(
        kernel.model().power_plants["factory.power.radiation.mk1"].current_output,
        12
    );
    let snapshot_before_overflow = kernel.kernel_snapshot();

    // Second tick would overflow i64::MAX -> journals zero-output transition without crediting.
    assert_eq!(kernel.process_power_generation_tick().len(), 1);
    assert_eq!(
        kernel.model().power_plants["factory.power.radiation.mk1"].current_output,
        0
    );
    assert_eq!(
        kernel.model().agents["agent-1"]
            .resources
            .get(ResourceKind::Electricity),
        i64::MAX - 8
    );

    let replayed = WorldKernel::replay_from_kernel_snapshot(
        snapshot_before_overflow,
        kernel.kernel_journal_snapshot(),
    )
    .expect("replay across electricity overflow zero-output transition");
    assert_eq!(replayed.model(), kernel.model());
}
