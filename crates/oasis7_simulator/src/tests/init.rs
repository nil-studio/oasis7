use super::*;

#[test]
fn init_defaults_create_origin_and_agents() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.asteroid_fragment.enabled = false;
    init.agents.count = 2;

    let (model, report) = build_world_model(&config, &init).expect("init should succeed");
    let origin = model.locations.get("origin").expect("origin exists");

    let center_x = config.space.width_cm / 2;
    let center_y = config.space.depth_cm / 2;
    let center_z = config.space.height_cm / 2;

    assert_eq!(origin.pos.x_cm, center_x);
    assert_eq!(origin.pos.y_cm, center_y);
    assert_eq!(origin.pos.z_cm, center_z);
    assert_eq!(report.locations, 1);
    assert_eq!(report.agents, 2);
    assert_eq!(model.chunks.len(), 25);
    assert!(model.chunks.values().all(|state| {
        matches!(
            state,
            ChunkState::Unexplored | ChunkState::Generated | ChunkState::Exhausted
        )
    }));
    assert!(model.agents.contains_key("agent-0"));
    assert!(model.agents.contains_key("agent-1"));
}

#[test]
fn init_default_fragment_radius_matches_story_scale() {
    let config = WorldConfig::default();
    assert_eq!(config.asteroid_fragment.radius_min_cm, 25_000);
    assert_eq!(config.asteroid_fragment.radius_max_cm, 500_000);
}

#[test]
fn init_default_fragment_radiation_distribution_is_conservative() {
    let fragment = WorldConfig::default().asteroid_fragment;
    let total = fragment.material_weights.total();
    assert!(total > 0);

    let high_radiation_share =
        fragment.material_weights.metal + fragment.material_weights.composite;
    assert!(high_radiation_share * 100 <= total * 15);
    assert!(fragment.radiation_emission_scale <= 1e-12);

    assert!(
        fragment.material_radiation_factors.metal_bps
            > fragment.material_radiation_factors.silicate_bps
    );
    assert!(
        fragment.material_radiation_factors.composite_bps
            >= fragment.material_radiation_factors.carbon_bps
    );
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn init_is_deterministic_with_seed() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.5;

    let mut init = WorldInitConfig::default();
    init.seed = 42;
    init.agents.count = 0;

    let (model_a, report_a) = build_world_model(&config, &init).expect("init A");
    let (model_b, report_b) = build_world_model(&config, &init).expect("init B");

    assert_eq!(model_a, model_b);
    assert_eq!(report_a, report_b);
}

#[test]
fn init_requires_spawn_location() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.origin.enabled = false;
    init.agents.count = 1;

    let err = build_world_model(&config, &init).expect_err("should fail");
    assert!(matches!(err, WorldInitError::SpawnLocationMissing));
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn init_seeds_locations_and_resources() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.origin.enabled = false;
    init.asteroid_fragment.enabled = false;
    init.agents.count = 1;
    init.agents
        .resources
        .add(ResourceKind::Data, 5)
        .expect("seed agent resources");

    let mut location_seed = LocationSeedConfig::default();
    location_seed.location_id = "base".to_string();
    location_seed.name = "Base".to_string();
    location_seed.pos = Some(pos(10, 10));
    location_seed
        .resources
        .add(ResourceKind::Data, 3)
        .expect("seed location resources");
    init.locations.push(location_seed);

    let (model, _) = build_world_model(&config, &init).expect("init should succeed");
    let base = model.locations.get("base").expect("base exists");
    assert_eq!(base.resources.get(ResourceKind::Data), 3);
    let agent = model.agents.get("agent-0").expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 5);
}

#[test]
fn init_rejects_negative_resources() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.asteroid_fragment.enabled = false;
    init.agents.count = 0;
    init.origin
        .resources
        .amounts
        .insert(ResourceKind::Electricity, -5);

    let err = build_world_model(&config, &init).expect_err("should fail");
    assert!(matches!(
        err,
        WorldInitError::InvalidResourceAmount {
            kind: ResourceKind::Electricity,
            amount: -5
        }
    ));
}

