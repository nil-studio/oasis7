use super::pos;
use crate::state::LogisticsPathAuthorityV1;
use crate::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack};

fn register(world: &mut World, id: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: id.into(),
        pos: pos(0, 0),
    });
    world.step().unwrap();
}

fn append(world: &mut World, event: DomainEvent) {
    world
        .append_event_for_test(WorldEventBody::Domain(event), None)
        .unwrap();
}

fn with_time(world: &World, time: u64) -> World {
    let mut state = world.state().clone();
    state.time = time;
    World::new_with_state(state)
}

fn spec() -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: "factory".into(),
        display_name: "Factory".into(),
        tier: 1,
        tags: vec!["assembly".into()],
        build_cost: vec![MaterialStack::new("steel", 2)],
        build_time_ticks: 1,
        base_power_draw: 1,
        recipe_slots: 1,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

fn built_world() -> World {
    let mut world = World::new();
    register(&mut world, "actor");
    world.set_material_balance("steel", 10).unwrap();
    let ready_at = world.state().time + 1;
    append(
        &mut world,
        DomainEvent::FactoryBuildStarted {
            job_id: 101,
            builder_agent_id: "actor".into(),
            site_id: "site".into(),
            spec: spec(),
            consume_ledger: MaterialLedgerId::world(),
            ready_at,
            contract_version: Some(0),
            site_authority_revision: None,
            site_location_id: None,
            location_anchor_revision: None,
            construction_power_obligation: None,
        },
    );
    let mut world = with_time(&world, world.state().time + 1);
    append(
        &mut world,
        DomainEvent::FactoryBuilt {
            job_id: 101,
            builder_agent_id: "actor".into(),
            site_id: "site".into(),
            spec: spec(),
        },
    );
    world
}

