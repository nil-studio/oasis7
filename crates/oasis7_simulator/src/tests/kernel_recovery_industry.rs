use super::*;

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn mine_compound_consumes_fragment_budget_and_awards_owner_compound() {
    let mut config = WorldConfig::default();
    config.economy.mine_electricity_cost_per_kg = 2;
    config.economy.mine_compound_max_per_action_g = 2_000;
    config.economy.mine_compound_max_per_location_g = 10_000;
    uniform_fragment_space_and_density(&mut config, 120, false);

    let mut init = WorldInitConfig::default();
    init.seed = 91;
    init.agents.count = 0;

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let fragment = kernel
        .model()
        .locations
        .values()
        .find(|loc| loc.id.starts_with("frag-"))
        .cloned()
        .expect("fragment exists");
    let location_id = fragment.id.clone();
    let before_remaining_total = fragment
        .fragment_budget
        .as_ref()
        .expect("fragment budget")
        .remaining_by_element_g
        .values()
        .copied()
        .sum::<i64>();

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-miner".to_string(),
        location_id: location_id.clone(),
    });
    kernel.step().expect("register miner");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        ResourceKind::Electricity,
        50,
    );

    kernel.submit_action(Action::MineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        location_id: location_id.clone(),
        compound_mass_g: 2_000,
    });
    let event = kernel.step().expect("mine compound");
    match event.kind {
        WorldEventKind::CompoundMined {
            owner,
            location_id: mined_location,
            compound_mass_g,
            electricity_cost,
            extracted_elements,
        } => {
            assert_eq!(
                owner,
                ResourceOwner::Agent {
                    agent_id: "agent-miner".to_string()
                }
            );
            assert_eq!(mined_location, location_id);
            assert_eq!(compound_mass_g, 2_000);
            assert_eq!(electricity_cost, 4);
            assert_eq!(
                extracted_elements.values().copied().sum::<i64>(),
                compound_mass_g
            );
            assert!(!extracted_elements.is_empty());
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel
        .model()
        .agents
        .get("agent-miner")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 2_000);
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 46);

    let after_fragment = kernel
        .model()
        .locations
        .get(&location_id)
        .and_then(|location| location.fragment_budget.as_ref())
        .expect("fragment budget after");
    let after_remaining_total = after_fragment
        .remaining_by_element_g
        .values()
        .copied()
        .sum::<i64>();
    assert_eq!(after_remaining_total, before_remaining_total - 2_000);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn mine_compound_enforces_location_cap() {
    let mut config = WorldConfig::default();
    config.economy.mine_electricity_cost_per_kg = 1;
    config.economy.mine_compound_max_per_action_g = 1_000;
    config.economy.mine_compound_max_per_location_g = 1_500;
    uniform_fragment_space_and_density(&mut config, 120, false);

    let mut init = WorldInitConfig::default();
    init.seed = 92;
    init.agents.count = 0;

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let location_id = kernel
        .model()
        .locations
        .values()
        .find(|loc| loc.id.starts_with("frag-"))
        .map(|loc| loc.id.clone())
        .expect("fragment exists");

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-miner".to_string(),
        location_id: location_id.clone(),
    });
    kernel.step().expect("register miner");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        ResourceKind::Electricity,
        20,
    );

    kernel.submit_action(Action::MineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        location_id: location_id.clone(),
        compound_mass_g: 1_000,
    });
    let first = kernel.step().expect("first mining");
    assert!(matches!(first.kind, WorldEventKind::CompoundMined { .. }));

    kernel.submit_action(Action::MineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        location_id: location_id.clone(),
        compound_mass_g: 600,
    });
    let second = kernel.step().expect("second mining");
    match second.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::InsufficientResource {
                    owner: ResourceOwner::Location { .. },
                    kind: ResourceKind::Data,
                    requested: 600,
                    available: 500,
                }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn debug_grant_resource_adds_requested_amount_to_owner_stock() {
    let mut kernel = WorldKernel::new();
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-debug".to_string(),
        name: "debug".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-debug".to_string(),
        location_id: "loc-debug".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::DebugGrantResource {
        owner: ResourceOwner::Agent {
            agent_id: "agent-debug".to_string(),
        },
        kind: ResourceKind::Data,
        amount: 123,
    });
    let event = kernel.step().expect("debug grant");
    match event.kind {
        WorldEventKind::DebugResourceGranted {
            owner,
            kind,
            amount,
        } => {
            assert_eq!(
                owner,
                ResourceOwner::Agent {
                    agent_id: "agent-debug".to_string(),
                }
            );
            assert_eq!(kind, ResourceKind::Data);
            assert_eq!(amount, 123);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel
        .model()
        .agents
        .get("agent-debug")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 123);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn refine_compound_consumes_electricity_and_outputs_hardware() {
    let mut config = WorldConfig::default();
    config.economy.refine_electricity_cost_per_kg = 3;
    config.economy.refine_hardware_yield_ppm = 2_000;

    let mut kernel = WorldKernel::with_config(config);
    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 120;
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine".to_string(),
        pos: pos(0, 0),
        profile,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-refiner".to_string(),
        max_amount: 50,
    });
    kernel.step().expect("seed electricity");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        ResourceKind::Data,
        2_500,
    );

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        compound_mass_g: 2_500,
    });

    let event = kernel.step().expect("refine action");
    match event.kind {
        WorldEventKind::CompoundRefined {
            owner,
            compound_mass_g,
            electricity_cost,
            hardware_output,
        } => {
            assert_eq!(
                owner,
                ResourceOwner::Agent {
                    agent_id: "agent-refiner".to_string()
                }
            );
            assert_eq!(compound_mass_g, 2_500);
            assert_eq!(electricity_cost, 9);
            assert_eq!(hardware_output, 5);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel
        .model()
        .agents
        .get("agent-refiner")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 41);
    assert_eq!(agent.resources.get(ResourceKind::Data), 5);
}