#[test]
fn init_seeds_power_facilities() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.asteroid_fragment.enabled = false;
    init.agents.count = 1;

    let plant_seed = PowerPlantSeedConfig {
        facility_id: "plant-1".to_string(),
        location_id: "origin".to_string(),
        owner: ResourceOwner::Agent {
            agent_id: "agent-0".to_string(),
        },
        capacity_per_tick: 5,
        fuel_cost_per_pu: 1,
        maintenance_cost: 1,
        efficiency: 1.0,
        degradation: 0.0,
    };
    init.power_plants.push(plant_seed);

    let (model, _) = build_world_model(&config, &init).expect("init should succeed");
    assert!(model.power_plants.contains_key("plant-1"));
}

#[test]
fn init_rejects_facility_with_missing_owner() {
    let config = WorldConfig::default();
    let mut init = WorldInitConfig::default();
    init.asteroid_fragment.enabled = false;
    init.agents.count = 0;

    let plant_seed = PowerPlantSeedConfig {
        facility_id: "plant-1".to_string(),
        location_id: "origin".to_string(),
        owner: ResourceOwner::Agent {
            agent_id: "missing-agent".to_string(),
        },
        capacity_per_tick: 5,
        fuel_cost_per_pu: 1,
        maintenance_cost: 1,
        efficiency: 1.0,
        degradation: 0.0,
    };
    init.power_plants.push(plant_seed);

    let err = build_world_model(&config, &init).expect_err("should fail");
    assert!(matches!(err, WorldInitError::FacilityOwnerNotFound { .. }));
}

