use super::*;

#[test]
fn world_model_chunk_states_roundtrip_json_keys() {
    let mut model = WorldModel::default();
    model
        .chunks
        .insert(ChunkCoord { x: 0, y: 0, z: 0 }, ChunkState::Unexplored);
    model
        .chunks
        .insert(ChunkCoord { x: 1, y: 2, z: 0 }, ChunkState::Generated);

    let mut chunk_budget = ChunkResourceBudget::default();
    chunk_budget
        .total_by_element_g
        .insert(FragmentElementKind::Iron, 1200);
    chunk_budget
        .remaining_by_element_g
        .insert(FragmentElementKind::Iron, 1200);
    model
        .chunk_resource_budgets
        .insert(ChunkCoord { x: 1, y: 2, z: 0 }, chunk_budget);
    model.chunk_boundary_reservations.insert(
        ChunkCoord { x: 0, y: 1, z: 0 },
        vec![BoundaryReservation {
            source_chunk: ChunkCoord { x: 0, y: 0, z: 0 },
            source_fragment_id: "frag-0-0-0-0".to_string(),
            source_pos: GeoPos {
                x_cm: 10,
                y_cm: 20,
                z_cm: 30,
            },
            source_radius_cm: 100,
            min_spacing_cm: 500,
        }],
    );

    let json = serde_json::to_string(&model).expect("serialize world model");
    assert!(json.contains("\"0:0:0\""));
    assert!(json.contains("\"1:2:0\""));

    let decoded: WorldModel = serde_json::from_str(&json).expect("deserialize world model");
    assert_eq!(decoded.chunks, model.chunks);
    assert_eq!(decoded.chunk_resource_budgets, model.chunk_resource_budgets);
    assert_eq!(
        decoded.chunk_boundary_reservations,
        model.chunk_boundary_reservations
    );
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn boundary_reservations_are_created_for_unexplored_neighbor_chunks() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 4_000_000,
        depth_cm: 2_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 0.005;
    config.asteroid_fragment.voxel_size_km = 10;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 1_000;
    config.asteroid_fragment.radius_max_cm = 1_000;

    let mut init = WorldInitConfig::default();
    init.seed = 1337;
    init.origin.enabled = false;
    init.agents.count = 0;
    init.asteroid_fragment.min_fragment_spacing_cm = Some(2_000_000);
    init.asteroid_fragment.bootstrap_chunks = vec![ChunkCoord { x: 0, y: 0, z: 0 }];

    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    assert!(
        model
            .chunks
            .get(&ChunkCoord { x: 1, y: 0, z: 0 })
            .is_some_and(|state| matches!(state, ChunkState::Unexplored))
    );
    assert!(
        model
            .chunk_boundary_reservations
            .get(&ChunkCoord { x: 1, y: 0, z: 0 })
            .is_some_and(|entries| !entries.is_empty())
    );
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn cross_chunk_generation_respects_spacing_with_neighbor_checks() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 4_000_000,
        depth_cm: 2_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 0.003;
    config.asteroid_fragment.voxel_size_km = 20;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 1_000;
    config.asteroid_fragment.radius_max_cm = 1_000;

    let mut init = WorldInitConfig::default();
    init.seed = 2026;
    init.origin.enabled = false;
    init.agents.count = 0;
    init.asteroid_fragment.min_fragment_spacing_cm = Some(500_000);
    init.asteroid_fragment.bootstrap_chunks = vec![
        ChunkCoord { x: 0, y: 0, z: 0 },
        ChunkCoord { x: 1, y: 0, z: 0 },
    ];

    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    let left: Vec<_> = model
        .locations
        .values()
        .filter(|loc| {
            chunk_coord_of(loc.pos, &config.space) == Some(ChunkCoord { x: 0, y: 0, z: 0 })
        })
        .filter(|loc| loc.id.starts_with("frag-"))
        .collect();
    let right: Vec<_> = model
        .locations
        .values()
        .filter(|loc| {
            chunk_coord_of(loc.pos, &config.space) == Some(ChunkCoord { x: 1, y: 0, z: 0 })
        })
        .filter(|loc| loc.id.starts_with("frag-"))
        .collect();

    assert!(!left.is_empty());
    assert!(!right.is_empty());

    let spacing_cm = init
        .asteroid_fragment
        .min_fragment_spacing_cm
        .expect("spacing configured") as f64;

    for a in &left {
        for b in &right {
            let dx = a.pos.x_cm - b.pos.x_cm;
            let dy = a.pos.y_cm - b.pos.y_cm;
            let dz = a.pos.z_cm - b.pos.z_cm;
            let min_dist = (a.profile.radius_cm + b.profile.radius_cm) as f64 + spacing_cm;
            assert!(((dx * dx + dy * dy + dz * dz) as f64) >= (min_dist * min_dist));
        }
    }
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn world_model_roundtrip_preserves_fragment_profile() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 200_000,
        depth_cm: 200_000,
        height_cm: 200_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 5.0;
    config.asteroid_fragment.voxel_size_km = 1;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 120;
    config.asteroid_fragment.radius_max_cm = 120;

    let mut init = WorldInitConfig::default();
    init.seed = 23;
    init.agents.count = 0;

    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    let fragment_before = model
        .locations
        .values()
        .find(|loc| loc.id.starts_with("frag-"))
        .expect("fragment before serialization");
    let frag_before = fragment_before
        .fragment_profile
        .clone()
        .expect("fragment profile before serialization");
    let budget_before = fragment_before
        .fragment_budget
        .clone()
        .expect("fragment budget before serialization");
    let chunk_budget_before = model.chunk_resource_budgets.clone();

    let json = serde_json::to_string(&model).expect("serialize world model");
    let restored: WorldModel = serde_json::from_str(&json).expect("deserialize world model");
    let fragment_after = restored
        .locations
        .values()
        .find(|loc| loc.id.starts_with("frag-"))
        .expect("fragment after serialization");
    let frag_after = fragment_after
        .fragment_profile
        .clone()
        .expect("fragment profile after serialization");
    let budget_after = fragment_after
        .fragment_budget
        .clone()
        .expect("fragment budget after serialization");

    assert_eq!(frag_after, frag_before);
    assert_eq!(budget_after, budget_before);
    assert_eq!(restored.chunk_resource_budgets, chunk_budget_before);
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn consume_fragment_resource_keeps_fragment_and_chunk_conservation() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 200_000,
        depth_cm: 200_000,
        height_cm: 200_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 5.0;
    config.asteroid_fragment.voxel_size_km = 1;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 120;
    config.asteroid_fragment.radius_max_cm = 120;

    let mut init = WorldInitConfig::default();
    init.seed = 27;
    init.agents.count = 0;

    let (mut model, _) = build_world_model(&config, &init).expect("scenario init");
    let fragment = model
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
        .expect("fragment has element budget");

    let fragment_remaining_before = fragment
        .fragment_budget
        .as_ref()
        .expect("fragment budget")
        .get_remaining(element);
    let chunk_remaining_before = model
        .chunk_resource_budgets
        .get(&coord)
        .expect("chunk budget")
        .get_remaining(element);
    let consume_amount = fragment_remaining_before.clamp(1, 50);

    model
        .consume_fragment_resource(&fragment.id, &config.space, element, consume_amount)
        .expect("consume fragment resource");

    let fragment_remaining_after = model
        .locations
        .get(&fragment.id)
        .and_then(|loc| loc.fragment_budget.as_ref())
        .expect("fragment budget after")
        .get_remaining(element);
    let chunk_remaining_after = model
        .chunk_resource_budgets
        .get(&coord)
        .expect("chunk budget after")
        .get_remaining(element);

    assert_eq!(
        fragment_remaining_after,
        fragment_remaining_before - consume_amount
    );
    assert_eq!(
        chunk_remaining_after,
        chunk_remaining_before - consume_amount
    );

    let overdraw = model.consume_fragment_resource(
        &fragment.id,
        &config.space,
        element,
        fragment_remaining_after + 1,
    );
    assert!(matches!(
        overdraw,
        Err(FragmentResourceError::Budget(
            ElementBudgetError::Insufficient { .. }
        ))
    ));
}

