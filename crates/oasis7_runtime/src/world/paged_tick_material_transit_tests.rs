use super::super::{
    build_factory::tests::{POOL_SIZE, with_frame, with_frame_owner},
    rule_frame::TickRulePrefix,
};
use super::*;
use crate::{
    Action, RejectReason, World, WorldEventBody,
    agent_cell::AgentCell,
    world::{
        capability_authorization_command_stage::{
            RawCommandWorker,
            event_route::EventRouteFailure,
            module_charge::{OrdinaryRuntimeCharge, RuntimeChargeSources},
        },
        paged_actions::tests::{quota, work},
    },
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_abi::{
    ModuleCallFailure, ModuleCallRequest, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSandbox, ModuleSubscription,
    ModuleSubscriptionStage,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    agent_state::AgentState,
    state::{LogisticsRouteV1, WorldStateProjection},
};
use std::{cell::Cell, path::Path, sync::atomic::AtomicBool};

pub(in super::super) const OPERATOR: &str = "transit-operator";
const MAX: usize = 1 << 20;

pub(in super::super) fn fixture() -> World {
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

pub(in super::super) fn transfer(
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

pub(super) fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("no-transit-rule-module")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAX as u64,
            max_request_bytes: MAX as u64,
            max_output_bytes: MAX as u64,
            wall_time_ms: 1000,
        },
        cancelled,
        maximum_owned: MAX,
    }
}

pub(super) struct NoModuleWorker;

impl ModuleSandbox for NoModuleWorker {
    fn call(
        &mut self,
        _: &ModuleCallRequest,
    ) -> std::result::Result<ModuleOutput, ModuleCallFailure> {
        panic!("fixture admits no module artifact")
    }
}

#[test]
fn published_transfer_matches_native_original_events_indices_and_latest_rows() {
    assert_hot_transfer_prefix(false, false);
}

#[test]
fn dispatched_transfer_routes_hot_followup_and_keeps_primary_post_action_source() {
    assert_hot_transfer_prefix(true, false);
}

#[test]
fn native_transit_tariffs_and_module_fees_share_the_same_stock() {
    assert_hot_transfer_prefix(true, true);
}

