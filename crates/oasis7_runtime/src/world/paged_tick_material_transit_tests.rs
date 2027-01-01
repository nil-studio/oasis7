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
    let original = crate::new_claim_agent_action(OPERATOR, OPERATOR);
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

#[path = "paged_tick_material_transit_reroute_and_escrow_tests.rs"]
mod reroute_and_escrow_tests;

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

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod corridor {
    use super::super::super::build_factory::tests::with_live_owner_frame;
    use super::*;
    use crate::world::paged_actions::tests::Pages;

    const UNSUPPORTED: &str = "phase4 wave2 corridor logistics evidence requires hot settlement";
    const JOB: ActionId = 3;
    type Cancel = Box<dyn FnMut() -> bool>;
    type Frame<'a, 'b, 'c, 'd> = TickFrame<'a, 'b, 'c, 'd, Pages, Pages, Cancel>;

    fn pending(ready_at: WorldTime) -> World {
        let mut source = fixture();
        source.state.pending_material_transits.insert(
            JOB,
            MaterialTransitJobState {
                job_id: JOB,
                requester_agent_id: OPERATOR.into(),
                from_ledger: MaterialLedgerId::site("source"),
                to_ledger: MaterialLedgerId::site("target"),
                kind: "ore".into(),
                amount: 5,
                distance_km: 100,
                loss_bps: 20,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
                path_id: None,
                route_ids: vec![],
                tariff_electricity_total: 0,
                reroute_count: 0,
                ready_at,
            },
        );
        source
    }

    fn events(frame: &Frame<'_, '_, '_, '_>) -> usize {
        frame
            .commands
            .stage
            .as_ref()
            .map_or(0, |stage| stage.private_event_count())
    }

    fn assert_clean(frame: &Frame<'_, '_, '_, '_>, before: usize) {
        assert_eq!(events(frame), before);
        assert!(frame.transit.direct_receipts.is_empty());
        assert!(frame.transit.industry.settlements.is_empty());
        assert!(frame.transit.pending.is_empty());
        assert!(frame.transit.route_reservations.is_empty());
    }

    fn assert_discard_and_retry(
        mut source: World,
        reject: impl Fn(&mut Frame<'_, '_, '_, '_>) -> ActionId,
    ) {
        source
            .enable_phase4_wave2_doctrine_corridor_and_merit()
            .unwrap();
        let root = source.current_state_root_hash().unwrap();
        let journal = source.journal.events.clone();
        let pending = source.state.pending_material_transits.clone();
        let check = |world: &World| {
            assert_eq!(world.current_state_root_hash().unwrap(), root);
            assert_eq!(world.journal.events, journal);
            assert_eq!(world.state.pending_material_transits, pending);
        };
        let run = |frame: &mut Frame<'_, '_, '_, '_>| {
            let id = reject(frame);
            frame.control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
            assert!(frame.prefix_state_root(8 << 20).is_err());
            id
        };
        let (owner, first) = with_frame_owner(source, || false, |frame, _| run(frame));
        check(&owner.state().world);
        let roots = owner.roots().clone();
        // Drop the failed private frame, then use the same indexed owner and mode.
        let (owner, second) = with_live_owner_frame(owner, || false, |frame, _| run(frame));
        assert_eq!(second, first);
        assert_eq!(owner.roots(), &roots);
        check(&owner.state().world);
    }

    fn direct(frame: &mut Frame<'_, '_, '_, '_>, active: bool) -> ActionId {
        let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
        let id = front.original.id;
        let cancelled = AtomicBool::new(false);
        let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
        let treasury = frame.base.state.resources.clone();
        let settled = frame
            .run_and_settle_front_rule(
                &front,
                TickRulePrefix {
                    treasury: &treasury,
                    read_reducer_state: &no_reducer,
                },
                &mut worker(&cancelled),
                &[],
                MAX,
            )
            .unwrap_or_else(|_| panic!("direct transfer Rule admission"));
        let before = events(frame);
        let result = frame.publish_material_transfer(&front, settled, MAX);
        if active {
            let Err(PagedActionError::Unsupported(reason)) = result else {
                panic!("expected direct corridor refusal");
            };
            assert_eq!(reason, UNSUPPORTED);
            assert_clean(frame, before);
        } else {
            assert!(result.unwrap().is_some());
            assert!(frame.transit.direct_receipts.contains_key(&id));
            assert!(events(frame) > before);
            assert!(frame.prefix_state_root(8 << 20).is_ok());
        }
        id
    }

    #[test]
    fn corridor_direct_transfer_rejects_before_publication_on_each_attempt() {
        let mut source = fixture();
        let target = MaterialLedgerId::site("target");
        source.submit_action(transfer(target, 0, None, false));
        with_frame(source.clone(), || false, |frame, _| direct(frame, false));
        assert_discard_and_retry(source, |frame| direct(frame, true));
    }

    #[test]
    fn corridor_due_transit_rejects_before_settlement_on_each_attempt() {
        let cancelled = AtomicBool::new(false);
        let source = pending(1);
        with_frame(
            source.clone(),
            || false,
            |frame, _| {
                let before = events(frame);
                let result = frame.run_due_material_transits(&mut worker(&cancelled), MAX);
                assert!(matches!(result, Ok(1)));
                assert!(frame.transit.industry.settlements.contains_key(&JOB));
                assert_eq!(events(frame), before + 1);
                assert!(frame.prefix_state_root(8 << 20).is_ok());
            },
        );
        assert_discard_and_retry(source, |frame| {
            let before = events(frame);
            let result = frame.run_due_material_transits(&mut worker(&cancelled), MAX);
            let Err(EventRouteFailure::Fatal(error)) = result else {
                panic!("expected fatal corridor refusal");
            };
            assert!(matches!(error, PagedActionError::Unsupported(UNSUPPORTED)));
            assert_clean(frame, before);
            frame.base.state.pending_material_transits[&JOB].job_id
        });
    }

    #[test]
    fn corridor_future_transit_skips_settlement_without_poisoning() {
        let mut source = pending(2);
        source
            .enable_phase4_wave2_doctrine_corridor_and_merit()
            .unwrap();
        with_frame(
            source,
            || false,
            |frame, _| {
                assert_eq!(frame.clock.time(), 1);
                let before = events(frame);
                let root = frame.prefix_state_root(8 << 20).unwrap();
                let cancelled = AtomicBool::new(false);
                let result = frame.run_due_material_transits(&mut worker(&cancelled), MAX);
                assert!(matches!(result, Ok(0)));
                assert_clean(frame, before);
                assert_eq!(&*frame.prefix_state_root(8 << 20).unwrap(), &*root);
            },
        );
    }
}