#[test]
fn scenario_templates_build_models() {
    let config = WorldConfig::default();
    let scenarios = [
        WorldScenario::Minimal,
        WorldScenario::TwoBases,
        WorldScenario::LlmBootstrap,
        WorldScenario::PowerBootstrap,
        WorldScenario::ResourceBootstrap,
        WorldScenario::TwinRegionBootstrap,
        WorldScenario::TriadRegionBootstrap,
        WorldScenario::TriadP2pBootstrap,
        WorldScenario::AsteroidFragmentBootstrap,
        WorldScenario::AsteroidFragmentDetailBootstrap,
        WorldScenario::AsteroidFragmentTwinRegionBootstrap,
        WorldScenario::AsteroidFragmentTriadRegionBootstrap,
    ];

    for scenario in scenarios {
        let init = WorldInitConfig::from_scenario(scenario, &config);
        let (model, _) = build_world_model(&config, &init).expect("scenario init");
        assert!(!model.locations.is_empty());
    }
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn scenario_asteroid_fragment_min_spacing_overrides_world_config() {
    let spec_json = r#"{
        "id": "spacing_override",
        "name": "Spacing Override",
        "seed": 7,
        "asteroid_fragment": { "enabled": true, "seed_offset": 0, "min_fragment_spacing_cm": 50000 },
        "agents": { "count": 0 },
        "location_generator": { "count": 0 }
    }"#;
    let spec: WorldScenarioSpec = serde_json::from_str(spec_json).expect("parse spec");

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
    config.asteroid_fragment.radius_min_cm = 10;
    config.asteroid_fragment.radius_max_cm = 10;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;

    let init = spec.into_init_config(&config);
    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    let fragments: Vec<_> = model
        .locations
        .values()
        .filter(|loc| loc.id.starts_with("frag-"))
        .collect();
    assert!(fragments.len() > 1);

    let spacing_cm = init
        .asteroid_fragment
        .min_fragment_spacing_cm
        .expect("spacing override");
    for i in 0..fragments.len() {
        for j in (i + 1)..fragments.len() {
            let a = fragments[i];
            let b = fragments[j];
            let dx = a.pos.x_cm - b.pos.x_cm;
            let dy = a.pos.y_cm - b.pos.y_cm;
            let dz = a.pos.z_cm - b.pos.z_cm;
            let min_dist = (a.profile.radius_cm + b.profile.radius_cm + spacing_cm) as f64;
            assert!(((dx * dx + dy * dy + dz * dz) as f64) >= (min_dist * min_dist));
        }
    }
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn chunk_generated_fragments_include_fragment_profile() {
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
    init.seed = 19;
    init.agents.count = 0;

    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    let fragments: Vec<_> = model
        .locations
        .values()
        .filter(|loc| loc.id.starts_with("frag-"))
        .collect();

    assert!(!fragments.is_empty());
    assert_eq!(model.chunk_resource_budgets.len(), 1);

    let mut expected_total_by_element = std::collections::BTreeMap::new();
    for fragment in fragments {
        let profile = fragment
            .fragment_profile
            .as_ref()
            .expect("generated fragment profile");
        let budget = fragment
            .fragment_budget
            .as_ref()
            .expect("generated fragment budget");

        assert!(!profile.blocks.blocks.is_empty());
        assert_eq!(profile.total_volume_cm3, profile.blocks.total_volume_cm3());
        assert_eq!(profile.total_mass_g, profile.blocks.total_mass_g());
        assert!(profile.bulk_density_kg_per_m3 > 0);
        assert!(profile.compounds.total_ppm() > 0);
        assert!(profile.elements.total_ppm() > 0);

        assert!(!budget.total_by_element_g.is_empty());
        assert_eq!(budget.total_by_element_g, budget.remaining_by_element_g);
        for (kind, amount) in &budget.total_by_element_g {
            let entry = expected_total_by_element.entry(*kind).or_insert(0i64);
            *entry = entry.saturating_add(*amount);
        }
    }

    let chunk_budget = model
        .chunk_resource_budgets
        .values()
        .next()
        .expect("chunk budget exists");
    assert_eq!(chunk_budget.total_by_element_g, expected_total_by_element);
    assert_eq!(
        chunk_budget.total_by_element_g,
        chunk_budget.remaining_by_element_g
    );
}

#[test]
fn resource_bootstrap_seeds_stock() {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(WorldScenario::ResourceBootstrap, &config);
    let (model, _) = build_world_model(&config, &init).expect("scenario init");
    let origin = model.locations.get("origin").expect("origin exists");
    let agent = model.agents.get("agent-0").expect("agent exists");

    assert_eq!(origin.resources.get(ResourceKind::Electricity), 0);
    assert_eq!(origin.resources.get(ResourceKind::Data), 20);
    assert_eq!(agent.resources.get(ResourceKind::Data), 10);
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 25);
}

fn assert_scenario_bootstrap_seeds(
    scenario: WorldScenario,
    expected_regions: &[&str],
    expected_agents: &[&str],
    expect_fragments: bool,
) {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(scenario, &config);
    let (model, report) = build_world_model(&config, &init).expect("scenario init");
    assert!(model.power_plants.is_empty());
    for region in expected_regions {
        assert!(model.locations.contains_key(*region));
    }
    for agent in expected_agents {
        assert!(model.agents.contains_key(*agent));
    }
    if expect_fragments {
        assert!(report.asteroid_fragment_seed.is_some());
        assert!(!model.locations.is_empty());
        assert!(!init.asteroid_fragment.bootstrap_chunks.is_empty());
        for coord in &init.asteroid_fragment.bootstrap_chunks {
            assert!(model.chunks.get(coord).is_some_and(|state| matches!(
                state,
                ChunkState::Generated | ChunkState::Exhausted
            )));
            assert!(model.chunk_resource_budgets.contains_key(coord));
        }
    }
}

#[test]
fn twin_region_bootstrap_seeds_regions() {
    assert_scenario_bootstrap_seeds(
        WorldScenario::TwinRegionBootstrap,
        &["region-0", "region-1"],
        &["agent-0", "agent-1"],
        false,
    );
}

