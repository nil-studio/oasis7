use super::*;
use crate::geometry::GeoPos;

#[test]
fn observe_triggers_chunk_generation_for_agent_chunk() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 100.0;
    config.asteroid_fragment.voxel_size_km = 1;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.radius_min_cm = 10;
    config.asteroid_fragment.radius_max_cm = 10;

    // One 1km voxel bounds the fixture's high-density generation. The old
    // default 20×20×10km chunk requested roughly 400,000 candidates before
    // the later output cap, with quadratic spacing checks during placement.
    config.space.width_cm = 100_000;
    config.space.depth_cm = 100_000;
    config.space.height_cm = 100_000;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;

    // Construct the lazy state explicitly: initialize_kernel generates the
    // origin chunk itself, which cannot prove that observe caused generation.
    let coord = chunk_coords(&config.space).into_iter().next().unwrap();
    let location_pos = pos(50_000, 50_000);
    let mut model = WorldModel::default();
    model.chunks.insert(coord, ChunkState::Unexplored);
    model.locations.insert(
        "origin".into(),
        Location::new_with_profile("origin", "Origin", location_pos, LocationProfile::default()),
    );
    model.agents.insert(
        "agent-0".into(),
        Agent::new_with_power("agent-0", "origin", location_pos, &config.power),
    );
    let chunk_runtime = ChunkRuntimeConfig {
        world_seed: 7,
        asteroid_fragment_enabled: true,
        asteroid_fragment_seed_offset: 1,
        min_fragment_spacing_cm: Some(0),
    };
    let mut kernel = WorldKernel::with_model_and_chunk_runtime(config, model, chunk_runtime);
    assert!(matches!(
        kernel.model().chunks.get(&coord),
        Some(ChunkState::Unexplored)
    ));
    let before = kernel.model().locations.len();
    let _ = kernel.observe("agent-0").expect("observe");
    assert!(matches!(
        kernel.model().chunks.get(&coord),
        Some(ChunkState::Generated)
    ));
    assert!(
        kernel.model().locations.len() > before,
        "observe must add generated locations"
    );
    assert!(kernel.journal().iter().any(|event| matches!(event.kind,
        WorldEventKind::ChunkGenerated { coord: generated, cause: ChunkGenerationCause::Observe, .. }
            if generated == coord)));
}

#[test]
fn observe_records_chunk_generated_event_with_observe_cause() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.0;

    let mut model = WorldModel::default();
    for coord in chunk_coords(&config.space) {
        model.chunks.insert(coord, ChunkState::Unexplored);
    }

    let location_pos = pos(100_000, 100_000);
    model.locations.insert(
        "origin".to_string(),
        Location::new_with_profile(
            "origin".to_string(),
            "Origin".to_string(),
            location_pos,
            LocationProfile::default(),
        ),
    );
    model.agents.insert(
        "agent-0".to_string(),
        Agent::new_with_power("agent-0", "origin", location_pos, &config.power),
    );

    let chunk_runtime = ChunkRuntimeConfig {
        world_seed: 9,
        asteroid_fragment_enabled: true,
        asteroid_fragment_seed_offset: 1,
        min_fragment_spacing_cm: None,
    };
    let mut kernel = WorldKernel::with_model_and_chunk_runtime(config, model, chunk_runtime);

    let before = kernel.journal().len();
    let _ = kernel.observe("agent-0").expect("observe");
    assert!(kernel.journal().len() > before);
    assert!(kernel.journal().iter().any(|event| {
        matches!(
            event.kind,
            WorldEventKind::ChunkGenerated {
                cause: ChunkGenerationCause::Observe,
                ..
            }
        )
    }));
}

