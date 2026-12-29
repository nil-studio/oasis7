use super::*;

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn initialize_kernel_records_chunk_generated_init_events() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.0;

    let mut init = WorldInitConfig::default();
    init.seed = 41;
    init.agents.count = 1;

    let (kernel, _) = initialize_kernel(config, init).expect("kernel init");
    let init_chunk_events = kernel
        .journal()
        .iter()
        .filter(|event| {
            matches!(
                event.kind,
                WorldEventKind::ChunkGenerated {
                    cause: ChunkGenerationCause::Init,
                    ..
                }
            )
        })
        .count();

    assert!(init_chunk_events > 0);
    let snapshot = kernel.snapshot();
    assert!(snapshot.chain_resource_manifest.is_schema_current());
    assert!(!snapshot.chain_resource_manifest.generated_chunks.is_empty());
    assert!(snapshot.latest_chain_resource_delta.is_schema_current());
    assert!(!snapshot.latest_chain_resource_delta.entries.is_empty());
    assert_eq!(
        snapshot.latest_chain_resource_delta.resulting_manifest_hash,
        snapshot.chain_resource_manifest.manifest_hash
    );
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn chain_resource_snapshot_records_generated_chunk_and_latest_delta() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.0;

    let mut init = WorldInitConfig::default();
    init.seed = 73;
    init.agents.count = 1;

    let (kernel, _) = initialize_kernel(config, init).expect("kernel init");
    let snapshot = kernel.snapshot();
    let journal = kernel.journal_snapshot();
    let restored = WorldKernel::from_snapshot(snapshot.clone(), journal).expect("restore ok");
    let restored_snapshot = restored.snapshot();

    assert_eq!(
        snapshot.chain_resource_manifest.generated_chunks,
        restored_snapshot.chain_resource_manifest.generated_chunks
    );
    assert_eq!(
        snapshot.latest_chain_resource_delta.entries,
        restored_snapshot.latest_chain_resource_delta.entries
    );
    assert!(
        snapshot
            .chain_resource_manifest
            .generated_chunks
            .values()
            .all(|entry| !entry.chunk_budget_total_hash.is_empty()
                && !entry.chunk_budget_remaining_hash.is_empty()
                && entry.commit_ref.event_id.is_some())
    );
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn replay_from_snapshot_rebuilds_and_validates_chunk_generated_events() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;
    config.asteroid_fragment.base_density_per_km3 = 0.0;

    let mut init = WorldInitConfig::default();
    init.seed = 97;
    init.agents.count = 1;

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let snapshot = kernel.snapshot();

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-far".to_string(),
        name: "far".to_string(),
        pos: GeoPos {
            x_cm: 100_000,
            y_cm: 100_000,
            z_cm: 0,
        },
        profile: LocationProfile::default(),
    });
    kernel.step().expect("register far location");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-0".to_string(),
        to: "loc-far".to_string(),
    });
    kernel.step().expect("move to far location");

    let journal = kernel.journal_snapshot();
    let chunk_event_index = journal
        .events
        .iter()
        .enumerate()
        .skip(snapshot.journal_len)
        .find_map(|(idx, event)| match event.kind {
            WorldEventKind::ChunkGenerated {
                cause: ChunkGenerationCause::Action,
                ..
            } => Some(idx),
            _ => None,
        })
        .expect("action chunk generation event exists");

    let replayed = WorldKernel::replay_from_snapshot(snapshot.clone(), journal.clone())
        .expect("replay with chunk-generated event");
    assert_eq!(replayed.model(), kernel.model());

    let mut tampered = journal;
    if let WorldEventKind::ChunkGenerated { block_count, .. } =
        &mut tampered.events[chunk_event_index].kind
    {
        *block_count = block_count.saturating_add(1);
    }

    let err = WorldKernel::replay_from_snapshot(snapshot, tampered).unwrap_err();
    assert!(matches!(err, PersistError::ReplayConflict { .. }));
}