#[test]
fn triad_region_bootstrap_seeds_regions() {
    assert_scenario_bootstrap_seeds(
        WorldScenario::TriadRegionBootstrap,
        &["region-0", "region-1", "region-2"],
        &["agent-0", "agent-1", "agent-2"],
        false,
    );
}

#[test]
fn triad_p2p_bootstrap_seeds_nodes_and_agents() {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(WorldScenario::TriadP2pBootstrap, &config);
    let (model, _) = build_world_model(&config, &init).expect("scenario init");

    assert!(model.locations.contains_key("node-0"));
    assert!(model.locations.contains_key("node-1"));
    assert!(model.locations.contains_key("node-2"));

    let agent_a = model.agents.get("agent-0").expect("agent-0 exists");
    let agent_b = model.agents.get("agent-1").expect("agent-1 exists");
    let agent_c = model.agents.get("agent-2").expect("agent-2 exists");

    assert!(model.locations.contains_key(&agent_a.location_id));
    assert!(model.locations.contains_key(&agent_b.location_id));
    assert!(model.locations.contains_key(&agent_c.location_id));
}

#[test]
fn asteroid_fragment_bootstrap_seeds_fragments_and_resources() {
    assert_scenario_bootstrap_seeds(
        WorldScenario::AsteroidFragmentBootstrap,
        &[],
        &["agent-0"],
        true,
    );
}

#[test]
fn asteroid_fragment_twin_region_bootstrap_seeds_fragments_and_regions() {
    assert_scenario_bootstrap_seeds(
        WorldScenario::AsteroidFragmentTwinRegionBootstrap,
        &["region-0", "region-1"],
        &["agent-0", "agent-1"],
        true,
    );
}

