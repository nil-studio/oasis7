use super::*;

#[test]
fn schedule_recipe_accepts_smelter_recipe_on_smelter_factory() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 0;
    config.economy.recipe_hardware_cost_per_batch = 0;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::BuildFactory {
        owner: ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    kernel.submit_action(Action::ScheduleRecipe {
        owner: ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        factory_id: "factory.smelter.alpha".to_string(),
        recipe_id: "recipe.smelter.iron_ingot".to_string(),
        batches: 1,
    });
    let event = kernel.step().expect("schedule smelter recipe");
    match event.kind {
        WorldEventKind::RecipeScheduled {
            recipe_id,
            finished_product_id,
            ..
        } => {
            assert_eq!(recipe_id, "recipe.smelter.iron_ingot");
            assert_eq!(finished_product_id, "iron_ingot");
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn schedule_recipe_accepts_scale_out_recipe_on_smelter_factory() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 6;
    config.economy.recipe_hardware_cost_per_batch = 2;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::BuildFactory {
        owner: ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        ResourceKind::Electricity,
        32,
    );
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        ResourceKind::Data,
        16,
    );

    kernel.submit_action(Action::ScheduleRecipe {
        owner: ResourceOwner::Agent {
            agent_id: "agent-smelter".to_string(),
        },
        factory_id: "factory.smelter.alpha".to_string(),
        recipe_id: "recipe.smelter.alloy_plate".to_string(),
        batches: 1,
    });
    let event = kernel.step().expect("schedule alloy plate recipe");
    match event.kind {
        WorldEventKind::RecipeScheduled {
            recipe_id,
            finished_product_id,
            ..
        } => {
            assert_eq!(recipe_id, "recipe.smelter.alloy_plate");
            assert_eq!(finished_product_id, "alloy_plate");
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

pub(super) fn set_agent_power(kernel: &mut WorldKernel, agent_id: &str, capacity: i64, level: i64) {
    let config = kernel.config().clone();
    let mut snapshot = kernel.kernel_snapshot();
    let agent = snapshot
        .model
        .agents
        .get_mut(agent_id)
        .expect("agent exists in snapshot");
    let mut power = AgentPowerStatus::new(capacity, level);
    power.update_state(&config.power);
    agent.power = power;
    let journal = kernel.kernel_journal_snapshot();
    *kernel = WorldKernel::from_kernel_snapshot(snapshot, journal)
        .expect("rebuild kernel from power-configured snapshot");
}

#[test]
fn schedule_recipe_quote_keeps_healthy_battery_runway_independent_from_electricity_ledger() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 6;
    config.economy.recipe_hardware_cost_per_batch = 2;
    config.economy.recipe_data_output_per_batch = 1;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 32);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 16);
    set_agent_power(&mut kernel, "agent-smelter", 100, 100);

    let journal_len_before_quote = kernel.journal().len();
    let resources_before_quote = kernel
        .model()
        .agents
        .get("agent-smelter")
        .expect("agent exists")
        .resources
        .clone();
    let quote = kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            2,
        )
        .expect("schedule quote");

    assert_eq!(kernel.journal().len(), journal_len_before_quote);
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-smelter")
            .expect("agent exists")
            .resources,
        resources_before_quote
    );
    assert_eq!(quote.factory_id, "factory.smelter.alpha");
    assert_eq!(quote.recipe_id, "recipe.smelter.alloy_plate");
    assert_eq!(quote.batches, 2);
    assert_eq!(quote.base_duration_ticks, 1);
    assert_eq!(quote.electricity_cost, 18);
    assert_eq!(quote.hardware_cost, 8);
    assert_eq!(quote.data_output, 4);
    assert_eq!(quote.finished_product_id, "alloy_plate");
    assert_eq!(quote.finished_product_units, 4);
    assert_eq!(quote.local_shortage_delay_ticks, 0);
    assert_eq!(quote.shortage_reason, "none");
    assert_eq!(quote.electricity_after, 14);
    assert_eq!(quote.runway_before_ticks, 100);
    assert_eq!(quote.runway_after_ticks, 100);
    assert_eq!(quote.downtime_threshold_ppm, 50_000);
    assert_eq!(quote.continue_production_risk, "low");
    assert_eq!(quote.maintenance_pressure_delta, "unchanged");
    assert_eq!(quote.recommended_pre_step, "schedule_now");
    assert_eq!(quote.recommended_maintenance_action, "continue_production");
}