fn assert_hot_transfer_prefix(dispatch: bool, charge_between_transits: bool) {
    let mut source = fixture();
    let target = MaterialLedgerId::site("target");
    let module = ModuleManifest {
        module_id: "transit-fee-module".into(),
        name: "transit fee fixture".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: Default::default(),
        wasm_hash: "transit-fee-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec![],
        subscriptions: vec![],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: Default::default(),
    };
    if charge_between_transits {
        source
            .state
            .module_artifact_owners
            .insert(module.wasm_hash.clone(), OPERATOR.into());
        source
            .state
            .agents
            .get_mut(OPERATOR)
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Data, 7)
            .unwrap();
    }
    let original = Action::ClaimAgent {
        claimer_agent_id: OPERATOR.into(),
        target_agent_id: OPERATOR.into(),
    };
    let reserved = transfer(target.clone(), 100, Some("a-route"), false);
    for action in [
        original,
        transfer(target.clone(), 100, Some("a-route"), true),
        transfer(target.clone(), 100, None, false),
        transfer(target, 0, None, false),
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

            for ordinal in 0..4 {
                if ordinal == 1 && charge_between_transits {
                    let output = ModuleOutput {
                        new_state: None,
                        effects: vec![],
                        emits: vec![],
                        tick_lifecycle: None,
                        output_bytes: 0,
                    };
                    hot.try_charge_module_runtime(
                        "transit-instance",
                        "between-transits",
                        &module,
                        1,
                        &output,
                    )
                    .unwrap();
                    let control = frame.control;
                    let agents = &frame.agents;
                    frame
                        .commands
                        .stage
                        .as_mut()
                        .unwrap()
                        .try_charge_indexed_ordinary_module(
                            control,
                            OrdinaryRuntimeCharge {
                                module_id: "transit-instance",
                                trace_id: "between-transits",
                                manifest: &module,
                                input_bytes: 1,
                                output: &output,
                            },
                            RuntimeChargeSources {
                                modules: frame.modules.view(),
                                treasury: &treasury,
                            },
                            |id| {
                                control.with_io(|tx, _, _, ctx| {
                                    tx.contribute(|_| agents.resources(id, ctx))
                                })
                            },
                            MAX,
                        )
                        .unwrap_or_else(|_| panic!("native module charge between transits"));
                    assert!(matches!(
                        hot.journal.events.last().unwrap().body,
                        WorldEventBody::ModuleRuntimeCharged(_)
                    ));
                    assert_eq!(
                        &*frame.prefix_state_root(8 << 20).unwrap(),
                        &hot.current_state_root_hash().unwrap()
                    );
                }
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let cause = Some(CausedBy::Action(front.original.id));
                let settled = if ordinal == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: reserved.clone(),
                        },
                        cause.clone(),
                    )
                    .unwrap();
                    frame
                        .settle_rule_override_for_test(&front, reserved.clone(), &treasury, MAX)
                        .unwrap()
                } else {
                    frame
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
                        .unwrap_or_else(|_| panic!("native transfer Rule admission"))
                };
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(selected).unwrap();
                match ordinal {
                    0 | 1 => assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::MaterialTransitStarted { .. })
                    )),
                    2 => assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected {
                            reason: RejectReason::MaterialTransitCapacityExceeded { .. },
                            ..
                        })
                    )),
                    3 => assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::MaterialTransferred { .. })
                    )),
                    _ => unreachable!(),
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let index = hot.journal.events.len();
                let id = hot
                    .install_action_or_factory_event(
                        selected.id,
                        &selected.action,
                        body.clone(),
                        cause,
                    )
                    .unwrap();
                let reroute = hot
                    .append_logistics_reroute_receipt(&selected.action, &body)
                    .unwrap();
                assert_eq!(reroute.is_some(), ordinal == 1);

                if dispatch {
                    if let Some(reroute) = reroute.as_ref() {
                        assert_eq!(
                            hot.route_event_to_modules(reroute, &mut NoModuleWorker)
                                .unwrap(),
                            0
                        );
                    }
                    let tail = hot.journal.events.last().unwrap().clone();
                    assert_eq!(
                        hot.route_event_to_modules(&tail, &mut NoModuleWorker)
                            .unwrap(),
                        0
                    );
                    let primary = hot.journal.events[index].clone();
                    assert_eq!(
                        hot.route_action_to_modules_with_stage_and_event(
                            selected,
                            ModuleSubscriptionStage::PostAction,
                            Some(&primary),
                            &mut NoModuleWorker,
                        )
                        .unwrap(),
                        0
                    );
                    let mut pending = Some(settled);
                    let mut publication = frame
                        .dispatch_settled_action(&front, &mut pending, MAX)
                        .unwrap()
                        .unwrap();
                    assert!(pending.is_none());
                    assert_eq!(publication.result().id, id);
                    assert_eq!(publication.result().index, index);
                    assert!(publication.route_before_post_action());
                    let prefix = || TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &no_reducer,
                    };
                    assert_eq!(
                        frame
                            .run_settled_pre_post_events(
                                &front,
                                &mut publication,
                                prefix(),
                                &mut worker,
                                MAX
                            )
                            .unwrap_or_else(|_| panic!("native transfer PostEvent")),
                        0,
                    );
                    assert!(!publication.route_before_post_action());
                    assert_eq!(
                        frame
                            .run_settled_post_action(
                                &front,
                                publication,
                                prefix(),
                                &mut worker,
                                MAX
                            )
                            .unwrap_or_else(|_| panic!("native transfer PostAction")),
                        0
                    );
                } else {
                    let publication = frame
                        .publish_material_transfer(&front, settled, MAX)
                        .unwrap()
                        .unwrap();
                    assert_eq!(publication.result.id, id);
                    assert_eq!(publication.result.index, index);
                    assert_eq!(
                        publication.reroute.map(|result| (result.index, result.id)),
                        reroute.map(|event| (index + 1, event.id))
                    );
                }
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(
                    stage.indexed_lifecycle_fields_for_test().2,
                    hot.journal.events.as_slice()
                );
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
            if charge_between_transits {
                let hot_stock = &hot.state.agents[OPERATOR].state.resources;
                assert_eq!(hot_stock.get(ResourceKind::Electricity), 6);
                assert_eq!(hot_stock.get(ResourceKind::Data), 6);
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(
                    &stage.indexed_lifecycle_fields_for_test().0[OPERATOR].resources,
                    hot_stock
                );
            }
        },
    );
}

