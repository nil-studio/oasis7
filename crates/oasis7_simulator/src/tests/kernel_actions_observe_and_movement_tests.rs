use super::*;

#[test]
fn kernel_observe_visibility_range() {
    let mut kernel = WorldKernel::new();
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "far".to_string(),
        pos: pos(DEFAULT_VISIBILITY_RANGE_CM + 1, 0),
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

    let obs = kernel.observe("agent-1").unwrap();
    assert!(obs.visible_agents.is_empty());
    assert!(
        obs.visible_locations
            .iter()
            .any(|loc| loc.location_id == "loc-1")
    );
    assert!(
        !obs.visible_locations
            .iter()
            .any(|loc| loc.location_id == "loc-2")
    );
}

#[test]
fn kernel_observe_includes_module_power_and_social_snapshots() {
    let config = WorldConfig::default();
    let mut model = WorldModel::default();
    let origin = pos(0, 0);
    model.locations.insert(
        "loc-1".to_string(),
        Location::new_with_profile(
            "loc-1".to_string(),
            "origin".to_string(),
            origin,
            LocationProfile::default(),
        ),
    );
    model.agents.insert(
        "agent-1".to_string(),
        Agent::new_with_power("agent-1", "loc-1", origin, &config.power),
    );
    model.module_artifacts.insert(
        "hash-z".to_string(),
        ModuleArtifactState {
            wasm_hash: "hash-z".to_string(),
            publisher_agent_id: "agent-1".to_string(),
            module_id_hint: Some("m.z".to_string()),
            wasm_bytes: vec![1, 2, 3],
            deployed_at_tick: 8,
        },
    );
    model.module_artifacts.insert(
        "hash-a".to_string(),
        ModuleArtifactState {
            wasm_hash: "hash-a".to_string(),
            publisher_agent_id: "agent-1".to_string(),
            module_id_hint: Some("m.a".to_string()),
            wasm_bytes: vec![4, 5],
            deployed_at_tick: 7,
        },
    );
    model.installed_modules.insert(
        "m.z".to_string(),
        InstalledModuleState {
            module_id: "m.z".to_string(),
            module_version: "0.2.0".to_string(),
            wasm_hash: "hash-z".to_string(),
            installer_agent_id: "agent-1".to_string(),
            install_target: ModuleInstallTarget::SelfAgent,
            active: true,
            installed_at_tick: 9,
        },
    );
    model.installed_modules.insert(
        "m.a".to_string(),
        InstalledModuleState {
            module_id: "m.a".to_string(),
            module_version: "0.1.0".to_string(),
            wasm_hash: "hash-a".to_string(),
            installer_agent_id: "agent-1".to_string(),
            install_target: ModuleInstallTarget::SelfAgent,
            active: false,
            installed_at_tick: 10,
        },
    );
    model.module_artifact_listings.insert(
        "5".to_string(),
        ModuleArtifactListingState {
            order_id: 5,
            wasm_hash: "hash-z".to_string(),
            seller_agent_id: "agent-1".to_string(),
            price_kind: ResourceKind::Data,
            price_amount: 9,
            listed_at_tick: 11,
        },
    );
    model.module_artifact_listings.insert(
        "2".to_string(),
        ModuleArtifactListingState {
            order_id: 2,
            wasm_hash: "hash-a".to_string(),
            seller_agent_id: "agent-1".to_string(),
            price_kind: ResourceKind::Electricity,
            price_amount: 3,
            listed_at_tick: 12,
        },
    );
    model.module_artifact_bids.insert(
        "hash-a".to_string(),
        vec![ModuleArtifactBidState {
            order_id: 6,
            wasm_hash: "hash-a".to_string(),
            bidder_agent_id: "agent-2".to_string(),
            price_kind: ResourceKind::Data,
            price_amount: 4,
            placed_at_tick: 13,
        }],
    );
    model.module_artifact_bids.insert(
        "hash-z".to_string(),
        vec![ModuleArtifactBidState {
            order_id: 4,
            wasm_hash: "hash-z".to_string(),
            bidder_agent_id: "agent-3".to_string(),
            price_kind: ResourceKind::Electricity,
            price_amount: 2,
            placed_at_tick: 14,
        }],
    );
    model.power_order_book.next_order_id = 12;
    model.power_order_book.open_orders = vec![
        PowerOrderState {
            order_id: 9,
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            side: PowerOrderSide::Buy,
            remaining_amount: 5,
            limit_price_per_pu: 2,
            created_at: 15,
        },
        PowerOrderState {
            order_id: 1,
            owner: ResourceOwner::Agent {
                agent_id: "agent-2".to_string(),
            },
            side: PowerOrderSide::Sell,
            remaining_amount: 8,
            limit_price_per_pu: 3,
            created_at: 16,
        },
    ];
    model.social_facts.insert(
        2,
        SocialFactState {
            fact_id: 2,
            actor: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            schema_id: "s.alliance".to_string(),
            subject: ResourceOwner::Agent {
                agent_id: "agent-2".to_string(),
            },
            object: None,
            claim: "allied".to_string(),
            confidence_ppm: 900_000,
            evidence_event_ids: vec![1],
            ttl_ticks: None,
            expires_at_tick: None,
            stake: None,
            challenge: None,
            lifecycle: SocialFactLifecycleState::Active,
            created_at_tick: 17,
            updated_at_tick: 17,
        },
    );
    model.social_facts.insert(
        1,
        SocialFactState {
            fact_id: 1,
            actor: ResourceOwner::Agent {
                agent_id: "agent-3".to_string(),
            },
            schema_id: "s.risk".to_string(),
            subject: ResourceOwner::Agent {
                agent_id: "agent-4".to_string(),
            },
            object: None,
            claim: "risk".to_string(),
            confidence_ppm: 500_000,
            evidence_event_ids: vec![2],
            ttl_ticks: None,
            expires_at_tick: None,
            stake: None,
            challenge: None,
            lifecycle: SocialFactLifecycleState::Revoked,
            created_at_tick: 18,
            updated_at_tick: 18,
        },
    );
    model.social_edges.insert(
        8,
        SocialEdgeState {
            edge_id: 8,
            declarer: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            schema_id: "s.network".to_string(),
            relation_kind: "ally".to_string(),
            from: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            to: ResourceOwner::Agent {
                agent_id: "agent-2".to_string(),
            },
            weight_bps: 5_000,
            backing_fact_ids: vec![2],
            ttl_ticks: None,
            expires_at_tick: None,
            lifecycle: SocialEdgeLifecycleState::Active,
            created_at_tick: 19,
            updated_at_tick: 19,
        },
    );
    model.social_edges.insert(
        3,
        SocialEdgeState {
            edge_id: 3,
            declarer: ResourceOwner::Agent {
                agent_id: "agent-3".to_string(),
            },
            schema_id: "s.network".to_string(),
            relation_kind: "former-ally".to_string(),
            from: ResourceOwner::Agent {
                agent_id: "agent-3".to_string(),
            },
            to: ResourceOwner::Agent {
                agent_id: "agent-4".to_string(),
            },
            weight_bps: 2_500,
            backing_fact_ids: vec![1],
            ttl_ticks: None,
            expires_at_tick: None,
            lifecycle: SocialEdgeLifecycleState::Expired,
            created_at_tick: 20,
            updated_at_tick: 20,
        },
    );

    let mut kernel = WorldKernel::with_model(config, model);
    let observation = kernel.observe("agent-1").expect("observe");

    assert_eq!(observation.module_lifecycle.artifacts.len(), 2);
    assert_eq!(
        observation.module_lifecycle.artifacts[0].wasm_hash,
        "hash-a"
    );
    assert_eq!(
        observation.module_lifecycle.artifacts[1].wasm_hash,
        "hash-z"
    );
    assert_eq!(observation.module_lifecycle.installed_modules.len(), 2);
    assert_eq!(
        observation.module_lifecycle.installed_modules[0].module_id,
        "m.a"
    );
    assert_eq!(
        observation.module_lifecycle.installed_modules[1].module_id,
        "m.z"
    );

    assert_eq!(observation.module_market.listings.len(), 2);
    assert_eq!(observation.module_market.listings[0].order_id, 2);
    assert_eq!(observation.module_market.listings[1].order_id, 5);
    assert_eq!(observation.module_market.bids.len(), 2);
    assert_eq!(observation.module_market.bids[0].order_id, 4);
    assert_eq!(observation.module_market.bids[1].order_id, 6);

    assert_eq!(observation.power_market.next_order_id, 12);
    assert_eq!(observation.power_market.open_orders.len(), 2);
    assert_eq!(observation.power_market.open_orders[0].order_id, 1);
    assert_eq!(observation.power_market.open_orders[1].order_id, 9);

    assert_eq!(observation.social_state.facts.len(), 2);
    assert_eq!(observation.social_state.facts[0].fact_id, 1);
    assert_eq!(observation.social_state.facts[1].fact_id, 2);
    assert_eq!(observation.social_state.edges.len(), 2);
    assert_eq!(observation.social_state.edges[0].edge_id, 3);
    assert_eq!(observation.social_state.edges[1].edge_id, 8);
}