#[test]
fn schedule_recipe_quote_keeps_critical_battery_risk_elevated_despite_healthy_ledger() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 6;
    config.economy.recipe_hardware_cost_per_batch = 2;
    config.economy.recipe_data_output_per_batch = 1;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 32);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 16);
    set_agent_power(&mut kernel, "agent-smelter", 100, 5);

    let quote = kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            2,
        )
        .expect("schedule quote");

    assert_eq!(quote.electricity_after, 14);
    assert_eq!(quote.runway_before_ticks, 5);
    assert_eq!(quote.runway_after_ticks, 5);
    assert_eq!(quote.continue_production_risk, "elevated");
    assert_eq!(
        quote.recommended_pre_step,
        "restore_power_before_scheduling"
    );
    assert_eq!(quote.recommended_maintenance_action, "restore_power");
}

#[test]
fn schedule_recipe_quote_keeps_critical_risk_with_unbounded_runway_when_idle_cost_is_zero() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 6;
    config.economy.recipe_hardware_cost_per_batch = 2;
    config.economy.recipe_data_output_per_batch = 1;
    config.power.idle_cost_per_tick = 0;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 32);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 16);
    set_agent_power(&mut kernel, "agent-smelter", 100, 5);

    let quote = kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            2,
        )
        .expect("schedule quote without dividing by zero");

    assert_eq!(quote.runway_before_ticks, i64::MAX);
    assert_eq!(quote.runway_after_ticks, i64::MAX);
    assert_eq!(quote.continue_production_risk, "elevated");
    assert_eq!(
        quote.recommended_pre_step,
        "restore_power_before_scheduling"
    );
    assert_eq!(quote.recommended_maintenance_action, "restore_power");
}

#[test]
fn schedule_recipe_quote_reports_zero_shutdown_runway_when_idle_cost_is_zero_without_mutation() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 6;
    config.economy.recipe_hardware_cost_per_batch = 2;
    config.economy.recipe_data_output_per_batch = 1;
    config.power.idle_cost_per_tick = 0;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 32);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 16);
    set_agent_power(&mut kernel, "agent-smelter", 100, 0);

    let journal_len_before_quote = kernel.journal().len();
    let agent_before_quote = kernel
        .model()
        .agents
        .get("agent-smelter")
        .expect("agent exists")
        .clone();
    let quote = kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            2,
        )
        .expect("shutdown schedule quote");

    assert_eq!(kernel.journal().len(), journal_len_before_quote);
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-smelter")
            .expect("agent exists"),
        &agent_before_quote
    );
    assert_eq!(quote.electricity_after, 14);
    assert_eq!(quote.runway_before_ticks, 0);
    assert_eq!(quote.runway_after_ticks, 0);
    assert_eq!(quote.continue_production_risk, "elevated");
    assert_eq!(
        quote.recommended_pre_step,
        "restore_power_before_scheduling"
    );
    assert_eq!(quote.recommended_maintenance_action, "restore_power");
}

#[test]
fn schedule_recipe_quote_rejects_output_overflow_like_execution() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 0;
    config.economy.recipe_hardware_cost_per_batch = 0;
    config.economy.recipe_data_output_per_batch = 1;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 8);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, i64::MAX - 1);

    let journal_len_before_quote = kernel.journal().len();
    let reason = kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            1,
        )
        .expect_err("output overflow should reject");

    assert_eq!(kernel.journal().len(), journal_len_before_quote);
    assert_eq!(reason, RejectReason::InvalidAmount { amount: 2 });
}