fn fixtures() -> Vec<(&'static str, World, DomainEvent)> {
    let mut base = World::new();
    register(&mut base, "actor");
    register(&mut base, "owner");
    base.set_agent_resource_balance("actor", ResourceKind::Electricity, 100)
        .unwrap();
    base.set_ledger_material_balance(MaterialLedgerId::site("from"), "steel", 20)
        .unwrap();

    let route = DomainEvent::LogisticsRouteRegistered {
        requester_agent_id: "actor".into(),
        route_id: Some("route".into()),
        from_ledger: MaterialLedgerId::site("from"),
        to_ledger: MaterialLedgerId::site("to"),
        kind: "steel".into(),
        distance_km: 1,
        priority: MaterialTransitPriority::Standard,
        owner_agent_id: "owner".into(),
        available: true,
        capacity_units: 20,
        tariff_electricity_per_unit: 0,
    };
    let mut routed = base.clone();
    append(&mut routed, route.clone());
    let availability = DomainEvent::LogisticsRouteAvailabilityChanged {
        requester_agent_id: "owner".into(),
        route_id: "route".into(),
        available: false,
        owner_agent_id: "owner".into(),
    };
    let reroute = DomainEvent::LogisticsPathRerouted {
        requester_agent_id: "actor".into(),
        job_id: 12,
        original_path_id: Some("old".into()),
        original_route_ids: vec!["route".into()],
        effective_path_id: Some("new".into()),
        effective_route_ids: vec![],
        reason: "capacity".into(),
        reroute_count: 1,
        tariff_electricity_total: 0,
        owner_payouts: vec![],
        governance_tax_electricity: 0,
    };
    let transfer = DomainEvent::MaterialTransferred {
        transfer_id: Some(13),
        requester_agent_id: "actor".into(),
        from_ledger: MaterialLedgerId::site("from"),
        to_ledger: MaterialLedgerId::site("to"),
        kind: "steel".into(),
        amount: 2,
        distance_km: 0,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
    };
    let transit = DomainEvent::MaterialTransitStarted {
        job_id: 14,
        requester_agent_id: "actor".into(),
        from_ledger: MaterialLedgerId::site("from"),
        to_ledger: MaterialLedgerId::site("to"),
        kind: "steel".into(),
        amount: 2,
        distance_km: 1,
        loss_bps: 0,
        ready_at: base.state().time + 1,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
        path_id: None,
        route_ids: vec![],
        tariff_electricity_total: 0,
        reroute_count: 0,
    };
    let mut transit_base = base.clone();
    append(&mut transit_base, transit.clone());
    transit_base = with_time(
        &transit_base,
        transit_base.state().pending_material_transits[&14].ready_at,
    );
    let transit_done = DomainEvent::MaterialTransitCompleted {
        job_id: 14,
        requester_agent_id: "actor".into(),
        from_ledger: MaterialLedgerId::site("from"),
        to_ledger: MaterialLedgerId::site("to"),
        kind: "steel".into(),
        sent_amount: 2,
        received_amount: 2,
        loss_amount: 0,
        distance_km: 1,
        priority: MaterialTransitPriority::Standard,
        route_id: None,
        path_id: None,
        route_ids: vec![],
        tariff_electricity_total: 0,
        reroute_count: 0,
    };

    let mut build_base = World::new();
    register(&mut build_base, "actor");
    build_base.set_material_balance("steel", 10).unwrap();
    let build = DomainEvent::FactoryBuildStarted {
        job_id: 101,
        builder_agent_id: "actor".into(),
        site_id: "site".into(),
        spec: spec(),
        consume_ledger: MaterialLedgerId::world(),
        ready_at: build_base.state().time + 1,
        contract_version: Some(0),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_obligation: None,
    };
    let mut built_base = build_base.clone();
    append(&mut built_base, build.clone());
    built_base = with_time(&built_base, built_base.state().time + 1);
    let built = DomainEvent::FactoryBuilt {
        job_id: 101,
        builder_agent_id: "actor".into(),
        site_id: "site".into(),
        spec: spec(),
    };
    let factory = built_world();
    let durability = DomainEvent::FactoryDurabilityChanged {
        factory_id: "factory".into(),
        previous_durability_ppm: 1_000_000,
        durability_ppm: 900_000,
        reason: "wear".into(),
    };
    let mut maintained_base = factory.clone();
    maintained_base
        .set_ledger_material_balance(MaterialLedgerId::world(), "hardware_part", 2)
        .unwrap();
    let maintained = DomainEvent::FactoryMaintained {
        operator_agent_id: "actor".into(),
        factory_id: "factory".into(),
        consume_ledger: MaterialLedgerId::world(),
        consumed_parts: 1,
        durability_ppm: 1_000_000,
    };
    let recycled = DomainEvent::FactoryRecycled {
        operator_agent_id: "actor".into(),
        factory_id: "factory".into(),
        recycle_ledger: MaterialLedgerId::world(),
        recovered: vec![MaterialStack::new("steel", 1)],
        durability_ppm: 900_000,
    };
    let mut recipe_base = factory.clone();
    recipe_base.set_material_balance("ore", 4).unwrap();
    recipe_base
        .set_agent_resource_balance("actor", ResourceKind::Electricity, 10)
        .unwrap();
    let recipe = DomainEvent::RecipeStarted {
        emergency_power_obligation: None,
        committed_recipe_origin: None,
        job_id: 201,
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        recipe_id: "smelt".into(),
        accepted_batches: 1,
        consume: vec![MaterialStack::new("ore", 1)],
        produce: vec![MaterialStack::new("ingot", 1)],
        byproducts: vec![],
        power_required: 1,
        power_owner_agent_id: Some("actor".into()),
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::world(),
        output_ledger: MaterialLedgerId::world(),
        bottleneck_tags: vec![],
        market_quotes: vec![],
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
        ready_at: recipe_base.state().time + 1,
    };
    let mut recipe_done_base = recipe_base.clone();
    append(&mut recipe_done_base, recipe.clone());
    recipe_done_base = with_time(&recipe_done_base, recipe_done_base.state().time + 1);
    let recipe_done = DomainEvent::RecipeCompleted {
        committed_recipe_origin: None,
        job_id: 201,
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        recipe_id: "smelt".into(),
        accepted_batches: 1,
        produce: vec![MaterialStack::new("ingot", 1)],
        byproducts: vec![],
        output_ledger: MaterialLedgerId::world(),
        bottleneck_tags: vec![],
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
    };
    let blocked = DomainEvent::FactoryProductionBlocked {
        action_id: 301,
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        recipe_id: "smelt".into(),
        blocker_kind: "capacity".into(),
        blocker_detail: "busy".into(),
    };
    let resumed = DomainEvent::FactoryProductionResumed {
        job_id: 301,
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        recipe_id: "smelt".into(),
        previous_blocked_at: None,
        previous_blocker_kind: Some("capacity".into()),
        previous_blocker_detail: Some("busy".into()),
    };
    let paused = DomainEvent::FactoryProductionPaused {
        action_id: 302,
        requester_agent_id: "actor".into(),
        factory_id: "factory".into(),
        reason: "operator".into(),
    };

    vec![
        ("route registered", base.clone(), route),
        ("route availability", routed, availability),
        ("path rerouted", base.clone(), reroute),
        ("material transferred", base.clone(), transfer),
        ("transit started", base, transit),
        ("transit completed", transit_base, transit_done),
        ("build started", build_base, build),
        ("built", built_base, built),
        ("durability", factory.clone(), durability),
        ("maintained", maintained_base, maintained),
        ("recycled", factory.clone(), recycled),
        ("recipe started", recipe_base, recipe),
        ("recipe completed", recipe_done_base, recipe_done),
        ("production blocked", factory.clone(), blocked),
        ("production resumed", factory.clone(), resumed),
        ("production paused", factory, paused),
    ]
}