#[test]
fn scenario_asteroid_fragment_bootstrap_chunks_generate_without_seed_locations() {
    let spec_json = r#"{
        "id": "chunk_bootstrap_only",
        "name": "Chunk Bootstrap Only",
        "seed": 91,
        "origin": { "enabled": false },
        "asteroid_fragment": {
            "enabled": true,
            "seed_offset": 5,
            "bootstrap_chunks": [
                { "x": 0, "y": 0, "z": 0 },
                { "x": 1, "y": 0, "z": 0 }
            ]
        },
        "agents": { "count": 0 },
        "location_generator": { "count": 0 }
    }"#;

    let spec: WorldScenarioSpec = serde_json::from_str(spec_json).expect("parse spec");
    let config = WorldConfig::default();
    let init = spec.into_init_config(&config);

    assert_eq!(init.asteroid_fragment.bootstrap_chunks.len(), 2);

    let (model, report) = build_world_model(&config, &init).expect("scenario init");
    assert!(report.asteroid_fragment_seed.is_some());

    for coord in &init.asteroid_fragment.bootstrap_chunks {
        assert!(
            model.chunks.get(coord).is_some_and(|state| matches!(
                state,
                ChunkState::Generated | ChunkState::Exhausted
            ))
        );
        assert!(model.chunk_resource_budgets.contains_key(coord));
    }
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn chunk_generation_respects_max_fragments_per_chunk() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 2_000_000,
        depth_cm: 2_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 10.0;
    config.asteroid_fragment.voxel_size_km = 20;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 1_000;
    config.asteroid_fragment.radius_max_cm = 1_000;
    config.asteroid_fragment.max_fragments_per_chunk = 2;

    let target = ChunkCoord { x: 0, y: 0, z: 0 };
    let mut observed_non_empty = false;

    for seed in 320..352 {
        let mut init = WorldInitConfig::default();
        init.seed = seed;
        init.origin.enabled = false;
        init.agents.count = 0;
        init.asteroid_fragment.bootstrap_chunks = vec![target];

        let (model, _) = build_world_model(&config, &init).expect("build world model");

        let fragment_count = model
            .locations
            .values()
            .filter(|location| location.id.starts_with("frag-"))
            .filter(|location| {
                chunk_coord_of(location.pos, &config.space).is_some_and(|coord| coord == target)
            })
            .count();

        if fragment_count > 0 {
            observed_non_empty = true;
        }
        assert!(fragment_count <= 2);
    }

    assert!(observed_non_empty);
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn chunk_generation_respects_block_budgets() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 2_000_000,
        depth_cm: 2_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 200.0;
    config.asteroid_fragment.voxel_size_km = 20;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 3_000;
    config.asteroid_fragment.radius_max_cm = 3_000;
    config.asteroid_fragment.max_fragments_per_chunk = 10;
    config.asteroid_fragment.max_blocks_per_fragment = 3;
    config.asteroid_fragment.max_blocks_per_chunk = 5;

    let target = ChunkCoord { x: 0, y: 0, z: 0 };
    let mut observed_non_empty = false;

    for seed in 321..353 {
        let mut init = WorldInitConfig::default();
        init.seed = seed;
        init.origin.enabled = false;
        init.agents.count = 0;
        init.asteroid_fragment.bootstrap_chunks = vec![target];

        let (model, _) = build_world_model(&config, &init).expect("build world model");

        let mut total_blocks = 0usize;
        let mut fragment_count = 0usize;
        for location in model
            .locations
            .values()
            .filter(|loc| loc.id.starts_with("frag-"))
        {
            if chunk_coord_of(location.pos, &config.space).is_none_or(|coord| coord != target) {
                continue;
            }
            let profile = location
                .fragment_profile
                .as_ref()
                .expect("fragment profile exists");
            let blocks = profile.blocks.blocks.len();
            assert!(blocks <= 3);
            total_blocks = total_blocks.saturating_add(blocks);
            fragment_count = fragment_count.saturating_add(1);
        }

        if fragment_count > 0 {
            observed_non_empty = true;
        }
        assert!(total_blocks <= 5);
    }

    assert!(observed_non_empty);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn multi_chunk_generation_respects_budget_caps() {
    let mut config = WorldConfig::default();
    config.space = SpaceConfig {
        width_cm: 4_000_000,
        depth_cm: 4_000_000,
        height_cm: 1_000_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 80.0;
    config.asteroid_fragment.voxel_size_km = 10;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 2_500;
    config.asteroid_fragment.radius_max_cm = 2_500;
    config.asteroid_fragment.max_fragments_per_chunk = 2;
    config.asteroid_fragment.max_blocks_per_fragment = 2;
    config.asteroid_fragment.max_blocks_per_chunk = 3;

    let chunks = vec![
        ChunkCoord { x: 0, y: 0, z: 0 },
        ChunkCoord { x: 1, y: 0, z: 0 },
        ChunkCoord { x: 0, y: 1, z: 0 },
        ChunkCoord { x: 1, y: 1, z: 0 },
    ];

    let mut init = WorldInitConfig::default();
    init.seed = 410;
    init.origin.enabled = false;
    init.agents.count = 0;
    init.asteroid_fragment.bootstrap_chunks = chunks.clone();

    let (model, _) = build_world_model(&config, &init).expect("build world model");

    for coord in chunks {
        let mut fragment_count = 0usize;
        let mut block_count = 0usize;
        for location in model
            .locations
            .values()
            .filter(|loc| loc.id.starts_with("frag-"))
        {
            if chunk_coord_of(location.pos, &config.space).is_none_or(|c| c != coord) {
                continue;
            }
            let profile = location
                .fragment_profile
                .as_ref()
                .expect("fragment profile exists");
            let blocks = profile.blocks.blocks.len();
            assert!(blocks <= 2);
            block_count = block_count.saturating_add(blocks);
            fragment_count = fragment_count.saturating_add(1);
        }
        assert!(fragment_count <= 2);
        assert!(block_count <= 3);
    }
}