#[test]
fn kernel_config_overrides_defaults() {
    let config = WorldConfig {
        visibility_range_cm: DEFAULT_VISIBILITY_RANGE_CM * 2,
        move_cost_per_km_electricity: DEFAULT_MOVE_COST_PER_KM_ELECTRICITY * 2,
        ..Default::default()
    };
    let kernel = WorldKernel::with_config(config);
    assert_eq!(
        kernel.config().visibility_range_cm,
        DEFAULT_VISIBILITY_RANGE_CM * 2
    );
    assert_eq!(
        kernel.config().move_cost_per_km_electricity,
        DEFAULT_MOVE_COST_PER_KM_ELECTRICITY * 2
    );
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn movement_cost_scales_with_time_step_and_power_unit() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 2;

    assert_eq!(config.movement_cost(CM_PER_KM), 2);

    config.physics.time_step_s = 20;
    assert_eq!(config.movement_cost(CM_PER_KM), 4);

    config.physics.power_unit_j = 2_000;
    assert_eq!(config.movement_cost(CM_PER_KM), 2);

    config.physics.power_unit_j = 500;
    assert_eq!(config.movement_cost(CM_PER_KM), 8);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn movement_cost_uses_calibrated_per_km_in_move_action() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 2;
    config.physics.time_step_s = 20;
    config.physics.power_unit_j = 2_000;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;
    config.physics.max_harvest_per_tick = 50;
    let mut kernel = WorldKernel::with_config(config);

    let mut source_profile = LocationProfile::default();
    source_profile.radiation_emission_per_tick = 100;
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: source_profile,
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "outpost".to_string(),
        pos: pos(CM_PER_KM, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 10,
    });
    let _ = kernel.step().unwrap();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });

    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::AgentMoved {
            electricity_cost, ..
        } => {
            assert_eq!(electricity_cost, 2);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn kernel_transfer_requires_colocation() {
    let mut kernel = WorldKernel::new();
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "outpost".to_string(),
        pos: pos(10, 10),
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

    kernel.submit_action(Action::TransferResource {
        from: ResourceOwner::Agent {
            agent_id: "agent-1".to_string(),
        },
        to: ResourceOwner::Agent {
            agent_id: "agent-2".to_string(),
        },
        kind: ResourceKind::Electricity,
        amount: 10,
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(reason, RejectReason::AgentsNotCoLocated { .. }));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}