#[test]
fn refine_compound_rejects_when_compound_insufficient() {
    let mut config = WorldConfig::default();
    config.economy.refine_electricity_cost_per_kg = 4;
    config.economy.refine_hardware_yield_ppm = 1_000;

    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();

    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        ResourceKind::Electricity,
        100,
    );

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        compound_mass_g: 1_500,
    });

    let event = kernel.step().expect("refine rejected");
    match event.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::InsufficientResource {
                    kind: ResourceKind::Data,
                    requested: 1_500,
                    available: 0,
                    ..
                }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn refine_compound_rejects_when_electricity_insufficient() {
    let mut config = WorldConfig::default();
    config.economy.refine_electricity_cost_per_kg = 4;
    config.economy.refine_hardware_yield_ppm = 1_000;

    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-refine".to_string(),
        name: "refine".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-refiner".to_string(),
        location_id: "loc-refine".to_string(),
    });
    kernel.step_until_empty();
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        ResourceKind::Data,
        1_500,
    );

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        compound_mass_g: 1_500,
    });

    let event = kernel.step().expect("refine rejected");
    match event.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::InsufficientResource {
                    kind: ResourceKind::Electricity,
                    requested: 8,
                    available: 0,
                    ..
                }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn build_factory_consumes_resources_and_persists_factory_state() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 7;
    config.economy.factory_build_hardware_cost = 3;
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;

    let mut kernel = WorldKernel::with_config(config);
    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 120;
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-factory".to_string(),
        name: "factory-site".to_string(),
        pos: pos(0, 0),
        profile,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-builder".to_string(),
        location_id: "loc-factory".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-builder".to_string(),
        max_amount: 30,
    });
    kernel.step().expect("harvest for factory build");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        ResourceKind::Data,
        3_000,
    );

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        compound_mass_g: 3_000,
    });
    kernel.step().expect("refine hardware for factory build");

    kernel.submit_action(Action::BuildFactory {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        location_id: "loc-factory".to_string(),
        factory_id: "factory.alpha".to_string(),
        factory_kind: "factory.assembler.mk1".to_string(),
    });

    let event = kernel.step().expect("build factory");
    match event.kind {
        WorldEventKind::FactoryBuilt {
            owner,
            location_id,
            factory_id,
            factory_kind,
            electricity_cost,
            hardware_cost,
        } => {
            assert_eq!(
                owner,
                ResourceOwner::Agent {
                    agent_id: "agent-builder".to_string()
                }
            );
            assert_eq!(location_id, "loc-factory");
            assert_eq!(factory_id, "factory.alpha");
            assert_eq!(factory_kind, "factory.assembler.mk1");
            assert_eq!(electricity_cost, 7);
            assert_eq!(hardware_cost, 3);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel
        .model()
        .agents
        .get("agent-builder")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 20);
    assert_eq!(agent.resources.get(ResourceKind::Data), 0);
    assert!(kernel.model().factories.contains_key("factory.alpha"));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn schedule_recipe_consumes_inputs_and_outputs_data() {
    let mut config = WorldConfig::default();
    config.economy.factory_build_electricity_cost = 0;
    config.economy.factory_build_hardware_cost = 0;
    config.economy.refine_electricity_cost_per_kg = 1;
    config.economy.refine_hardware_yield_ppm = 1_000;
    config.economy.recipe_electricity_cost_per_batch = 5;
    config.economy.recipe_hardware_cost_per_batch = 2;
    config.economy.recipe_data_output_per_batch = 3;
    config.physics.max_harvest_per_tick = 100;

    let mut kernel = WorldKernel::with_config(config);
    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 200;
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-factory".to_string(),
        name: "factory-site".to_string(),
        pos: pos(0, 0),
        profile,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-builder".to_string(),
        location_id: "loc-factory".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-builder".to_string(),
        max_amount: 80,
    });
    kernel.step().expect("harvest for recipe");
    seed_owner_resource(
        &mut kernel,
        ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        ResourceKind::Data,
        16_000,
    );

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        compound_mass_g: 16_000,
    });
    kernel.step().expect("refine hardware for recipe");

    kernel.submit_action(Action::BuildFactory {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        location_id: "loc-factory".to_string(),
        factory_id: "factory.alpha".to_string(),
        factory_kind: "factory.assembler.mk1".to_string(),
    });
    kernel.step().expect("build factory");

    kernel.submit_action(Action::ScheduleRecipe {
        owner: ResourceOwner::Agent {
            agent_id: "agent-builder".to_string(),
        },
        factory_id: "factory.alpha".to_string(),
        recipe_id: "recipe.assembler.logistics_drone".to_string(),
        batches: 2,
    });
    let event = kernel.step().expect("schedule recipe");
    match event.kind {
        WorldEventKind::RecipeScheduled {
            owner,
            factory_id,
            recipe_id,
            batches,
            electricity_cost,
            hardware_cost,
            data_output,
            finished_product_id,
            finished_product_units,
        } => {
            assert_eq!(
                owner,
                ResourceOwner::Agent {
                    agent_id: "agent-builder".to_string()
                }
            );
            assert_eq!(factory_id, "factory.alpha");
            assert_eq!(recipe_id, "recipe.assembler.logistics_drone");
            assert_eq!(batches, 2);
            assert_eq!(electricity_cost, 40);
            assert_eq!(hardware_cost, 16);
            assert_eq!(data_output, 24);
            assert_eq!(finished_product_id, "logistics_drone");
            assert_eq!(finished_product_units, 2);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel
        .model()
        .agents
        .get("agent-builder")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 24);
    assert_eq!(agent.resources.get(ResourceKind::Data), 24);
}
