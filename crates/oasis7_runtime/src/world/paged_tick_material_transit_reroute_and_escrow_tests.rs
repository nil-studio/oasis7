use super::*;

#[test]
fn cancellation_at_native_reroute_does_not_publish_the_private_prefix() {
    let run = |cancel_at| {
        let mut world = fixture();
        let target = MaterialLedgerId::site("target");
        world.submit_action(transfer(target.clone(), 100, Some("a-route"), false));
        world.submit_action(transfer(target, 100, Some("a-route"), true));
        let treasury = world.state.resources.clone();
        let retained_root = world.current_state_root_hash().unwrap();

        let checks = Cell::new(0);
        let cancelling = Cell::new(false);
        let (owner, count) = with_frame_owner(
            world,
            || {
                if !cancelling.get() {
                    return false;
                }
                let check = checks.get() + 1;
                checks.set(check);
                Some(check) == cancel_at
            },
            |frame, _| {
                let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
                let cancelled = AtomicBool::new(false);
                let mut worker = worker(&cancelled);
                for ordinal in 0..2 {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let settled = frame
                        .run_and_settle_front_rule(
                            &front,
                            TickRulePrefix {
                                treasury: &treasury,
                                read_reducer_state: &no_reducer,
                            },
                            &mut worker,
                            &[],
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native transfer Rule admission"));
                    cancelling.set(ordinal == 1);
                    let result = frame.publish_material_transfer(&front, settled, MAX);
                    cancelling.set(false);
                    if ordinal == 0 {
                        assert!(result.unwrap().unwrap().reroute.is_none());
                        continue;
                    }
                    let events = frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_lifecycle_fields_for_test()
                        .2;
                    assert!(matches!(
                        &events[1].body,
                        WorldEventBody::Domain(DomainEvent::MaterialTransitStarted { job_id, .. })
                            if *job_id == front.original.id
                    ));
                    if cancel_at.is_some() {
                        assert_transit_reroute_err(&result, "result");
                        assert_eq!(events.len(), 2);
                        assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                        assert_transit_reroute_err(
                            &frame.prefix_state_root(8 << 20),
                            "frame.prefix_state_root(8 << 20)",
                        );
                    } else {
                        let reroute = result.unwrap().unwrap().reroute.unwrap();
                        assert_eq!(reroute.index, 2);
                        assert_eq!(events.len(), 3);
                    }
                }
                checks.get()
            },
        );
        assert_eq!(
            owner.state().world.current_state_root_hash().unwrap(),
            retained_root
        );
        assert!(owner.state().world.journal.events.is_empty());
        count
    };
    let last_check = run(None);
    assert!(last_check > 1);
    assert_eq!(run(Some(last_check)), last_check);
}

#[test]
fn indexed_reroute_cannot_consume_the_original_transit_tariff() {
    let mut world = fixture();
    let target = MaterialLedgerId::site("target");
    world.submit_action(transfer(target.clone(), 100, Some("a-route"), false));
    world.submit_action(transfer(target, 100, Some("a-route"), true));
    let treasury = world.state.resources.clone();
    let retained_root = world.current_state_root_hash().unwrap();
    let (owner, ()) = with_frame_owner(
        world,
        || false,
        |frame, _| {
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = worker(&cancelled);
            let first = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .run_and_settle_front_rule(&first, prefix(), &mut worker, &[], MAX)
                .unwrap_or_else(|_| panic!("native first transit admission"));
            assert!(
                frame
                    .publish_material_transfer(&first, settled, MAX)
                    .unwrap()
                    .unwrap()
                    .reroute
                    .is_none()
            );
            let second = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .run_and_settle_front_rule(&second, prefix(), &mut worker, &[], MAX)
                .unwrap_or_else(|_| panic!("native rerouted transit admission"));
            let selected = frame.admitted_rule_action(&second, &settled).unwrap();
            let stage = frame.commands.stage.as_ref().unwrap();
            let rows = stage.indexed_state_root_fields(frame.control).unwrap();
            let (bodies, writes) = frame
                .prepare_material_transfer(selected, Some(rows.agent_resources), MAX, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            let next = writes.unwrap().tariff_electricity.unwrap();
            assert_eq!(next, 7);
            let stocks = frame
                .prepare_material_tariff(bodies.event.value(), next, MAX)
                .unwrap();
            let cause = CausedBy::Action(second.original.id);
            let meta = TickEventMeta {
                caused_by: Some(&cause),
                ..stage.module_event_metadata()
            };
            let reroute = frame
                .contribute(|ctx| {
                    ctx.wrap_tick_domain_event(meta, bodies.reroute.unwrap(), MAX)
                        .map_err(PagedActionError::from)
                })
                .unwrap();
            let stage = frame.commands.stage.as_mut().unwrap();
            let baseline_count = stage.private_event_count();
            assert!(matches!(
                stage.append_indexed_material_transfer_using(
                    frame.control,
                    second.original.id,
                    reroute,
                    MaterialTransferEventKind::Reroute,
                    Some(stocks),
                    |_| panic!("wrong original reached the install callback"),
                ),
                Err(PagedActionError::Invalid(
                    "native Actor stock event source changed"
                ))
            ));
            assert_eq!(stage.private_event_count(), baseline_count);
            assert_eq!(
                stage.indexed_lifecycle_fields_for_test().0[OPERATOR]
                    .resources
                    .get(ResourceKind::Electricity),
                19
            );
            assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        },
    );
    assert_eq!(
        owner.state().world.current_state_root_hash().unwrap(),
        retained_root
    );
    assert!(owner.state().world.journal.events.is_empty());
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
            assert_transit_reroute_err(
                &frame.contribute_material_transfer(&front, MAX, |_, _| {
                    cancelled.set(true);
                    Ok(true)
                }),
                "frame .contribute_material_transfer(&front, MAX, |_, _| { cancelled.s...",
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
                assert_transit_reroute_err(
                    &frame.transit.projection(&frame.materials, &mut other_ctx),
                    "frame .transit .projection(&frame.materials, &mut other_ctx)",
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

#[test]
fn paid_route_availability_is_visible_to_the_next_transfer_and_prefix() {
    let mut source = fixture();
    source
        .state
        .logistics_routes
        .get_mut("a-route")
        .unwrap()
        .owner_agent_id = OPERATOR.into();
    let toggle = |actor: &str, id: &str, available| Action::SetLogisticsRouteAvailability {
        requester_agent_id: actor.into(),
        route_id: id.into(),
        available,
    };
    let shipment = || {
        transfer(
            MaterialLedgerId::site("target"),
            100,
            Some("a-route"),
            false,
        )
    };
    for action in [
        toggle("absent", "missing", false),
        toggle(OPERATOR, "missing", false),
        toggle(OPERATOR, "b-route", false),
        toggle(OPERATOR, "a-route", false),
        shipment(),
        toggle(OPERATOR, "a-route", true),
        shipment(),
        toggle(OPERATOR, "a-route", false),
    ] {
        source.submit_action(action);
    }
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = worker(&cancelled);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            for ordinal in 0..8 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let mut pending = Some(
                    frame
                        .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                        .unwrap_or_else(|_| panic!("route Rule {ordinal}")),
                );
                let body = hot.action_to_event(&front.original).unwrap();
                match (ordinal, &body) {
                    (0..=2 | 4, WorldEventBody::Domain(DomainEvent::ActionRejected { .. }))
                    | (
                        3 | 5 | 7,
                        WorldEventBody::Domain(DomainEvent::LogisticsRouteAvailabilityChanged {
                            ..
                        }),
                    )
                    | (6, WorldEventBody::Domain(DomainEvent::MaterialTransitStarted { .. })) => {}
                    _ => panic!("unexpected route result {ordinal}: {body:?}"),
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let index = hot.journal.events.len();
                let id = hot
                    .append_event(body, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut published = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                assert_eq!(
                    (published.result().id, published.result().index),
                    (id, index)
                );
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut published,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("route PostEvent {ordinal}")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, published, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("route PostAction {ordinal}")),
                    0
                );
                assert_eq!(
                    frame
                        .commands
                        .stage
                        .as_ref()
                        .unwrap()
                        .indexed_lifecycle_fields_for_test()
                        .2,
                    hot.journal.events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                    "route front {ordinal}"
                );
                if ordinal == 3 {
                    assert_metered_route_fallback(&frame.transit);
                }
            }
            let edge = frame.transit.route("a-route").unwrap();
            assert!(!edge.available);
            assert_eq!(edge.reserved_capacity, 6);
            assert_eq!(edge.row.route_id, "embedded-a-route");
            assert!(frame.transit.route("b-route").unwrap().available);
        },
    );
}

fn assert_metered_route_fallback(rows: &TransitRows<'_>) {
    use crate::world::logistics::route_source::{PathInput, resolve};
    let input = PathInput {
        from: &MaterialLedgerId::site("source"),
        to: &MaterialLedgerId::site("target"),
        kind: "ore",
        amount: 6,
        distance_km: 100,
        priority: None,
        legacy_id: None,
        route_ids: &["a-route".into()],
        auto_reroute: true,
    };
    let mut cost = 0;
    rows.charge_route_scan(&mut |_, bytes| {
        cost += bytes;
        Ok::<_, ()>(())
    })
    .unwrap();
    assert!(cost > 0);
    let mut short = cost - 1;
    assert_transit_reroute_err(
        &rows.charge_route_scan(&mut |_, bytes| {
            short = short.checked_sub(bytes).ok_or(())?;
            Ok::<_, ()>(())
        }),
        "rows.charge_route_scan(&mut |_, bytes| { short = short.checked_sub(by...",
    );
    let mut total = 0;
    let plan = resolve(rows, &input, |_, bytes| {
        total += bytes;
        Ok::<_, ()>(())
    })
    .unwrap()
    .ok()
    .unwrap();
    assert_eq!(plan.reroute_count, 1);
    assert_eq!(plan.route_ids().collect::<Vec<_>>(), ["b-route"]);
    let mut remaining = total - 1;
    assert_transit_reroute_err(
        &resolve(rows, &input, |_, bytes| {
            remaining = remaining.checked_sub(bytes).ok_or(())?;
            Ok::<_, ()>(())
        }),
        "resolve(rows, &input, |_, bytes| { remaining = remaining.checked_sub(...",
    );
}

fn assert_transit_reroute_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
