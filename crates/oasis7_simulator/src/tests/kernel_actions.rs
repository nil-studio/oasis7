use super::*;
use crate::geometry::{DEFAULT_CLOUD_WIDTH_CM, GeoPos, space_distance_cm};
use std::sync::{Arc, Mutex};

#[test]
fn kernel_registers_and_moves_agent() {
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
        pos: pos(1, 1),
        profile: LocationProfile::default(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step().unwrap();
    let starting_energy = 500;
    kernel.model().agents.get("agent-1").unwrap();
    let mut kernel2 = WorldKernel::new();
    kernel2.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel2.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "outpost".to_string(),
        pos: pos(1, 1),
        profile: LocationProfile::default(),
    });
    kernel2.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel2.step_until_empty();

    kernel2.submit_action(Action::TransferResource {
        from: ResourceOwner::Location {
            location_id: "loc-1".to_string(),
        },
        to: ResourceOwner::Agent {
            agent_id: "agent-1".to_string(),
        },
        kind: ResourceKind::Electricity,
        amount: starting_energy,
    });
    let config = WorldConfig {
        visibility_range_cm: DEFAULT_VISIBILITY_RANGE_CM,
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

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::AgentMoved {
            agent_id,
            from,
            to,
            distance_cm,
            electricity_cost,
        } => {
            assert_eq!(agent_id, "agent-1");
            assert_eq!(from, "loc-1");
            assert_eq!(to, "loc-2");
            assert!(distance_cm > 0);
            assert_eq!(electricity_cost, 0);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel.model().agents.get("agent-1").unwrap();
    assert_eq!(agent.location_id, "loc-2");
    assert_eq!(agent.pos, pos(1, 1));
}

#[test]
fn kernel_move_rejects_same_location_or_insufficient_energy() {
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
        pos: pos(1, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-1".to_string(),
    });
    match kernel.step().unwrap().kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::AgentAlreadyAtLocation { .. }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    match kernel.step().unwrap().kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(reason, RejectReason::InsufficientResource { .. }));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn register_location_rejects_out_of_bounds() {
    let mut kernel = WorldKernel::new();
    let out_of_bounds = GeoPos {
        x_cm: DEFAULT_CLOUD_WIDTH_CM + 1,
        y_cm: 0,
        z_cm: 0,
    };
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-oob".to_string(),
        name: "void".to_string(),
        pos: out_of_bounds,
        profile: LocationProfile::default(),
    });
    let event = kernel.step().unwrap();
    assert!(matches!(
        event.kind,
        WorldEventKind::ActionRejected {
            reason: RejectReason::PositionOutOfBounds { .. }
        }
    ));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn harvest_radiation_adds_electricity() {
    let mut kernel = WorldKernel::new();
    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 50;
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

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 20,
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::RadiationHarvested {
            amount, available, ..
        } => {
            assert_eq!(amount, 20);
            assert_eq!(available, 51);
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let agent = kernel.model().agents.get("agent-1").unwrap();
    assert_eq!(agent.resources.get(ResourceKind::Electricity), 20);
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn harvest_radiation_respects_max_per_tick() {
    let mut config = WorldConfig::default();
    config.physics.max_harvest_per_tick = 5;
    let mut kernel = WorldKernel::with_config(config);

    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 50;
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

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 20,
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::RadiationHarvested { amount, .. } => {
            assert_eq!(amount, 5);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn harvest_radiation_applies_thermal_penalty() {
    let mut config = WorldConfig::default();
    config.physics.thermal_capacity = 5;
    config.physics.heat_factor = 1;
    config.physics.max_harvest_per_tick = 100;
    let mut kernel = WorldKernel::with_config(config);

    let mut profile = LocationProfile::default();
    profile.radiation_emission_per_tick = 50;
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

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 10,
    });
    let _ = kernel.step().unwrap();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 10,
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::RadiationHarvested { amount, .. } => {
            assert!(amount < 10);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn harvest_radiation_includes_nearby_sources_and_distance_decay() {
    let mut config = WorldConfig::default();
    config.physics.radiation_floor = 0;
    config.physics.radiation_decay_k = 0.0;
    config.physics.max_harvest_per_tick = 10_000;
    let mut kernel = WorldKernel::with_config(config);

    let source_near = LocationProfile {
        material: MaterialKind::Metal,
        radius_cm: 100,
        radiation_emission_per_tick: 90,
    };
    let source_far = LocationProfile {
        material: MaterialKind::Metal,
        radius_cm: 100,
        radiation_emission_per_tick: 90,
    };

    kernel.submit_action(Action::RegisterLocation {
        location_id: "harvest-site".to_string(),
        name: "harvest-site".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "source-near".to_string(),
        name: "source-near".to_string(),
        pos: pos(100, 0),
        profile: source_near,
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "source-far".to_string(),
        name: "source-far".to_string(),
        pos: pos(2_000, 0),
        profile: source_far,
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "harvest-site".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::HarvestRadiation {
        agent_id: "agent-1".to_string(),
        max_amount: 10_000,
    });

    let event = kernel.step().unwrap();
    let available = match event.kind {
        WorldEventKind::RadiationHarvested { available, .. } => available,
        other => panic!("unexpected event: {other:?}"),
    };

    assert!(available > 0);
    assert!(available < 180);
}

#[test]
fn harvest_radiation_uses_and_caps_background_floor_when_no_source() {
    for (floor, cap_opt, expected) in [(3_i64, None, 3_i64), (20, Some(4_i64), 4)] {
        let mut config = WorldConfig::default();
        config.physics.radiation_floor = floor;
        if let Some(cap) = cap_opt {
            config.physics.radiation_floor_cap_per_tick = cap;
        }
        config.physics.max_harvest_per_tick = 10;
        let mut kernel = WorldKernel::with_config(config);

        kernel.submit_action(Action::RegisterLocation {
            location_id: "site".to_string(),
            name: "site".to_string(),
            pos: pos(0, 0),
            profile: LocationProfile::default(),
        });
        kernel.submit_action(Action::RegisterAgent {
            agent_id: "agent-1".to_string(),
            location_id: "site".to_string(),
        });
        kernel.step_until_empty();

        kernel.submit_action(Action::HarvestRadiation {
            agent_id: "agent-1".to_string(),
            max_amount: 10,
        });

        match kernel.step().unwrap().kind {
            WorldEventKind::RadiationHarvested {
                amount, available, ..
            } => {
                assert_eq!(available, expected);
                assert_eq!(amount, expected);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}

#[test]
fn kernel_rejects_move_beyond_max_distance_per_tick() {
    let mut config = WorldConfig::default();
    config.physics.max_move_distance_cm_per_tick = 100;
    config.physics.max_move_speed_cm_per_s = i64::MAX;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "far".to_string(),
        pos: pos(101, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::MoveDistanceExceeded {
                    distance_cm: 101,
                    max_distance_cm: 100,
                }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn kernel_rejects_move_beyond_max_speed() {
    let mut config = WorldConfig::default();
    config.physics.time_step_s = 1;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = 100;
    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "fast".to_string(),
        pos: pos(101, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    let event = kernel.step().unwrap();
    match event.kind {
        WorldEventKind::ActionRejected { reason } => {
            assert!(matches!(
                reason,
                RejectReason::MoveSpeedExceeded {
                    required_speed_cm_per_s: 101,
                    max_speed_cm_per_s: 100,
                    time_step_s: 1,
                }
            ));
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn kernel_move_agent_progresses_over_multiple_ticks_when_speed_is_low() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;

    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "target".to_string(),
        pos: pos(300, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    let mut snapshot = kernel.kernel_snapshot();
    snapshot
        .model
        .agents
        .get_mut("agent-1")
        .expect("agent exists")
        .kinematics
        .speed_cm_per_tick = 100;
    kernel = WorldKernel::from_kernel_snapshot(snapshot, kernel.kernel_journal_snapshot())
        .expect("restore");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });

    let first = kernel.step().expect("first move segment");
    assert!(matches!(
        first.kind,
        WorldEventKind::AgentMoved {
            distance_cm: 100,
            electricity_cost: 0,
            ..
        }
    ));
    let agent = kernel.model().agents.get("agent-1").expect("agent exists");
    assert_eq!(agent.location_id, "loc-1");

    let second = kernel.step().expect("second move segment");
    assert!(matches!(
        second.kind,
        WorldEventKind::AgentMoved {
            distance_cm: 100,
            electricity_cost: 0,
            ..
        }
    ));
    let agent = kernel.model().agents.get("agent-1").expect("agent exists");
    assert_eq!(agent.location_id, "loc-1");

    let third = kernel.step().expect("arrival segment");
    assert!(matches!(
        third.kind,
        WorldEventKind::AgentMoved {
            distance_cm: 100,
            electricity_cost: 0,
            ..
        }
    ));
    let agent = kernel.model().agents.get("agent-1").expect("agent exists");
    assert_eq!(agent.location_id, "loc-2");
    assert_eq!(agent.pos, pos(300, 0));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn kernel_rejects_move_with_non_positive_agent_speed() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;

    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "base".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "target".to_string(),
        pos: pos(10, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    let mut snapshot = kernel.kernel_snapshot();
    snapshot
        .model
        .agents
        .get_mut("agent-1")
        .expect("agent exists")
        .kinematics
        .speed_cm_per_tick = 0;
    kernel = WorldKernel::from_kernel_snapshot(snapshot, kernel.kernel_journal_snapshot())
        .expect("restore");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });
    let event = kernel.step().expect("reject event");
    assert!(matches!(
        event.kind,
        WorldEventKind::ActionRejected {
            reason: RejectReason::InvalidAmount { amount: 0 }
        }
    ));
}

#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "Scenario fixture mutates only the fields under test."
)]
fn kernel_segmented_move_keeps_agent_on_centimeter_grid() {
    let mut config = WorldConfig::default();
    config.move_cost_per_km_electricity = 0;
    config.physics.max_move_distance_cm_per_tick = i64::MAX;
    config.physics.max_move_speed_cm_per_s = i64::MAX;
    config.physics.time_step_s = 1;

    let mut kernel = WorldKernel::with_config(config);
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-1".to_string(),
        name: "origin".to_string(),
        pos: pos(0, 0),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterLocation {
        location_id: "loc-2".to_string(),
        name: "diagonal".to_string(),
        pos: pos(300, 300),
        profile: LocationProfile::default(),
    });
    kernel.submit_action(Action::RegisterAgent {
        agent_id: "agent-1".to_string(),
        location_id: "loc-1".to_string(),
    });
    kernel.step_until_empty();

    let mut snapshot = kernel.kernel_snapshot();
    snapshot
        .model
        .agents
        .get_mut("agent-1")
        .expect("agent exists")
        .kinematics
        .speed_cm_per_tick = 100;
    kernel = WorldKernel::from_kernel_snapshot(snapshot, kernel.kernel_journal_snapshot())
        .expect("restore");

    kernel.submit_action(Action::MoveAgent {
        agent_id: "agent-1".to_string(),
        to: "loc-2".to_string(),
    });

    let _ = kernel.step().expect("first move segment");
    let agent = kernel.model().agents.get("agent-1").expect("agent exists");
    assert!(agent.pos.x_cm > 0 || agent.pos.y_cm > 0);
    assert_eq!(agent.pos.z_cm, 0);
    assert!(space_distance_cm(pos(0, 0), agent.pos) <= 100);
}

#[path = "kernel_actions_observe_and_movement_tests.rs"]
mod observe_and_movement_tests;