fn unchanged(world: &World, before: &World, root: &str) {
    assert_eq!(world.snapshot(), before.snapshot());
    assert_eq!(world.journal(), before.journal());
    assert_eq!(
        world.runtime_backpressure_stats(),
        before.runtime_backpressure_stats()
    );
    assert_eq!(
        world.tick_consensus_records(),
        before.tick_consensus_records()
    );
    assert_eq!(world.current_state_root_hash().unwrap(), root);
}

fn assert_atomic_group(range: std::ops::Range<usize>) {
    let mut bypassed = Vec::new();
    for (index, (name, mut world, event)) in fixtures()
        .into_iter()
        .enumerate()
        .filter(|(index, _)| range.contains(index))
    {
        let baseline = world.snapshot();
        let before = world.clone();
        let root = world.current_state_root_hash().unwrap();
        world.fail_next_append_after_publication_prepare_for_test();
        match world.append_event_for_test(
            WorldEventBody::Domain(event.clone()),
            Some(CausedBy::Action(7_000 + index as u64)),
        ) {
            Ok(_) => bypassed.push(name),
            Err(error) => {
                assert!(format!("{error:?}").contains("publication preparation"));
                unchanged(&world, &before, &root);
                let cause = Some(CausedBy::Action(7_100 + index as u64));
                world
                    .append_event_for_test(WorldEventBody::Domain(event), cause.clone())
                    .unwrap();
                assert_eq!(world.journal().events.last().unwrap().caused_by, cause);
                assert_eq!(
                    world
                        .tick_consensus_records()
                        .last()
                        .unwrap()
                        .block
                        .header
                        .state_root,
                    world.current_state_root_hash().unwrap(),
                    "published root mismatch for {name}"
                );
                let replay = World::from_snapshot(baseline, world.journal().clone()).unwrap();
                assert_eq!(
                    replay.snapshot(),
                    world.snapshot(),
                    "replay mismatch for {name}"
                );
                assert_eq!(
                    replay.current_state_root_hash().unwrap(),
                    world.current_state_root_hash().unwrap()
                );
            }
        }
    }
    assert!(
        bypassed.is_empty(),
        "events bypassed failpoint: {bypassed:?}"
    );
}

#[test]
fn logistics_topology_events_honor_postprepare_and_same_world_retry() {
    assert_atomic_group(0..3);
}

#[test]
fn direct_transfer_honors_postprepare_and_same_world_retry() {
    assert_atomic_group(3..4);
}

#[test]
fn transit_events_honor_postprepare_and_same_world_retry() {
    assert_atomic_group(4..6);
}

#[test]
fn factory_build_events_honor_postprepare_and_same_world_retry() {
    assert_atomic_group(6..8);
}

#[test]
fn factory_lifecycle_events_honor_postprepare_and_same_world_retry() {
    assert_atomic_group(8..11);
}

#[test]
fn recipe_and_production_events_honor_postprepare_and_same_world_retry() {
    assert_atomic_group(11..16);
}

#[test]
fn successful_industry_events_route_only_the_declared_actor() {
    for (name, mut world, event) in fixtures() {
        let actor = event.agent_id().map(str::to_owned);
        let before = world
            .state()
            .agents
            .iter()
            .map(|(id, cell)| (id.clone(), cell.mailbox.len()))
            .collect::<std::collections::BTreeMap<_, _>>();
        world
            .append_event_for_test(WorldEventBody::Domain(event), None)
            .unwrap();
        for (id, count) in before {
            assert_eq!(
                world.state().agents[&id].mailbox.len(),
                count + usize::from(actor.as_deref() == Some(id.as_str())),
                "routing mismatch for {name}/{id}"
            );
        }
    }
}

