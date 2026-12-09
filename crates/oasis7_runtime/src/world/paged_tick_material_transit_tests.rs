use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{
    Action, RejectReason, World, WorldEventBody,
    agent_cell::AgentCell,
    world::paged_actions::tests::{quota, work},
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_world_state::{
    agent_state::AgentState,
    state::{LogisticsRouteV1, WorldStateProjection},
};
use std::cell::Cell;

const OPERATOR: &str = "transit-operator";
const MAX: usize = 1 << 20;

fn fixture() -> World {
    let mut world = World::new();
    let mut agent = AgentCell::new(AgentState::new(OPERATOR, GeoPos::new(0, 0, 0)), 0);
    agent
        .state
        .resources
        .set(ResourceKind::Electricity, 25)
        .unwrap();
    world.state.agents.insert(OPERATOR.into(), agent);
    let origin = MaterialLedgerId::site("source");
    let destination = MaterialLedgerId::site("target");
    world
        .state
        .material_ledgers
        .insert(origin.clone(), BTreeMap::from([("ore".into(), 40)]));
    world
        .state
        .material_ledgers
        .insert(destination.clone(), BTreeMap::from([("ore".into(), 2)]));
    world.state.materials.insert("legacy".into(), 12);
    for (id, capacity_units, tariff_electricity_per_unit) in [("a-route", 6, 1), ("b-route", 10, 2)]
    {
        world.state.logistics_routes.insert(
            id.into(),
            LogisticsRouteV1 {
                route_id: format!("embedded-{id}"),
                from_ledger: origin.clone(),
                to_ledger: destination.clone(),
                kind: "ore".into(),
                distance_km: 100,
                priority: MaterialTransitPriority::Standard,
                owner_agent_id: format!("owner-{id}"),
                available: true,
                capacity_units,
                reserved_capacity_units: 0,
                tariff_electricity_per_unit,
            },
        );
    }
    world
}

fn transfer(
    to: MaterialLedgerId,
    distance_km: i64,
    route: Option<&str>,
    auto_reroute: bool,
) -> Action {
    Action::TransferMaterial {
        requester_agent_id: OPERATOR.into(),
        from_ledger: MaterialLedgerId::site("source"),
        to_ledger: to,
        kind: "ore".into(),
        amount: 6,
        distance_km,
        priority: None,
        route_id: None,
        route_ids: route.into_iter().map(str::to_owned).collect(),
        auto_reroute,
    }
}

#[test]
fn paid_transit_uses_latest_path_capacity_and_accepts_direct_at_full_pending() {
    let mut source = fixture();
    let target = MaterialLedgerId::site("target");
    for action in [
        transfer(target.clone(), 100, Some("a-route"), false),
        transfer(target.clone(), 100, Some("a-route"), true),
        transfer(target.clone(), 100, None, false),
        transfer(target, 0, None, false),
    ] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            for index in 0..4 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let bodies = frame
                    .contribute_material_transfer(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    expected,
                    WorldEventBody::Domain(bodies.event.value().clone())
                );
                if index == 1 {
                    let reroute = bodies.reroute.as_ref().unwrap();
                    assert!(
                        matches!(reroute.value(), DomainEvent::LogisticsPathRerouted {
                            original_route_ids, effective_route_ids, tariff_electricity_total: 12, owner_payouts, reroute_count: 1, ..
                        } if original_route_ids == &["a-route"] && effective_route_ids == &["b-route"] && owner_payouts == &[
                            LogisticsOwnerPayout { owner_agent_id: "owner-b-route".into(), electricity: 12 }
                        ])
                    );
                } else {
                    assert!(bodies.reroute.is_none());
                }
                if index == 2 {
                    assert!(matches!(
                        bodies.event.value(),
                        DomainEvent::ActionRejected {
                            reason: RejectReason::MaterialTransitCapacityExceeded {
                                in_flight: 2,
                                ..
                            },
                            ..
                        }
                    ));
                }
                hot.state
                    .apply_domain_event(bodies.event.value(), hot.state.time)
                    .unwrap();
                let root = frame.prefix_state_root(8 << 20).unwrap();
                assert_eq!(&*root, &hot.current_state_root_hash().unwrap());
            }
            frame
                .contribute(|ctx| {
                    let fields = frame.transit.projection(&frame.materials, ctx)?;
                    let projected = WorldStateProjection::borrowed(frame.transit.base)
                        .with_tick_material_replay(fields);
                    let paid = serde_json::to_value(projected).unwrap();
                    let expected = serde_json::to_value(&hot.state).unwrap();
                    for field in [
                        "materials",
                        "material_ledgers",
                        "logistics_routes",
                        "pending_material_transits",
                        "direct_material_transfer_receipts",
                        "completed_logistics_route_ids",
                    ] {
                        assert_eq!(paid[field], expected[field], "{field}");
                    }
                    assert_eq!(frame.agents.build_actor_electricity(OPERATOR, ctx)?, 7);
                    assert_eq!(
                        frame.agents.read(OPERATOR, ctx)?.unwrap().last_active(),
                        hot.state.agents[OPERATOR].last_active
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn direct_overflow_and_late_cancellation_leave_latest_rows_unmodified() {
    let mut overflow = fixture();
    overflow
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    overflow.state.materials.insert("ore".into(), i64::MAX);
    overflow.submit_action(transfer(MaterialLedgerId::World, 0, None, false));
    with_frame(
        overflow,
        || false,
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let before = memory.used();
            let failure = frame.contribute_material_transfer(&front, MAX, |_, _| {
                panic!("overflow replay reached admission")
            });
            assert!(matches!(
                &failure,
                Err(PagedActionError::Effects(error))
                    if matches!(
                        error.world_error(),
                        Some(WorldError::ResourceBalanceInvalid { reason })
                            if reason.contains("material transfer add preflight failed")
                    )
            ));
            drop(failure);
            assert_eq!(memory.used(), before);
            assert!(frame.transit.direct_receipts.is_empty());
        },
    );

    let mut source = fixture();
    source.submit_action(transfer(
        MaterialLedgerId::site("target"),
        100,
        Some("a-route"),
        false,
    ));
    let cancelled = Cell::new(false);
    with_frame(
        source,
        || cancelled.get(),
        |frame, memory| {
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let before = memory.used();
            assert!(
                frame
                    .contribute_material_transfer(&front, MAX, |_, _| Ok(false))
                    .unwrap()
                    .is_none()
            );
            assert_eq!(memory.used(), before);
            assert!(
                frame
                    .contribute_material_transfer(&front, MAX, |_, _| {
                        cancelled.set(true);
                        Ok(true)
                    })
                    .is_err()
            );
            assert_eq!(memory.used(), before);
            assert!(frame.transit.pending.is_empty());
            assert!(frame.transit.route_reservations.is_empty());
            let mut io = quota();
            let mut inspect =
                ControlPageContext::new(memory, &mut io, work(), 100_000, || false).unwrap();
            assert_eq!(
                frame
                    .materials
                    .raw_balance(&MaterialLedgerId::site("source"), "ore", &mut inspect)
                    .unwrap(),
                40
            );
            assert_eq!(
                frame
                    .agents
                    .build_actor_electricity(OPERATOR, &mut inspect)
                    .unwrap(),
                25
            );
        },
    );
}

#[test]
fn paid_transit_uses_latest_escrow_and_direct_receipts() {
    let mut source = fixture();
    source
        .state
        .agents
        .get_mut(OPERATOR)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 8)
        .unwrap();
    let target = MaterialLedgerId::site("target");
    source.submit_action(transfer(target.clone(), 100, Some("a-route"), false));
    source.submit_action(transfer(target.clone(), 100, Some("a-route"), true));
    source.submit_action(transfer(target, 0, None, false));
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            for index in 0..3 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let accepted = frame
                    .contribute_material_transfer(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    expected,
                    WorldEventBody::Domain(accepted.event.value().clone())
                );
                hot.state
                    .apply_domain_event(accepted.event.value(), hot.state.time)
                    .unwrap();
                if index == 2 {
                    drop(accepted);
                    let before = memory.used();
                    let replay = frame
                        .contribute_material_transfer(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap();
                    drop(replay);
                    assert_eq!(memory.used(), before);
                }
            }
            assert_eq!(frame.transit.direct_receipts.len(), 1);
            assert_eq!(frame.transit.pending.len(), 1);
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.agents.build_actor_electricity(OPERATOR, ctx)?, 2);
                    let target = MaterialLedgerId::site("target");
                    assert_eq!(frame.materials.raw_balance(&target, "ore", ctx)?, 8);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn paid_direct_preserves_exact_memory_and_foreign_pool_refusal() {
    let check = |maximum: Option<usize>| {
        let mut source = fixture();
        source.submit_action(transfer(MaterialLedgerId::site("target"), 0, None, false));
        with_frame(
            source,
            || false,
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let available_without_filler = POOL_SIZE - memory.used();
                let filler = maximum.map(|available| {
                    memory
                        .reserve(available_without_filler - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let initial = memory.used();
                let mut charged = 0;
                let result = frame.contribute_material_transfer(&front, MAX, |_, ctx| {
                    charged = ctx.memory_budget().used() - initial;
                    Ok(false)
                });
                assert_eq!(memory.used(), initial);
                assert!(frame.transit.direct_receipts.is_empty());
                drop(filler);

                let foreign = MemoryBudget::new(POOL_SIZE, 0).unwrap();
                let mut other_io = quota();
                let mut other_ctx =
                    ControlPageContext::new(&foreign, &mut other_io, work(), 100_000, || false)
                        .unwrap();
                let foreign_context_used = foreign.used();
                assert!(
                    frame
                        .transit
                        .projection(&frame.materials, &mut other_ctx)
                        .is_err()
                );
                assert_eq!(foreign.used(), foreign_context_used);
                drop(other_ctx);
                assert_eq!(foreign.used(), 0);
                ((result.is_ok(), charged), available_without_filler)
            },
        )
    };
    let ((worked, retained), mut capacity) = check(None);
    assert!(worked && retained > 1);
    // A temporary checked allocation can retire before admission. Find the
    // smallest full-attempt budget and then exercise that boundary exactly.
    let mut lower = retained;
    while lower < capacity {
        let middle = lower + (capacity - lower) / 2;
        if check(Some(middle)).0.0 {
            capacity = middle;
        } else {
            lower = middle + 1;
        }
    }
    assert_eq!(check(Some(capacity)).0, (true, retained));
    assert_eq!(check(Some(capacity - 1)).0, (false, 0));
}