#[test]
fn asteroid_fragment_detail_bootstrap_seeds_dense_fragments_for_viewer() {
    let config = WorldConfig::default();
    let init =
        WorldInitConfig::from_scenario(WorldScenario::AsteroidFragmentDetailBootstrap, &config);
    let (model, report) = build_world_model(&config, &init).expect("scenario init");

    assert!(report.asteroid_fragment_seed.is_some());
    assert!(model.agents.is_empty());
    assert!(!model.locations.contains_key("origin"));
    assert!(
        model
            .locations
            .values()
            .any(|loc| loc.id.starts_with("frag-"))
    );
    assert!(init.asteroid_fragment.min_fragment_spacing_cm.is_some());
    assert!(!init.asteroid_fragment.bootstrap_chunks.is_empty());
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
fn asteroid_fragment_triad_region_bootstrap_seeds_fragments_and_regions() {
    assert_scenario_bootstrap_seeds(
        WorldScenario::AsteroidFragmentTriadRegionBootstrap,
        &["region-0", "region-1", "region-2"],
        &["agent-0", "agent-1", "agent-2"],
        true,
    );
}

#[test]
fn scenario_aliases_parse() {
    let cases = [
        ("two-bases", WorldScenario::TwoBases),
        ("llm", WorldScenario::LlmBootstrap),
        ("bootstrap", WorldScenario::PowerBootstrap),
        ("resources", WorldScenario::ResourceBootstrap),
        ("twin-regions", WorldScenario::TwinRegionBootstrap),
        ("triad-regions", WorldScenario::TriadRegionBootstrap),
        ("p2p-triad", WorldScenario::TriadP2pBootstrap),
        (
            "asteroid_fragment",
            WorldScenario::AsteroidFragmentBootstrap,
        ),
        (
            "asteroid_fragment_detail",
            WorldScenario::AsteroidFragmentDetailBootstrap,
        ),
        (
            "asteroid-fragment-regions",
            WorldScenario::AsteroidFragmentTwinRegionBootstrap,
        ),
        (
            "asteroid-fragment-triad",
            WorldScenario::AsteroidFragmentTriadRegionBootstrap,
        ),
    ];

    for (input, expected) in cases {
        let parsed = WorldScenario::parse(input).expect("parse scenario");
        assert_eq!(parsed, expected);
    }
}

#[test]
fn scenarios_are_stable() {
    struct ScenarioExpectation<'a> {
        scenario: WorldScenario,
        expected_agents: usize,
        expect_origin: bool,
        required_locations: &'a [&'a str],
        required_plants: &'a [&'a str],
        expect_asteroid_fragment: bool,
    }

    let expectations = [
        ScenarioExpectation {
            scenario: WorldScenario::Minimal,
            expected_agents: 1,
            expect_origin: true,
            required_locations: &["origin"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::TwoBases,
            expected_agents: 2,
            expect_origin: true,
            required_locations: &["origin", "base-0", "base-1"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::LlmBootstrap,
            expected_agents: 5,
            expect_origin: true,
            required_locations: &["origin", "llm-site-0", "llm-site-1"],
            required_plants: &[],
            expect_asteroid_fragment: true,
        },
        ScenarioExpectation {
            scenario: WorldScenario::PowerBootstrap,
            expected_agents: 1,
            expect_origin: true,
            required_locations: &["origin"],
            required_plants: &["plant-1"],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::ResourceBootstrap,
            expected_agents: 1,
            expect_origin: true,
            required_locations: &["origin"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::TwinRegionBootstrap,
            expected_agents: 2,
            expect_origin: false,
            required_locations: &["region-0", "region-1"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::TriadRegionBootstrap,
            expected_agents: 3,
            expect_origin: false,
            required_locations: &["region-0", "region-1", "region-2"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::TriadP2pBootstrap,
            expected_agents: 3,
            expect_origin: false,
            required_locations: &["node-0", "node-1", "node-2"],
            required_plants: &[],
            expect_asteroid_fragment: false,
        },
        ScenarioExpectation {
            scenario: WorldScenario::AsteroidFragmentBootstrap,
            expected_agents: 1,
            expect_origin: true,
            required_locations: &["origin"],
            required_plants: &[],
            expect_asteroid_fragment: true,
        },
        ScenarioExpectation {
            scenario: WorldScenario::AsteroidFragmentDetailBootstrap,
            expected_agents: 0,
            expect_origin: false,
            required_locations: &[],
            required_plants: &[],
            expect_asteroid_fragment: true,
        },
        ScenarioExpectation {
            scenario: WorldScenario::AsteroidFragmentTwinRegionBootstrap,
            expected_agents: 2,
            expect_origin: false,
            required_locations: &["region-0", "region-1"],
            required_plants: &[],
            expect_asteroid_fragment: true,
        },
        ScenarioExpectation {
            scenario: WorldScenario::AsteroidFragmentTriadRegionBootstrap,
            expected_agents: 3,
            expect_origin: false,
            required_locations: &["region-0", "region-1", "region-2"],
            required_plants: &[],
            expect_asteroid_fragment: true,
        },
    ];

    let config = WorldConfig::default();
    for expectation in expectations {
        let init = WorldInitConfig::from_scenario(expectation.scenario, &config);
        let (model, report) = build_world_model(&config, &init).expect("scenario init");

        assert_eq!(report.agents, expectation.expected_agents);
        assert_eq!(model.agents.len(), expectation.expected_agents);
        assert_eq!(
            model.locations.contains_key("origin"),
            expectation.expect_origin
        );

        for location_id in expectation.required_locations {
            assert!(model.locations.contains_key(*location_id));
        }
        for plant_id in expectation.required_plants {
            assert!(model.power_plants.contains_key(*plant_id));
        }

        assert_eq!(
            report.asteroid_fragment_seed.is_some(),
            expectation.expect_asteroid_fragment
        );
    }
}

#[path = "init_chunk_and_budget_tests.rs"]
mod chunk_and_budget_tests;