#[test]
fn detached_harvest_quote_generates_ungenerated_chunk_without_mutating_live_world() {
    let mut config = WorldConfig::default();
    config.physics.radiation_floor = 0;
    config.physics.radiation_floor_cap_per_tick = 0;
    config.physics.radiation_decay_k = 0.0;
    config.asteroid_fragment.base_density_per_km3 = 2.0;
    config.asteroid_fragment.voxel_size_km = 1;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.radius_min_cm = 1_000_000;
    config.asteroid_fragment.radius_max_cm = 1_000_000;
    config.asteroid_fragment.radiation_emission_scale = 1_000_000.0;

    let location_pos = pos(100_000, 100_000);
    let mut model = WorldModel::default();
    for coord in chunk_coords(&config.space) {
        model.chunks.insert(coord, ChunkState::Unexplored);
    }
    model.locations.insert(
        "origin".to_string(),
        Location::new_with_profile(
            "origin".to_string(),
            "Origin".to_string(),
            location_pos,
            LocationProfile::default(),
        ),
    );
    model.agents.insert(
        "agent-0".to_string(),
        Agent::new_with_power("agent-0", "origin", location_pos, &config.power),
    );
    let chunk_runtime = ChunkRuntimeConfig {
        world_seed: 9,
        asteroid_fragment_enabled: true,
        asteroid_fragment_seed_offset: 1,
        min_fragment_spacing_cm: None,
    };
    let live = WorldKernel::with_model_and_chunk_runtime(config.clone(), model, chunk_runtime);
    let live_before = live.clone();
    let mut submitted = live.clone();
    submitted.submit_action(Action::HarvestRadiation {
        agent_id: "agent-0".to_string(),
        max_amount: 20,
    });
    let event = submitted.step().expect("submit harvest");
    let submitted_gain = match event.kind {
        WorldEventKind::RadiationHarvested { amount, .. } if amount > 0 => amount,
        other => panic!("expected positive radiation harvest, got {other:?}"),
    };
    let projection = live.clone();
    let quote = projection
        .quote_harvest_radiation_survival(
            &ResourceOwner::Agent {
                agent_id: "agent-0".to_string(),
            },
            20,
        )
        .expect("detached quote generates the action chunk before estimating harvest");
    assert_eq!(quote.power_gain_estimate, submitted_gain);
    assert_eq!(live_before, live);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn action_chunk_generation_consumes_boundary_reservations() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.space = SpaceConfig {
        width_cm: 4_000_000,
        depth_cm: 2_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 0.005;
    config.asteroid_fragment.voxel_size_km = 20;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.radius_min_cm = 1_000;
    config.asteroid_fragment.radius_max_cm = 1_000;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;

    let mut init = WorldInitConfig::default();
    init.seed = 1337;
    init.origin.enabled = false;
    init.agents.count = 0;
    init.asteroid_fragment.min_fragment_spacing_cm = Some(2_000_000);
    init.asteroid_fragment.bootstrap_chunks = vec![ChunkCoord { x: 0, y: 0, z: 0 }];

    let (mut kernel, _) = initialize_kernel(config, init).expect("init kernel");
    let right_coord = ChunkCoord { x: 1, y: 0, z: 0 };
    assert!(
        kernel
            .model()
            .chunk_boundary_reservations
            .get(&right_coord)
            .is_some_and(|entries| !entries.is_empty())
    );

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-left".to_string(),
        name: "left".to_string(),
        pos: GeoPos {
            x_cm: 100_000,
            y_cm: 1_000_000,
            z_cm: 500_000,
        },
        profile: LocationProfile::default(),
    });
    kernel.step().expect("register left location");

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-right".to_string(),
        name: "right".to_string(),
        pos: GeoPos {
            x_cm: 3_000_000,
            y_cm: 1_000_000,
            z_cm: 500_000,
        },
        profile: LocationProfile::default(),
    });
    kernel.step().expect("register right location");

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-0".to_string(),
        location_id: "loc-left".to_string(),
    });
    kernel.step().expect("register agent");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-0".to_string(),
        to: "loc-right".to_string(),
    });
    let event = kernel.step().expect("move action");
    assert!(matches!(event.kind, WorldEventKind::AgentMoved { .. }));

    assert!(
        kernel
            .model()
            .chunks
            .get(&right_coord)
            .is_some_and(|state| matches!(state, ChunkState::Generated | ChunkState::Exhausted))
    );
    assert!(
        !kernel
            .model()
            .chunk_boundary_reservations
            .contains_key(&right_coord)
    );
    assert!(kernel.journal().iter().any(|entry| {
        matches!(
            entry.kind,
            WorldEventKind::ChunkGenerated {
                cause: ChunkGenerationCause::Action,
                coord,
                ..
            } if coord == right_coord
        )
    }));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn step_replenishes_fragments_every_hundred_ticks_at_one_percent() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.0;
    config.asteroid_fragment.min_fragments_per_chunk = 0;
    config.asteroid_fragment.max_fragments_per_chunk = 100;
    config.asteroid_fragment.replenish_interval_ticks = 100;
    config.asteroid_fragment.replenish_percent_ppm = 10_000;

    let target_chunk = ChunkCoord { x: 0, y: 0, z: 0 };
    let mut init = WorldInitConfig::default();
    init.seed = 123;
    init.agents.count = 0;
    init.asteroid_fragment.bootstrap_chunks = vec![target_chunk];

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let before_count = kernel
        .model()
        .locations
        .values()
        .filter(|location| {
            location.id.starts_with("frag-")
                && chunk_coord_of(location.pos, &config.space)
                    .is_some_and(|coord| coord == target_chunk)
        })
        .count();
    assert_eq!(before_count, 0);

    for i in 0..100 {
        kernel.submit_action(Action::RegisterLocation {
            location_id: format!("tick-loc-{i}"),
            name: format!("tick-loc-{i}"),
            pos: GeoPos {
                x_cm: 1000 + i as i64,
                y_cm: 2000 + i as i64,
                z_cm: 3000,
            },
            profile: LocationProfile::default(),
        });
        kernel.step().expect("step");
    }

    let replenish_events: Vec<&WorldEventKind> = kernel
        .journal()
        .iter()
        .filter_map(|event| match &event.kind {
            WorldEventKind::FragmentsReplenished { .. } => Some(&event.kind),
            _ => None,
        })
        .collect();
    assert_eq!(replenish_events.len(), 1);

    let after_count = kernel
        .model()
        .locations
        .values()
        .filter(|location| {
            location.id.starts_with("frag-")
                && chunk_coord_of(location.pos, &config.space)
                    .is_some_and(|coord| coord == target_chunk)
        })
        .count();
    assert_eq!(after_count, 1);
}