#[test]
fn schedule_recipe_output_overflow_rejection_is_atomic_without_a_success_sink() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 1;
    config.economy.recipe_hardware_cost_per_batch = 0;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 7);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, i64::MAX - 1);

    let resources_before_submit = kernel
        .model()
        .agents
        .get("agent-smelter")
        .expect("agent exists")
        .resources
        .clone();
    let journal_len_before_submit = kernel.journal().len();
    kernel.submit_action(Action::ScheduleRecipe {
        owner,
        factory_id: "factory.smelter.alpha".to_string(),
        recipe_id: "recipe.smelter.alloy_plate".to_string(),
        batches: 1,
    });

    let event = kernel.step().expect("overflowing schedule submission");
    assert!(matches!(
        event.kind,
        WorldEventKind::ActionRejected {
            reason: RejectReason::InvalidAmount { amount: 2 }
        }
    ));
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-smelter")
            .expect("agent exists")
            .resources,
        resources_before_submit,
        "a late output rejection must not debit either input resource"
    );
    assert_eq!(kernel.journal().len(), journal_len_before_submit + 1);
    assert!(matches!(
        kernel
            .journal()
            .last()
            .expect("rejection journal entry")
            .kind,
        WorldEventKind::ActionRejected { .. }
    ));
    assert!(
        !kernel.journal()[journal_len_before_submit..]
            .iter()
            .any(|event| matches!(event.kind, WorldEventKind::RecipeScheduled { .. })),
        "a rejected submission must not emit a success receipt/sink"
    );
}

#[test]
fn schedule_recipe_revalidates_after_a_competing_submission_without_a_second_success() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.recipe_electricity_cost_per_batch = 2;
    config.economy.recipe_hardware_cost_per_batch = 1;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-smelter".to_string(),
        name: "smelter-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-smelter".to_string(),
        location_id: "loc-smelter".to_string(),
    });
    kernel.step_until_empty();

    let owner = ResourceOwner::Agent {
        agent_id: "agent-smelter".to_string(),
    };
    kernel.submit_action(Action::BuildFactory {
        owner: owner.clone(),
        location_id: "loc-smelter".to_string(),
        factory_id: "factory.smelter.alpha".to_string(),
        factory_kind: "factory.smelter.mk1".to_string(),
    });
    kernel.step().expect("build smelter factory");
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Electricity, 5);
    seed_owner_resource(&mut kernel, owner.clone(), ResourceKind::Data, 2);
    kernel
        .quote_schedule_recipe(
            &owner,
            "factory.smelter.alpha",
            "recipe.smelter.alloy_plate",
            1,
        )
        .expect("quote is valid before competition");

    let action = || Action::ScheduleRecipe {
        owner: owner.clone(),
        factory_id: "factory.smelter.alpha".to_string(),
        recipe_id: "recipe.smelter.alloy_plate".to_string(),
        batches: 1,
    };
    kernel.submit_action(action());
    let competing_event = kernel.step().expect("competing submission");
    assert!(matches!(
        competing_event.kind,
        WorldEventKind::RecipeScheduled { .. }
    ));
    let resources_after_competition = kernel
        .model()
        .agents
        .get("agent-smelter")
        .expect("agent exists")
        .resources
        .clone();
    let journal_len_before_stale_submit = kernel.journal().len();

    kernel.submit_action(action());
    let stale_event = kernel.step().expect("stale quoted submission");
    assert!(matches!(
        stale_event.kind,
        WorldEventKind::ActionRejected {
            reason: RejectReason::InsufficientResource {
                kind: ResourceKind::Electricity,
                requested: 5,
                available: 0,
                ..
            }
        }
    ));
    assert_eq!(
        kernel
            .model()
            .agents
            .get("agent-smelter")
            .expect("agent exists")
            .resources,
        resources_after_competition,
        "the stale submission must not create a hidden debt after revalidation"
    );
    assert_eq!(kernel.journal().len(), journal_len_before_stale_submit + 1);
    assert!(matches!(
        kernel
            .journal()
            .last()
            .expect("rejection journal entry")
            .kind,
        WorldEventKind::ActionRejected { .. }
    ));
}