#[test]
fn transfer_recipient_overflow_does_not_leak_sender_debit_or_ledger_migration() {
    let (_, mut world, mut event) = fixtures().remove(3);
    world
        .set_ledger_material_balance(MaterialLedgerId::site("to"), "steel", i64::MAX)
        .unwrap();
    if let DomainEvent::MaterialTransferred { amount, .. } = &mut event {
        *amount = 1;
    }
    let before = world.clone();
    let root = world.current_state_root_hash().unwrap();
    let error = world
        .append_event_for_test(WorldEventBody::Domain(event), None)
        .unwrap_err();
    assert!(format!("{error:?}").contains("preflight"));
    unchanged(&world, &before, &root);
}

#[test]
fn duplicate_transfer_is_state_idempotent_but_routes_once_and_publishes_live_root() {
    let (_, mut world, event) = fixtures().remove(3);
    world
        .set_ledger_material_balance(MaterialLedgerId::site("unrelated"), "copper", 77)
        .unwrap();
    let baseline = world.snapshot();
    world
        .append_event_for_test(WorldEventBody::Domain(event.clone()), None)
        .unwrap();
    let source = world.ledger_material_balance(&MaterialLedgerId::site("from"), "steel");
    let target = world.ledger_material_balance(&MaterialLedgerId::site("to"), "steel");
    let mailbox = world.state().agents["actor"].mailbox.len();
    let receipts = world.state().direct_material_transfer_receipts.clone();
    world
        .append_event_for_test(WorldEventBody::Domain(event), None)
        .unwrap();
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("from"), "steel"),
        source
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("to"), "steel"),
        target
    );
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("unrelated"), "copper"),
        77
    );
    assert_eq!(world.state().direct_material_transfer_receipts, receipts);
    assert_eq!(world.state().agents["actor"].mailbox.len(), mailbox + 1);
    assert_eq!(
        world
            .tick_consensus_records()
            .last()
            .unwrap()
            .block
            .header
            .state_root,
        world.current_state_root_hash().unwrap()
    );
    let replay = World::from_snapshot(baseline, world.journal().clone()).unwrap();
    assert_eq!(replay.snapshot(), world.snapshot());
    assert_eq!(
        replay.current_state_root_hash().unwrap(),
        world.current_state_root_hash().unwrap()
    );
}

#[test]
fn settled_transit_is_state_idempotent_but_routes_and_publishes_live_root() {
    let fixtures = fixtures();
    let (_, mut world, completed) = fixtures[5].clone();
    let baseline = world.snapshot();
    world
        .append_event_for_test(WorldEventBody::Domain(completed.clone()), None)
        .unwrap();
    let state = world.state().clone();
    let mailbox = state.agents["actor"].mailbox.len();
    world
        .append_event_for_test(WorldEventBody::Domain(completed), None)
        .unwrap();
    assert_eq!(
        world.state().pending_material_transits,
        state.pending_material_transits
    );
    assert_eq!(
        world.state().settled_logistics_transit_ids,
        state.settled_logistics_transit_ids
    );
    assert_eq!(
        world.state().logistics_settlement_receipts,
        state.logistics_settlement_receipts
    );
    assert_eq!(world.state().material_ledgers, state.material_ledgers);
    assert_eq!(
        world.state().agents["actor"].last_active,
        state.agents["actor"].last_active
    );
    assert_eq!(world.state().agents["actor"].mailbox.len(), mailbox + 1);
    assert_eq!(
        world
            .tick_consensus_records()
            .last()
            .unwrap()
            .block
            .header
            .state_root,
        world.current_state_root_hash().unwrap()
    );
    let replay = World::from_snapshot(baseline, world.journal().clone()).unwrap();
    assert_eq!(replay.snapshot(), world.snapshot());
    assert_eq!(
        replay.current_state_root_hash().unwrap(),
        world.current_state_root_hash().unwrap()
    );
}

fn assert_transit_failure_unchanged(mut world: World, event: DomainEvent, expected: &str) {
    let before = world.clone();
    let root = world.current_state_root_hash().unwrap();
    let error = world
        .append_event_for_test(WorldEventBody::Domain(event), None)
        .unwrap_err();
    assert!(format!("{error:?}").contains(expected), "{error:?}");
    unchanged(&world, &before, &root);
}

#[path = "industry_publication_transit_and_ledger_regressions.rs"]
mod transit_and_ledger_regressions;