#[test]
fn dispatched_reroute_matches_first_hot_module_failure_and_aborts_private_prefix() {
    let mut source = fixture();
    missing_post_event(&mut source, "domain.logistics_path_rerouted");
    let target = MaterialLedgerId::site("target");
    source.submit_action(transfer(target.clone(), 100, Some("a-route"), false));
    source.submit_action(transfer(target, 100, Some("a-route"), true));
    let treasury = source.state.resources.clone();
    let retained = source.current_state_root_hash().unwrap();
    let mut hot = source.clone();

    let (owner, ()) = with_frame_owner(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            let cancelled = AtomicBool::new(false);
            let mut worker = worker(&cancelled);
            for ordinal in 0..2 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let body = hot.action_to_event(&front.original).unwrap();
                hot.preflight_domain_event(&body).unwrap();
                hot.install_action_or_factory_event(
                    front.original.id,
                    &front.original.action,
                    body.clone(),
                    Some(CausedBy::Action(front.original.id)),
                )
                .unwrap();
                let reroute = hot
                    .append_logistics_reroute_receipt(&front.original.action, &body)
                    .unwrap();
                assert_eq!(reroute.is_some(), ordinal == 1);
                if reroute.is_none() {
                    let primary = hot.journal.events.last().unwrap().clone();
                    assert_eq!(
                        hot.route_event_to_modules(&primary, &mut NoModuleWorker)
                            .unwrap(),
                        0
                    );
                }

                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("native transfer Rule admission"));
                let mut publication = frame
                    .dispatch_settled_action(&front, &mut Some(settled), MAX)
                    .unwrap()
                    .unwrap();
                let routed = frame.run_settled_pre_post_events(
                    &front,
                    &mut publication,
                    prefix(),
                    &mut worker,
                    MAX,
                );
                let Some(reroute) = reroute else {
                    assert_eq!(
                        routed.unwrap_or_else(|_| panic!("plain transit does not subscribe")),
                        0
                    );
                    continue;
                };
                assert!(matches!(
                    hot.route_event_to_modules(&reroute, &mut NoModuleWorker),
                    Err(WorldError::ModuleCallFailed { .. })
                ));
                let Err(EventRouteFailure::Vm(actual)) = routed else {
                    panic!("the actual reroute must reach the selected missing module artifact");
                };
                assert_eq!(Some(actual.audit.value()), hot.journal.events.last());
                assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                assert!(frame.prefix_state_root(8 << 20).is_err());
            }
        },
    );
    assert!(owner.state().world.journal.events.is_empty());
    assert_eq!(
        owner.state().world.current_state_root_hash().unwrap(),
        retained
    );
}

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
                        assert!(result.is_err());
                        assert_eq!(events.len(), 2);
                        assert!(frame.control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
                        assert!(frame.prefix_state_root(8 << 20).is_err());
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
    assert!(
        rows.charge_route_scan(&mut |_, bytes| {
            short = short.checked_sub(bytes).ok_or(())?;
            Ok::<_, ()>(())
        })
        .is_err()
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
    assert!(
        resolve(rows, &input, |_, bytes| {
            remaining = remaining.checked_sub(bytes).ok_or(())?;
            Ok::<_, ()>(())
        })
        .is_err()
    );
}

pub(super) fn missing_post_event(source: &mut World, label: &str) {
    let manifest = ModuleManifest {
        module_id: "reroute-observer".into(),
        name: "reroute-observer".into(),
        version: "1".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "absent-reroute-observer".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec![label.into()],
            action_kinds: vec![],
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    };
    source
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    source.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
}