#[test]
fn kernel_replay_from_snapshot() {
    let config = WorldConfig {
        move_cost_per_km_electricity: 0,
        ..Default::default()
    };
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "outpost".to_string(),
        pos: pos(1, 1),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    let snapshot = kernel.snapshot();
    let mut journal = kernel.journal_snapshot();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    let event = kernel.step().unwrap();
    journal.events.push(event);

    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).unwrap();
    let agent = replayed.model().agents.get("agent-1").unwrap();
    assert_eq!(agent.location_id, "loc-2");
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn replay_from_snapshot_applies_compound_refined_event() {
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
    let snapshot = kernel.snapshot();

    kernel.submit_action(Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-refiner".to_string(),
        },
        compound_mass_g: 2_500,
    });
    kernel.step().expect("refine");

    let journal = kernel.journal_snapshot();
    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay");

    let agent = replayed
        .model()
        .agents
        .get("agent-refiner")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 41);
    assert_eq!(agent.resources.get(ResourceKind::Data), 5);
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn replay_from_snapshot_applies_compound_mined_event() {
    let mut config = WorldConfig::default();
    config.economy.mine_electricity_cost_per_kg = 2;
    config.economy.mine_compound_max_per_action_g = 2_000;
    config.economy.mine_compound_max_per_location_g = 10_000;
    config.space = SpaceConfig {
        width_cm: 200_000,
        depth_cm: 200_000,
        height_cm: 200_000,
    };
    config.asteroid_fragment.base_density_per_km3 = 5.0;
    config.asteroid_fragment.voxel_size_km = 1;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.radius_min_cm = 120;
    config.asteroid_fragment.radius_max_cm = 120;

    let mut init = WorldInitConfig::default();
    init.seed = 98;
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
        30,
    );

    let snapshot = kernel.snapshot();
    kernel.submit_action(Action::MineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-miner".to_string(),
        },
        location_id: location_id.clone(),
        compound_mass_g: 1_200,
    });
    kernel.step().expect("mine");

    let journal = kernel.journal_snapshot();
    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay");

    let agent = replayed
        .model()
        .agents
        .get("agent-miner")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 1_200);
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 26);
    let location = replayed
        .model()
        .locations
        .get(&location_id)
        .expect("location exists");
    assert_eq!(location.mined_compound_g, 1_200);
}

#[test]
fn replay_from_snapshot_applies_debug_resource_granted_event() {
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

    let snapshot = kernel.snapshot();
    kernel.submit_action(Action::DebugGrantResource {
        owner: ResourceOwner::Agent {
            agent_id: "agent-debug".to_string(),
        },
        kind: ResourceKind::Data,
        amount: 99,
    });
    kernel.step().expect("debug grant");

    let journal = kernel.journal_snapshot();
    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay");
    let agent = replayed
        .model()
        .agents
        .get("agent-debug")
        .expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 99);
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn replay_with_budget_caps_keeps_chunk_generated_consistent() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;
    config.asteroid_fragment.base_density_per_km3 = 20.0;
    config.asteroid_fragment.voxel_size_km = 10;
    config.asteroid_fragment.cluster_noise = 0.0;
    config.asteroid_fragment.layer_scale_height_km = 0.0;
    config.asteroid_fragment.min_fragment_spacing_cm = 0;
    config.asteroid_fragment.radius_min_cm = 2_500;
    config.asteroid_fragment.radius_max_cm = 2_500;
    config.asteroid_fragment.max_fragments_per_chunk = 2;
    config.asteroid_fragment.max_blocks_per_fragment = 2;
    config.asteroid_fragment.max_blocks_per_chunk = 3;

    let mut init = WorldInitConfig::default();
    init.seed = 197;
    init.agents.count = 1;

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let snapshot = kernel.snapshot();

    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-budget".to_string(),
        name: "budget".to_string(),
        pos: GeoPos {
            x_cm: 2_500_000,
            y_cm: 2_500_000,
            z_cm: 0,
        },
        profile: LocationProfile::default(),
    });
    kernel.step().expect("register location");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-0".to_string(),
        to: "loc-budget".to_string(),
    });
    kernel.step().expect("move agent");

    let journal = kernel.journal_snapshot();
    let capped_action_event = journal
        .events
        .iter()
        .find_map(|event| match event.kind {
            WorldEventKind::ChunkGenerated {
                cause: ChunkGenerationCause::Action,
                fragment_count,
                block_count,
                ..
            } => Some((fragment_count, block_count)),
            _ => None,
        })
        .expect("action chunk generated event");

    assert!(capped_action_event.0 <= 2);
    assert!(capped_action_event.1 <= 3);

    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay");
    assert_eq!(replayed.model(), kernel.model());
}

#[test]
#[expect(clippy::field_reassign_with_default, reason = "fixture defaults")]
fn replay_from_snapshot_applies_fragment_replenished_event() {
    let mut config = WorldConfig::default();
    config.asteroid_fragment.base_density_per_km3 = 0.0;
    config.asteroid_fragment.min_fragments_per_chunk = 0;
    config.asteroid_fragment.max_fragments_per_chunk = 100;
    config.asteroid_fragment.replenish_interval_ticks = 5;
    config.asteroid_fragment.replenish_percent_ppm = 10_000;

    let target_chunk = ChunkCoord { x: 0, y: 0, z: 0 };
    let mut init = WorldInitConfig::default();
    init.seed = 456;
    init.agents.count = 0;
    init.asteroid_fragment.bootstrap_chunks = vec![target_chunk];

    let (mut kernel, _) = initialize_kernel(config.clone(), init).expect("init kernel");
    let snapshot = kernel.snapshot();

    for i in 0..5 {
        kernel.submit_action(Action::RegisterLocation {
            location_id: format!("replay-replenish-loc-{i}"),
            name: format!("replay-replenish-loc-{i}"),
            pos: GeoPos {
                x_cm: 10_000 + i as i64,
                y_cm: 20_000 + i as i64,
                z_cm: 30_000,
            },
            profile: LocationProfile::default(),
        });
        kernel.step().expect("step");
    }

    let journal = kernel.journal_snapshot();
    assert!(
        journal
            .events
            .iter()
            .any(|event| { matches!(event.kind, WorldEventKind::FragmentsReplenished { .. }) })
    );

    let replayed = WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay");
    assert_eq!(replayed.model(), kernel.model());
}