#[test]
fn kernel_closed_loop_example() {
    let config = WorldConfig {
        visibility_range_cm: DEFAULT_VISIBILITY_RANGE_CM,
        move_cost_per_km_electricity: 0,
        ..Default::default()
    };
    let mut kernel = WorldKernel::with_config(config);
    let loc1_pos = pos(0, 0);
    let loc2_pos = pos(2, 2);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "plant".to_string(),
        pos: loc1_pos,
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "lab".to_string(),
        pos: loc2_pos,
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-2".to_string(),
        location_id: "loc-2".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    kernel.step().unwrap();

    let agent = kernel.model().agents.get("agent-1").unwrap();
    assert_eq!(agent.location_id, "loc-2");
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Test fixture construction intentionally starts from canonical defaults before overriding scenario-specific fields."
)]
fn kernel_consume_fragment_resource_keeps_chunk_budget_in_sync() {
    let mut config = WorldConfig::default();
    uniform_fragment_space_and_density(&mut config, 120, false);

    let mut init = WorldInitConfig::default();
    init.seed = 77;
    init.agents.count = 0;

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let fragment = kernel
        .model()
        .locations
        .values()
        .find(|loc| loc.id.starts_with("frag-"))
        .cloned()
        .expect("fragment exists");
    let coord = chunk_coord_of(fragment.pos, &config.space).expect("fragment chunk coord");
    let element = fragment
        .fragment_budget
        .as_ref()
        .and_then(|budget| budget.remaining_by_element_g.keys().next().copied())
        .expect("fragment element");

    let before_fragment = fragment
        .fragment_budget
        .as_ref()
        .expect("fragment budget")
        .get_remaining(element);
    let before_chunk = kernel
        .model()
        .chunk_resource_budgets
        .get(&coord)
        .expect("chunk budget")
        .get_remaining(element);
    let amount = before_fragment.clamp(1, 30);

    kernel
        .consume_fragment_resource(&fragment.id, element, amount)
        .expect("consume by kernel api");

    let after_fragment = kernel
        .model()
        .locations
        .get(&fragment.id)
        .and_then(|loc| loc.fragment_budget.as_ref())
        .expect("fragment budget after")
        .get_remaining(element);
    let after_chunk = kernel
        .model()
        .chunk_resource_budgets
        .get(&coord)
        .expect("chunk budget after")
        .get_remaining(element);

    assert_eq!(after_fragment, before_fragment - amount);
    assert_eq!(after_chunk, before_chunk - amount);
}

#[path = "kernel_recovery_industry.rs"]
mod industry;
