use super::pos;
use crate::{
    Action, AgentLocationAuthorityV1, CausedBy, DomainEvent, FactorySiteAuthorityV1, HandoffMode,
    LocationAnchorV1, MaterialDefaultPriority, MaterialLedgerId, MaterialProfileV1,
    MaterialTransportLossClass, RejectReason, World, WorldEventBody,
};

fn seed_colocated_sites_fixture() -> World {
    let mut world = World::new();
    for agent_id in ["operator", "delegate", "stranger"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent_id.to_string(),
            pos: pos(0, 0),
        });
    }
    world.step().expect("register fixture agents");

    for location_id in ["loc-starter", "loc-remote"] {
        world
            .set_location_anchor(LocationAnchorV1 {
                location_id: location_id.to_string(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("install location anchor");
    }
    for (agent_id, location_id) in [
        ("operator", "loc-starter"),
        ("delegate", "loc-starter"),
        ("stranger", "loc-starter"),
    ] {
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: agent_id.to_string(),
                location_id: location_id.to_string(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("install agent location authority");
    }
    for (site_id, location_id) in [
        ("site-smelter", "loc-starter"),
        ("site-assembler", "loc-starter"),
        ("site-remote", "loc-remote"),
    ] {
        world
            .set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: site_id.to_string(),
                location_id: location_id.to_string(),
                owner_agent_id: "operator".to_string(),
                authorized_agent_ids: vec!["delegate".to_string()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            })
            .expect("install factory site authority");
    }
    world
        .upsert_material_profile(MaterialProfileV1 {
            kind: "iron_ingot".to_string(),
            tier: 2,
            category: "intermediate".to_string(),
            stack_limit: 50,
            transport_loss_class: MaterialTransportLossClass::High,
            decay_bps_per_tick: 0,
            default_priority: MaterialDefaultPriority::Standard,
        })
        .expect("upsert iron_ingot profile");
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-smelter"), "iron_ingot", 30)
        .expect("seed site-smelter");
    world
        .set_ledger_material_balance(MaterialLedgerId::site("site-assembler"), "iron_ingot", 4)
        .expect("seed site-assembler");
    world
}

#[test]
fn colocated_direct_handoff_quote_and_hot_execution_bypass_saturated_transits_with_zero_loss() {
    let mut world = seed_colocated_sites_fixture();
    let smelter = MaterialLedgerId::site("site-smelter");
    let assembler = MaterialLedgerId::site("site-assembler");
    let remote = MaterialLedgerId::site("site-remote");

    // Saturate global 2/2 pending material transits with cross-site hauls.
    for _ in 0..2 {
        world.submit_action(Action::TransferMaterial {
            requester_agent_id: "operator".to_string(),
            from_ledger: smelter.clone(),
            to_ledger: remote.clone(),
            kind: "iron_ingot".to_string(),
            amount: 5,
            distance_km: 1_000,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
    }
    world.step().expect("start two long-distance transits");
    assert_eq!(world.pending_material_transits_len(), 2);

    // Co-located quote stays feasible with 0 loss, 0 ETA, and DirectColocated mode.
    let colocated_quote = world
        .logistics_transfer_quote("delegate", &smelter, &assembler, "iron_ingot", 6, 0, None)
        .expect("colocated quote");
    assert!(colocated_quote.submission_feasible);
    assert_eq!(colocated_quote.handoff_mode(), HandoffMode::DirectColocated);
    assert_eq!(
        colocated_quote.colocated_target_id(),
        Some("site-assembler")
    );
    assert_eq!(
        colocated_quote.path_id.as_deref(),
        Some("direct_colocated:site-assembler")
    );
    assert_eq!(colocated_quote.expected_loss_amount, 0);
    assert_eq!(colocated_quote.expected_received_amount, 6);
    assert_eq!(colocated_quote.ticks_until_arrival, 0);
    assert_eq!(colocated_quote.inflight_before, 2);
    assert_eq!(
        colocated_quote.recommendation,
        "submit_direct_colocated_handoff"
    );

    // Cross-site quote with distance > 0 remains blocked on 2/2 transit slots and incurs loss_bps.
    let cross_site_quote = world
        .logistics_transfer_quote("operator", &smelter, &remote, "iron_ingot", 5, 100, None)
        .expect("cross-site quote");
    assert!(!cross_site_quote.submission_feasible);
    assert_eq!(
        cross_site_quote.handoff_mode(),
        HandoffMode::TransitLogistics
    );
    assert_eq!(cross_site_quote.loss_bps, 20);
    assert_eq!(cross_site_quote.recommendation, "wait_for_transit_capacity");

    // Submit both co-located direct handoff and cross-site transfer while 2/2 slots are full.
    let journal_before = world.journal().events.len();
    let colocated_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "delegate".to_string(),
        from_ledger: smelter.clone(),
        to_ledger: assembler.clone(),
        kind: "iron_ingot".to_string(),
        amount: 6,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let blocked_cross_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator".to_string(),
        from_ledger: smelter.clone(),
        to_ledger: remote.clone(),
        kind: "iron_ingot".to_string(),
        amount: 5,
        distance_km: 100,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world
        .step()
        .expect("settle colocated transfer and reject 3rd transit");

    assert_eq!(world.ledger_material_balance(&smelter, "iron_ingot"), 14);
    assert_eq!(world.ledger_material_balance(&assembler, "iron_ingot"), 10);
    assert_eq!(world.pending_material_transits_len(), 2);
    assert!(world.state().completed_logistics_route_ids.is_empty());

    let receipt = world
        .state()
        .colocated_transfer_receipt(colocated_id)
        .expect("committed colocated transfer receipt");
    assert_eq!(receipt.handoff_mode, HandoffMode::DirectColocated);
    assert_eq!(receipt.location_id, "loc-starter");
    assert_eq!(receipt.source_site_id.as_deref(), Some("site-smelter"));
    assert_eq!(receipt.target_site_id.as_deref(), Some("site-assembler"));
    assert_eq!(receipt.amount, 6);

    let new_events = &world.journal().events[journal_before..];
    assert!(new_events.iter().any(|event| {
        event.caused_by == Some(CausedBy::Action(blocked_cross_id))
            && matches!(
                event.body,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::MaterialTransitCapacityExceeded {
                        in_flight: 2,
                        max_in_flight: 2,
                    },
                    ..
                })
            )
    }));
}

#[test]
fn colocated_handoff_denies_cross_location_zero_distance_unauthorized_and_enforces_stack_limit() {
    let mut world = seed_colocated_sites_fixture();
    let smelter = MaterialLedgerId::site("site-smelter");
    let assembler = MaterialLedgerId::site("site-assembler");
    let remote = MaterialLedgerId::site("site-remote");

    // Cross-location transfer cannot claim distance_km == 0 direct handoff.
    let cross_zero_err = world
        .logistics_transfer_quote("operator", &smelter, &remote, "iron_ingot", 4, 0, None)
        .expect_err("cross-location zero-distance quote must reject");
    assert!(matches!(
        cross_zero_err,
        RejectReason::RuleDenied { notes }
            if notes.iter().any(|note| note.contains("cross-location material transfer"))
    ));

    // Unauthorized actor cannot quote or submit co-located direct handoff.
    let unauth_err = world
        .logistics_transfer_quote("stranger", &smelter, &assembler, "iron_ingot", 4, 0, None)
        .expect_err("unauthorized quote must reject");
    assert!(matches!(
        unauth_err,
        RejectReason::RuleDenied { notes }
            if notes.iter().any(|note| note.contains("outside requester owner scope"))
    ));

    // Target stack_limit (50) precheck on co-located handoff and post-loss transit quote.
    world
        .set_ledger_material_balance(assembler.clone(), "iron_ingot", 44)
        .expect("raise assembler balance near stack_limit");
    let overflow_quote = world
        .logistics_transfer_quote("operator", &smelter, &assembler, "iron_ingot", 8, 0, None)
        .expect("quote target stack_limit overflow");
    assert!(!overflow_quote.submission_feasible);
    assert_eq!(overflow_quote.max_transferable_amount, 6);
    assert_eq!(
        overflow_quote.recommendation,
        "reduce_amount_for_target_stack_limit"
    );

    // Distance 100 km at 20 bps/km incurs 20% loss: sending 10 delivers 8 (42 + 8 <= 50),
    // while sending 11 delivers 9 (42 + 9 > 50).
    world
        .set_ledger_material_balance(remote.clone(), "iron_ingot", 42)
        .expect("seed remote near stack_limit");
    let post_loss_quote = world
        .logistics_transfer_quote("operator", &smelter, &remote, "iron_ingot", 10, 100, None)
        .expect("post-loss stack_limit quote");
    assert!(post_loss_quote.submission_feasible);
    assert_eq!(post_loss_quote.expected_received_amount, 8);
    assert_eq!(post_loss_quote.max_transferable_amount, 10);

    let journal_before = world.journal().events.len();
    let cross_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator".to_string(),
        from_ledger: smelter.clone(),
        to_ledger: remote,
        kind: "iron_ingot".to_string(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let unauth_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "stranger".to_string(),
        from_ledger: smelter.clone(),
        to_ledger: assembler.clone(),
        kind: "iron_ingot".to_string(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let stack_overflow_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: "operator".to_string(),
        from_ledger: smelter.clone(),
        to_ledger: assembler.clone(),
        kind: "iron_ingot".to_string(),
        amount: 8,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().expect("evaluate denied transfer actions");
    assert_eq!(world.ledger_material_balance(&smelter, "iron_ingot"), 30);
    assert_eq!(world.ledger_material_balance(&assembler, "iron_ingot"), 44);

    let new_events = &world.journal().events[journal_before..];
    for rejected_id in [cross_id, unauth_id, stack_overflow_id] {
        assert!(new_events.iter().any(|event| {
            event.caused_by == Some(CausedBy::Action(rejected_id))
                && matches!(
                    event.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        reason: RejectReason::RuleDenied { .. },
                        ..
                    })
                )
        }));
    }
}

#[test]
fn transfer_quote_max_transferable_amount_handles_i64_max_source_balance_without_overflow() {
    let mut world = seed_colocated_sites_fixture();
    let smelter = MaterialLedgerId::site("site-smelter");
    let assembler = MaterialLedgerId::site("site-assembler");
    let remote = MaterialLedgerId::site("site-remote");

    world
        .set_ledger_material_balance(smelter.clone(), "iron_ingot", i64::MAX)
        .expect("seed i64::MAX source balance");
    world
        .set_ledger_material_balance(assembler.clone(), "iron_ingot", 44)
        .expect("seed colocated target balance");
    world
        .set_ledger_material_balance(remote.clone(), "iron_ingot", 42)
        .expect("seed remote target balance");

    let colocated_quote = world
        .logistics_transfer_quote("operator", &smelter, &assembler, "iron_ingot", 1, 0, None)
        .expect("colocated quote at i64::MAX source");
    assert!(colocated_quote.submission_feasible);
    assert_eq!(colocated_quote.max_transferable_amount, 6);

    let transit_quote = world
        .logistics_transfer_quote("operator", &smelter, &remote, "iron_ingot", 1, 100, None)
        .expect("transit quote at i64::MAX source");
    assert!(transit_quote.submission_feasible);
    assert_eq!(transit_quote.max_transferable_amount, 10);
}