#[test]
fn replay_from_snapshot_applies_agent_prompt_updated_event() {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(WorldScenario::Minimal, &config);
    let (mut kernel, _) = initialize_kernel(config, init).expect("init kernel");
    let snapshot = kernel.snapshot();

    let mut profile = AgentPromptProfile::for_agent("agent-0");
    profile.system_prompt_override = Some("system-v1".to_string());
    profile.short_term_goal_override = Some("goal-v1".to_string());
    profile.version = 1;
    profile.updated_at_tick = kernel.time();
    profile.updated_by = "persist-test".to_string();

    kernel.apply_agent_prompt_profile_update(
        profile.clone(),
        PromptUpdateOperation::Apply,
        vec![
            "system_prompt_override".to_string(),
            "short_term_goal_override".to_string(),
        ],
        "digest-v1".to_string(),
        None,
    );

    let journal = kernel.journal_snapshot();
    let replayed =
        WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay with prompt update");

    assert_eq!(replayed.model(), kernel.model());
    assert_eq!(
        replayed.model().agent_prompt_profiles.get("agent-0"),
        Some(&profile)
    );
}

#[test]
fn replay_from_snapshot_applies_agent_player_bound_event() {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(WorldScenario::Minimal, &config);
    let (mut kernel, _) = initialize_kernel(config, init).expect("init kernel");
    let snapshot = kernel.snapshot();

    let bind_event = kernel
        .bind_agent_player("agent-0", "player-a", Some("pubkey-a"))
        .expect("bind agent to player");
    assert!(bind_event.is_some());

    let journal = kernel.journal_snapshot();
    let replayed =
        WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay with player binding");

    assert_eq!(replayed.model(), kernel.model());
    assert_eq!(
        replayed.model().agent_player_bindings.get("agent-0"),
        Some(&"player-a".to_string())
    );
    assert_eq!(
        replayed
            .model()
            .agent_player_public_key_bindings
            .get("agent-0"),
        Some(&"pubkey-a".to_string())
    );
}

#[test]
fn replay_from_snapshot_applies_legacy_agent_player_bound_event_without_public_key() {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(WorldScenario::Minimal, &config);
    let (mut kernel, _) = initialize_kernel(config, init).expect("init kernel");
    let snapshot = kernel.snapshot();

    let bind_event = kernel
        .bind_agent_player("agent-0", "player-a", None)
        .expect("bind agent to player");
    assert!(bind_event.is_some());

    let journal = kernel.journal_snapshot();
    let replayed =
        WorldKernel::replay_from_snapshot(snapshot, journal).expect("replay with player binding");

    assert_eq!(replayed.model(), kernel.model());
    assert_eq!(
        replayed.model().agent_player_bindings.get("agent-0"),
        Some(&"player-a".to_string())
    );
    assert_eq!(
        replayed
            .model()
            .agent_player_public_key_bindings
            .get("agent-0"),
        None
    );
}

#[test]
fn material_ledger_wire_strings_preserve_validation() {
    for value in ["world", "agent:owner", "site:s", "factory:smelter"] {
        let encoded = serde_json::json!(value);
        let ledger: MaterialLedgerId = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(ledger).unwrap(), encoded);
    }
    for invalid in ["unknown", "agent:", "site: ", "factory:"] {
        assert!(serde_json::from_value::<MaterialLedgerId>(serde_json::json!(invalid)).is_err());
    }
}

#[test]
fn starter_settled_outcome_wire_shape_is_platform_neutral() {
    let encoded = serde_json::json!({
        "settlement_job_id": 5, "settled_at": 27, "output_ledger": "site:s",
        "settlement": {
            "requester_agent_id": "owner", "accepted_batches": 12,
            "consume": [{"kind": "iron_ore", "amount": 48}],
            "power_required": 24,
            "produce": [{"kind": "iron_ingot", "amount": 36}]
        }
    });
    let outcome: crate::simulator_archive::persist::PlayerStarterIndustrialSettledOutcome =
        serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(outcome.output_ledger, MaterialLedgerId::site("s"));
    assert_eq!(
        outcome.settlement.consume,
        vec![MaterialStack::new("iron_ore", 48)]
    );
    assert_eq!(serde_json::to_value(outcome).unwrap(), encoded);
}
