//! Actual paid body-batch preparation and Hot-order oracle.
use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::capability_authorization_command_stage::ModuleVmFailureView as _;
use crate::world::paged_actions::tests::no_stop;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use crate::{Action, CausedBy, DomainEvent, MaterialLedgerId, RejectReason, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    ModuleCallFailure, ModuleCallRequest, ModuleKind, ModuleLimits, ModuleManifest, ModuleOutput,
    ModuleRecord, ModuleRegistry, ModuleRole, ModuleSandbox, ModuleSubscription,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::control_page_cbor::{
    ControlPageError, read_action_owner_metadata, read_indexed_action_front,
};
use oasis7_world_state::state::{FactoryProductionState, FactoryState, RecipeJobState};
use oasis7_world_state::{agent_cell::AgentCell, agent_state::AgentState};
use std::{cell::Cell, collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

fn factory(factory_id: &str, durability_ppm: i64) -> FactoryState {
    FactoryState {
        factory_id: factory_id.to_owned(),
        site_id: format!("site-{factory_id}"),
        builder_agent_id: "builder".to_owned(),
        spec: oasis7_wasm_abi::FactoryModuleSpec {
            factory_id: factory_id.to_owned(),
            display_name: "Factory".to_owned(),
            tier: 1,
            tags: Vec::new(),
            build_cost: Vec::new(),
            build_time_ticks: 1,
            base_power_draw: 0,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 1,
        },
        input_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        durability_ppm,
        production: FactoryProductionState::default(),
        site_authority_revision: None,
        site_location_id: None,
        location_anchor_revision: None,
        construction_power_profile_key: None,
        construction_power_profile_revision: None,
        built_at: 0,
    }
}

fn pending_job(factory_id: &str) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id: 7,
        requester_agent_id: "requester".to_owned(),
        factory_id: factory_id.to_owned(),
        recipe_id: "recipe".to_owned(),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: crate::MaterialLedgerId::world(),
        output_ledger: crate::MaterialLedgerId::world(),
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 1,
    }
}

const MAXIMUM: usize = 8 << 20;

fn ready_owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut q = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

macro_rules! prologue_control {
    ($control:ident, $pages:ident, $roots:ident, $poll:expr) => {
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&$pages.memory, &mut q, work(), 1_000_000, $poll).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent($roots.clone()),
            [8; 32],
            &$pages,
            &$pages.memory,
            limits(),
        )
        .unwrap();
        let mut sink = $pages.clone();
        let $control =
            IndexedCommandControl::new(&mut tx, &$pages, &mut sink, &mut ctx, 8192, MAXIMUM)
                .unwrap();
    };
}

fn assert_poisoned<C: FnMut() -> bool>(
    control: &IndexedCommandControl<'_, '_, '_, Pages, Pages, C>,
) {
    control.with_io(|tx, _, _, ctx| {
        assert!(matches!(
            tx.is_staged_branch_v1(),
            Err(ExecutionError::Aborted)
        ));
        assert!(ctx.is_poisoned());
    });
}

fn prologue_world(nonempty: bool) -> World {
    let mut world = World::new();
    world.next_event_id = 41;
    if nonempty {
        world.state.factories = BTreeMap::from([
            ("factory-z".to_owned(), factory("factory-z", 800_000)),
            ("factory-a".to_owned(), factory("factory-a", 800_000)),
        ]);
        world
            .state
            .pending_recipe_jobs
            .insert(7, pending_job("factory-a"));
        world.state.agents.insert(
            "builder".into(),
            AgentCell::new(AgentState::new("builder", GeoPos::new(0, 0, 0)), 0),
        );
        world
            .state
            .material_ledgers
            .remove(&MaterialLedgerId::World);
        world.state.materials.insert("hardware_part".into(), 3);
        world.submit_action(Action::MaintainFactory {
            operator_agent_id: "builder".into(),
            factory_id: "factory-a".into(),
            parts: 1,
        });
    } else {
        world.submit_action(Action::RegisterAgent {
            agent_id: "first".into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    world.submit_action(Action::RegisterAgent {
        agent_id: "second".into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world
}

fn worker(cancelled: &AtomicBool) -> RawCommandWorker<'_> {
    RawCommandWorker {
        executable: WorkerExecutableV1::FixturePath(Path::new("must-not-call-prologue-worker")),
        limits: WorkerLimitsV1 {
            address_space_bytes: MAXIMUM as u64,
            max_request_bytes: 1 << 20,
            max_output_bytes: 1 << 20,
            wall_time_ms: 1_000,
        },
        cancelled,
        maximum_owned: MAXIMUM,
    }
}

struct MustNotCall;

impl ModuleSandbox for MustNotCall {
    fn call(&mut self, _: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        panic!("a missing or unmatched prologue module must not start the worker");
    }
}

#[test]
fn paid_prologue_matches_hot_journal_and_leaves_the_same_original_fifo() {
    // Exercise both existing Hot modes, including legitimate empty wear
    // alongside nonempty FIFO in both. No candidate writes the live owner.
    for (nonempty, with_modules) in [(true, false), (true, true), (false, true)] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let original = prologue_world(nonempty);
        let mut hot = original.clone(); // The paged owner drains the old Hot cache on bootstrap.
        let owner = ready_owner(original, &pages);
        let before = owner.roots().clone();
        hot.state.time += 1;
        if nonempty {
            assert!(matches!(
                hot.action_to_event(hot.pending_actions.front().unwrap())
                    .unwrap(),
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::InsufficientMaterial { available: 0, .. },
                    ..
                })
            ));
        }
        let expected = hot.process_factory_depreciation().unwrap();
        if with_modules {
            for event in &expected {
                assert_eq!(
                    hot.route_event_to_modules(event, &mut MustNotCall).unwrap(),
                    0
                );
            }
        }
        let first = hot.pop_control_action_hot().unwrap();
        let second = hot.pop_control_action_hot().unwrap();
        let original_actions = owner.metadata();
        prologue_control!(control, pages, before, no_stop);
        let cancelled = AtomicBool::new(false);
        let mut worker = worker(&cancelled);
        let route = if with_modules {
            FactoryDepreciationRoute::WithModules(&mut worker)
        } else {
            FactoryDepreciationRoute::Plain
        };
        let phase = TickFrame::begin_before_fifo(&owner, &control, route, MAXIMUM)
            .unwrap_or_else(|_| panic!("paid prologue must reach the real pre-FIFO candidate"));
        let mut frame = phase.into_tick();
        assert_eq!(frame.clock.time(), hot.state.time);
        assert_eq!(expected.len(), if nonempty { 2 } else { 0 });
        if nonempty {
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), expected.len());
            for (index, event) in expected.iter().enumerate() {
                assert_eq!(event.id, 41 + index as u64);
                assert!(event.caused_by.is_none());
                let actual = stage
                    .clone_private_tick_event(&control, index, MAXIMUM)
                    .unwrap();
                assert_eq!(actual.value(), event);
            }
        } else {
            assert!(frame.commands.stage.is_none());
        }
        control.with_io(|tx, source, _, ctx| {
            assert_eq!(
                read_action_owner_metadata(tx, source, ctx).unwrap(),
                original_actions
            );
            let actual = read_indexed_action_front(tx, source, ctx, MAXIMUM)
                .unwrap()
                .unwrap();
            assert_eq!(*actual, first);
        });
        let chosen = frame
            .next_governance_front(MAXIMUM, MAXIMUM)
            .unwrap()
            .unwrap();
        assert_eq!(*chosen.original, first);
        if nonempty {
            let base = frame.base;
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let settled = frame
                .run_and_settle_front_rule(
                    &chosen,
                    TickRulePrefix {
                        treasury: &base.state.resources,
                        read_reducer_state: &no_reducer,
                    },
                    &mut worker,
                    &[],
                    MAXIMUM,
                )
                .unwrap_or_else(|_| panic!("real native FIFO rule admission"));
            let published = frame
                .dispatch_settled_action(&chosen, &mut Some(settled), MAXIMUM)
                .unwrap()
                .unwrap();
            let actual = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .clone_private_tick_event(&control, published.result().index, MAXIMUM)
                .unwrap();
            let result = hot.action_to_event(&first).unwrap();
            assert!(matches!(
                result,
                WorldEventBody::Domain(DomainEvent::FactoryMaintained {
                    durability_ppm: 823_500,
                    consumed_parts: 1,
                    consume_ledger: MaterialLedgerId::World,
                    ..
                })
            ));
            hot.append_action_accepted_event(&first).unwrap();
            hot.append_event(result, Some(CausedBy::Action(first.id)))
                .unwrap();
            assert_eq!(actual.value(), hot.journal.events.last().unwrap());
            control.with_io(|_, _, _, ctx| {
                let ledger = MaterialLedgerId::World;
                assert_eq!(hot.ledger_material_balance(&ledger, "hardware_part"), 2);
                assert_eq!(
                    frame
                        .materials
                        .raw_balance(&ledger, "hardware_part", ctx)
                        .unwrap(),
                    2
                );
                assert_eq!(
                    frame
                        .factories
                        .read("factory-a", ctx)
                        .unwrap()
                        .unwrap()
                        .durability_ppm(),
                    hot.state.factories["factory-a"].durability_ppm
                );
                assert_eq!(
                    owner
                        .state()
                        .world
                        .ledger_material_balance(&ledger, "hardware_part"),
                    0
                );
            });
        }
        assert_eq!(
            *frame.next_front(MAXIMUM).unwrap().unwrap().original,
            second
        );
        assert!(frame.next_front(MAXIMUM).unwrap().is_none());
        assert_eq!(owner.metadata(), original_actions);
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(owner.roots(), &before);
    }
}

#[test]
fn paid_prologue_routes_after_all_originals_and_never_returns_a_failed_phase() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = prologue_world(true);
    let manifest = ModuleManifest {
        module_id: "depreciation-listener".into(),
        name: "depreciation-listener".into(),
        version: "rule-version".into(),
        kind: ModuleKind::Reducer,
        role: ModuleRole::Rule,
        wasm_hash: "missing-prologue-artifact".into(),
        interface_version: "wasm-1".into(),
        exports: vec!["run".into()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["*".into()],
            action_kinds: Vec::new(),
            stage: None,
            filters: None,
        }],
        required_caps: vec![],
        abi_contract: Default::default(),
        artifact_identity: None,
        limits: ModuleLimits::default(),
    };
    world
        .module_registry
        .active
        .insert(manifest.module_id.clone(), manifest.version.clone());
    world.module_registry.records.insert(
        ModuleRegistry::record_key(&manifest.module_id, &manifest.version),
        ModuleRecord {
            manifest,
            registered_at: 0,
            registered_by: "root".into(),
            audit_event_id: None,
        },
    );
    let owner = ready_owner(world, &pages);
    let before = owner.roots().clone();
    let mut hot = owner.state().world.clone();
    hot.state.time += 1;
    let expected = hot.process_factory_depreciation().unwrap();
    assert_eq!(expected.len(), 2);
    assert!(matches!(
        hot.route_event_to_modules(&expected[0], &mut MustNotCall),
        Err(crate::WorldError::ModuleCallFailed { .. })
    ));
    let audit = hot.journal.events.last().unwrap();
    assert!(
        audit.id > expected[1].id,
        "Hot allocates route failure after both originals"
    );
    prologue_control!(control, pages, before, no_stop);
    let cancelled = AtomicBool::new(false);
    let actual = TickFrame::begin_before_fifo(
        &owner,
        &control,
        FactoryDepreciationRoute::WithModules(&mut worker(&cancelled)),
        MAXIMUM,
    );
    let Err(EventRouteFailure::Vm(actual)) = actual else {
        panic!("an actual first-original module refusal must poison the private candidate");
    };
    assert_eq!(actual.audit.value(), audit);
    assert!(actual.audit.uses_budget(&memory));
    let WorldEventBody::ModuleCallFailed(failure) = &audit.body else {
        panic!("Hot module failure audit");
    };
    assert_eq!(actual.error.failure(), failure);
    assert_poisoned(&control);
    assert_eq!(owner.roots(), &before);
    assert_eq!(
        owner.state().world.state.factories["factory-a"].durability_ppm,
        800_000
    );
    assert!(owner.state().world.journal.events.is_empty());
}

#[test]
fn paid_prologue_cannot_reuse_a_transaction_or_accept_a_different_owner_fence() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = ready_owner(prologue_world(false), &pages);
    let mut wrong_world = prologue_world(false);
    wrong_world.submit_action(Action::QueryObservation {
        agent_id: "different".into(),
    });
    let wrong = ready_owner(wrong_world, &pages);
    let before = owner.roots().clone();
    assert_ne!(wrong.roots(), &before);
    for wrong_fence in [false, true] {
        prologue_control!(control, pages, before, no_stop);
        if !wrong_fence {
            let phase = TickFrame::begin_before_fifo(
                &owner,
                &control,
                FactoryDepreciationRoute::Plain,
                MAXIMUM,
            )
            .unwrap_or_else(|_| panic!("the first empty prologue legitimately advances"));
            drop(phase);
        }
        let result = TickFrame::begin_before_fifo(
            if wrong_fence { &wrong } else { &owner },
            &control,
            FactoryDepreciationRoute::Plain,
            MAXIMUM,
        );
        match (wrong_fence, result) {
            (
                true,
                Err(EventRouteFailure::Fatal(PagedActionError::Invalid("tick parent/clock/pool"))),
            ) => {}
            (
                false,
                Err(EventRouteFailure::Fatal(PagedActionError::Execution(
                    ExecutionError::Invalid("WorldEvent counter already claimed"),
                ))),
            ) => {}
            _ => panic!("a wrong fence or second begin may not construct the phase"),
        }
        assert_poisoned(&control);
        assert_eq!(owner.roots(), &before);
    }
}

#[test]
fn paid_prologue_one_byte_short_on_second_wrapped_event_aborts_without_installing() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = prologue_world(true);
    // The second wrapper must exceed the first append's paid material normalization.
    let long = format!("zz-{}", "x".repeat(4_000));
    world.state.factories.remove("factory-z");
    world
        .state
        .factories
        .insert(long.clone(), factory(&long, 800_000));
    let owner = ready_owner(world, &pages);
    let before = owner.roots().clone();
    let mut hot = owner.state().world.clone();
    hot.state.time += 1;
    let events = hot.process_factory_depreciation().unwrap();
    assert_eq!(events.len(), 2);
    let cap = {
        let mut q = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
        ctx.tick_event_retained_allocation(&events[1]).unwrap()
    };
    let short = |error| {
        matches!(
            error,
            PagedActionError::Page(ControlPageError::Value(ValueTreeError::ResourceLimited(
                "typed owned graph allocation"
            ),))
        )
    };
    for (maximum, probe) in [(cap - 1, true), (cap - 1, false), (cap, false)] {
        prologue_control!(control, pages, before, no_stop);
        if probe {
            let mut frame = TickFrame::begin(&owner, &control).unwrap();
            let batch = frame.prepare_factory_depreciation_batch(maximum).unwrap();
            assert_eq!(batch.len(), 2, "both actual bodies were funded");
            let stopped = batch.consume_all(|body| frame.publish_depreciation(body, maximum));
            assert!(short(stopped.unwrap_err()));
            assert_eq!(
                frame.commands.stage.as_ref().unwrap().private_event_count(),
                1
            );
        } else {
            let phase = TickFrame::begin_before_fifo(
                &owner,
                &control,
                FactoryDepreciationRoute::Plain,
                maximum,
            );
            if maximum == cap {
                let frame = phase
                    .unwrap_or_else(|_| panic!("exact second-event cap"))
                    .into_tick();
                assert_eq!(
                    frame.commands.stage.as_ref().unwrap().private_event_count(),
                    2
                );
            } else {
                let Some(EventRouteFailure::Fatal(error)) = phase.err() else {
                    panic!("short cap must not return a continuation");
                };
                assert!(short(error));
            }
        }
        if maximum < cap {
            assert_poisoned(&control);
        }
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(
            owner.state().world.state.factories["factory-a"].durability_ppm,
            800_000
        );
        assert_eq!(
            owner.state().world.state.factories[&long].durability_ppm,
            800_000
        );
        assert_eq!(owner.state().world.state.materials["hardware_part"], 3);
        assert_eq!(owner.roots(), &before);
    }
}

#[test]
fn paid_prologue_stop_on_its_last_poll_prevents_the_fifo_continuation() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = ready_owner(prologue_world(true), &pages);
    let before = owner.roots().clone();
    let last_poll = Cell::new(usize::MAX);
    for stop in [false, true] {
        let polls = Cell::new(0);
        prologue_control!(control, pages, before, || {
            polls.set(polls.get() + 1);
            stop && polls.get() == last_poll.get()
        });
        polls.set(0);
        let phase = TickFrame::begin_before_fifo(
            &owner,
            &control,
            FactoryDepreciationRoute::Plain,
            MAXIMUM,
        );
        if stop {
            let error = phase
                .err()
                .expect("late stop must withhold the continuation");
            assert!(matches!(
                error,
                EventRouteFailure::Fatal(PagedActionError::Page(ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled,
                )))
            ));
            assert_eq!(polls.get(), last_poll.get());
            assert_poisoned(&control);
        } else {
            let phase = phase.unwrap_or_else(|_| panic!("uninterrupted prologue"));
            assert_eq!(
                phase
                    .into_tick()
                    .commands
                    .stage
                    .unwrap()
                    .private_event_count(),
                2
            );
        }
        assert_eq!(owner.roots(), &before);
        assert!(owner.state().world.journal.events.is_empty());
        assert_eq!(
            owner.state().world.state.factories["factory-a"].durability_ppm,
            800_000
        );
        last_poll.set(polls.get());
    }
}

#[test]
fn paid_batch_preserves_sorted_hot_outputs_and_pending_recipe_load() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.state.factories = BTreeMap::from([
        ("factory-a".to_owned(), factory("factory-a", 800_000)),
        ("factory-z".to_owned(), factory("factory-z", 800_000)),
    ]);
    world
        .state
        .pending_recipe_jobs
        .insert(7, pending_job("factory-a"));
    let owner = bootstrap(world, &pages);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    drop(ctx);

    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin"));
    let mut hot = owner.state().world.clone();
    hot.state.time = frame.clock.time();
    let expected: Vec<_> = hot
        .prepare_factory_depreciation_event_bodies_for_test()
        .into_iter()
        .map(|body| match body {
            crate::WorldEventBody::Domain(event) => event,
            other => panic!("unexpected Hot depreciation body: {other:?}"),
        })
        .collect();
    let batch = frame.prepare_factory_depreciation_batch(8 << 20).unwrap();
    assert_eq!(batch.len(), 2);
    let mut actual = Vec::new();
    batch
        .consume_all(|body| {
            match body.value() {
                crate::DomainEvent::FactoryDurabilityChanged {
                    factory_id,
                    previous_durability_ppm,
                    durability_ppm,
                    reason,
                } => actual.push((
                    factory_id.clone(),
                    *previous_durability_ppm,
                    *durability_ppm,
                    reason.clone(),
                )),
                other => panic!("unexpected prepared factory event: {other:?}"),
            }
            assert!(frame.contribute_factory_depreciation_fields(body.value(), 8 << 20)?);
            Ok(())
        })
        .unwrap();

    assert_eq!(
        actual,
        expected
            .into_iter()
            .map(|event| match event {
                crate::DomainEvent::FactoryDurabilityChanged {
                    factory_id,
                    previous_durability_ppm,
                    durability_ppm,
                    reason,
                } => (factory_id, previous_durability_ppm, durability_ppm, reason),
                other => panic!("unexpected Hot depreciation event: {other:?}"),
            })
            .collect::<Vec<_>>()
    );

    assert_eq!(
        actual,
        vec![
            (
                "factory-a".to_owned(),
                800_000,
                798_500,
                "depreciation_tick".to_owned(),
            ),
            (
                "factory-z".to_owned(),
                800_000,
                799_000,
                "depreciation_tick".to_owned(),
            ),
        ]
    );
    assert_eq!(
        control.with_io(|tx, source, _, ctx| {
            oasis7_world_state::control_page_cbor::read_effect_owner_metadata(tx, source, ctx)
                .unwrap()
        }),
        owner.state().effects.unwrap(),
    );
    control.with_io(|_, _, _, ctx| {
        let factory = frame.factories.read("factory-a", ctx).unwrap().unwrap();
        assert_eq!(factory.durability_ppm(), 798_500);
        assert!(frame.materials.projection(ctx).unwrap().is_some());
    });
    assert_eq!(
        owner.state().world.state.factories["factory-a"].durability_ppm,
        800_000
    );
    assert_eq!(
        owner.state().world.state.factories["factory-z"].durability_ppm,
        800_000
    );
}

#[test]
fn eligible_industrial_work_uses_paid_identity_checks_and_latest_factory_durability() {
    use crate::world_rules::tests::industrial_fixture::{
        advance, industrial_fixture, order, reserve,
    };
    let mut world = World::new();
    world.state = industrial_fixture();
    let id = reserve(&mut world.state);
    advance(&mut world.state, &id, 11);
    world.state.time = 12;
    let order = order(&world.state, &id);
    assert_eq!(order.phase, AgentIndustrialPhaseV1::Producing);
    assert!(world.industrial_order_blocker(order, 12).is_none());
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let mut rows = FactoryRows::new(&world, &memory);
    assert!(eligible_manufacturing_order(&world, &rows, order, 12, &mut ctx).unwrap());
    let actual = prepare_batch(&world, &rows, 12, 1 << 20, &mut ctx).unwrap();
    let expected = world.prepare_factory_depreciation_event_bodies_for_test();
    let mut ordinal = 0;
    actual
        .consume_all(|body| {
            assert_eq!(
                expected[ordinal],
                crate::WorldEventBody::Domain(body.value().clone())
            );
            ordinal += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(ordinal, expected.len());
    assert_eq!(ordinal, 1);

    assert!(
        rows.contribute_durability_event(
            &crate::DomainEvent::FactoryDurabilityChanged {
                factory_id: "assembly".into(),
                previous_durability_ppm: world.state.factories["assembly"].durability_ppm,
                durability_ppm: 0,
                reason: "depreciation_tick".into(),
            },
            &mut ctx,
        )
        .unwrap()
    );
    assert!(!eligible_manufacturing_order(&world, &rows, order, 12, &mut ctx).unwrap());
    assert_eq!(
        prepare_batch(&world, &rows, 12, 1 << 20, &mut ctx)
            .unwrap()
            .len(),
        0
    );
    drop(ctx);

    let mut q = quota();
    let mut bounded = work();
    bounded.bytes_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, bounded, 1_000_000, no_stop).unwrap();
    assert!(matches!(
        eligible_manufacturing_order(&world, &rows, order, 12, &mut ctx),
        Err(PagedActionError::Page(_)),
    ));
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn sorted_bodies_keep_outer_key_order_when_embedded_factory_ids_tie() {
    let mut world = World::new();
    world.state.time = 1;
    world.state.factories = BTreeMap::from([
        ("outer-a".into(), factory("z", 700_000)),
        ("outer-b".into(), factory("a", 800_000)),
        ("outer-c".into(), factory("a", 900_000)),
    ]);
    let expected = world.prepare_factory_depreciation_event_bodies_for_test();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut rows = FactoryRows::new(&world, &memory);
    let cancelled = std::cell::Cell::new(false);
    let mut q = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || cancelled.get()).unwrap();
    let mut actual = Vec::new();
    prepare_batch(&world, &rows, 1, 1 << 20, &mut ctx)
        .unwrap()
        .consume_all(|body| {
            actual.push(crate::WorldEventBody::Domain(body.value().clone()));
            assert!(!rows.contribute_durability_event(body.value(), &mut ctx)?);
            Ok(())
        })
        .unwrap();
    assert_eq!(actual, expected);
    let values: Vec<_> = actual
        .iter()
        .map(|event| match event {
            crate::WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged {
                previous_durability_ppm,
                ..
            }) => *previous_durability_ppm,
            _ => panic!("expected depreciation body"),
        })
        .collect();
    assert_eq!(values, [800_000, 900_000, 700_000]);
    let before = memory.used();
    cancelled.set(true);
    assert!(prepare_batch(&world, &rows, 1, 1 << 20, &mut ctx).is_err());
    assert_eq!(memory.used(), before);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_batch_matches_hot_for_spatial_fragment_material_and_active_crisis_wear() {
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, FragmentMaterialKind,
        SiteFragmentEnvironmentBindingV1, SpatialCrisisAnchor,
    };
    use oasis7_agent_api::world_geometry::ChunkCoord;

    let mut world = World::new();
    world.state.time = 10;
    world.state.factories = BTreeMap::from([
        ("f-sil".into(), factory("f-sil", 900_000)),
        ("f-met".into(), factory("f-met", 900_000)),
    ]);
    let chunk_sil = ChunkCoord { x: 0, y: 0, z: 0 };
    let chunk_met = ChunkCoord { x: 4, y: 0, z: 0 };
    world
        .state
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: "site-f-sil".into(),
            location_id: "loc-sil".into(),
            chunk_coord: chunk_sil,
            material: FragmentMaterialKind::Silicate,
            fragment_id: None,
            is_micro_depot: false,
            manifest_version: 1,
        })
        .unwrap();
    world
        .state
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: "site-f-met".into(),
            location_id: "loc-met".into(),
            chunk_coord: chunk_met,
            material: FragmentMaterialKind::Metal,
            fragment_id: None,
            is_micro_depot: false,
            manifest_version: 1,
        })
        .unwrap();
    let crisis = CrisisInstanceV2::new_checked(
        "crisis-met-wear",
        "radiation_flare",
        2,
        SpatialCrisisAnchor::Chunk(chunk_met),
        6,
        2,
        10,
        15,
        CrisisRuleModifier {
            route_loss_multiplier_bps: 10_000,
            route_loss_surcharge_bps_per_km: 0,
            power_attenuation_bps: 0,
            ambient_wear_multiplier_bps: 20_000,
        },
        6,
    )
    .unwrap();
    world.state.register_spatial_crisis_v2(crisis, 6).unwrap();

    let expected = world.prepare_factory_depreciation_event_bodies_for_test();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut rows = FactoryRows::new(&world, &memory);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, no_stop).unwrap();
    let mut actual = Vec::new();
    prepare_batch(&world, &rows, 10, 1 << 20, &mut ctx)
        .unwrap()
        .consume_all(|body| {
            actual.push(crate::WorldEventBody::Domain(body.value().clone()));
            let _ = rows.contribute_durability_event(body.value(), &mut ctx)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(
        actual,
        vec![
            crate::WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged {
                factory_id: "f-met".into(),
                previous_durability_ppm: 900_000,
                durability_ppm: 894_000,
                reason: "depreciation_tick".into(),
            }),
            crate::WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged {
                factory_id: "f-sil".into(),
                previous_durability_ppm: 900_000,
                durability_ppm: 899_000,
                reason: "depreciation_tick".into(),
            }),
        ]
    );
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paged_prologue_power_plant_credits_owner_electricity_and_debits_fuel_matching_hot() {
    use oasis7_agent_api::world_action::ResourceKind;
    use oasis7_agent_api::world_quote::{
        DEFAULT_SITE_RADIATION_POWER_MK1, DEFAULT_SITE_THERMAL_POWER_MK1,
        FACTORY_KIND_RADIATION_POWER_MK1, FACTORY_KIND_THERMAL_POWER_MK1, progression_factory_spec,
    };

    for initial_fuel in [1_i64, 0_i64] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let mut world = World::new();
        let mut builder_cell = AgentCell::new(
            AgentState::new(
                "builder".to_owned(),
                GeoPos {
                    x_cm: 0,
                    y_cm: 0,
                    z_cm: 0,
                },
            ),
            0,
        );
        builder_cell
            .state
            .resources
            .set(ResourceKind::Electricity, 5)
            .unwrap();
        world
            .state
            .agents
            .insert("builder".to_owned(), builder_cell);

        let mut rad_factory = factory(FACTORY_KIND_RADIATION_POWER_MK1, 1_000_000);
        rad_factory.site_id = DEFAULT_SITE_RADIATION_POWER_MK1.to_owned();
        rad_factory.spec = progression_factory_spec(
            FACTORY_KIND_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
        )
        .unwrap();
        rad_factory.input_ledger = MaterialLedgerId::site(DEFAULT_SITE_RADIATION_POWER_MK1);
        rad_factory.output_ledger = MaterialLedgerId::site(DEFAULT_SITE_RADIATION_POWER_MK1);

        let mut thermal_factory = factory(FACTORY_KIND_THERMAL_POWER_MK1, 1_000_000);
        thermal_factory.site_id = DEFAULT_SITE_THERMAL_POWER_MK1.to_owned();
        thermal_factory.spec = progression_factory_spec(
            FACTORY_KIND_THERMAL_POWER_MK1,
            FACTORY_KIND_THERMAL_POWER_MK1,
        )
        .unwrap();
        thermal_factory.input_ledger = MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1);
        thermal_factory.output_ledger = MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1);

        world
            .state
            .factories
            .insert(FACTORY_KIND_RADIATION_POWER_MK1.to_owned(), rad_factory);
        world
            .state
            .factories
            .insert(FACTORY_KIND_THERMAL_POWER_MK1.to_owned(), thermal_factory);
        if initial_fuel > 0 {
            world.state.material_ledgers.insert(
                MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1),
                BTreeMap::from([("carbon_fuel".to_owned(), initial_fuel)]),
            );
        }

        let mut hot = world.clone();
        let owner = ready_owner(world, &pages);
        let before = owner.roots().clone();
        hot.state.time += 1;
        let expected_events = hot.process_factory_depreciation().unwrap();
        assert_eq!(expected_events.len(), 2);
        let expected_electricity = if initial_fuel > 0 {
            5 + 12 + 24
        } else {
            5 + 12
        };
        assert_eq!(
            hot.state.agents["builder"]
                .state
                .resources
                .get(ResourceKind::Electricity),
            expected_electricity
        );

        prologue_control!(control, pages, before, no_stop);
        let phase = TickFrame::begin_before_fifo(
            &owner,
            &control,
            FactoryDepreciationRoute::Plain,
            MAXIMUM,
        )
        .unwrap_or_else(|_| panic!("power plant depreciation prologue must succeed"));
        let frame = phase.into_tick();
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), expected_events.len());
        for (index, event) in expected_events.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(&control, index, MAXIMUM)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        control.with_io(|_, _, _, ctx| {
            let thermal_ledger = MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1);
            assert_eq!(
                stage.supply_power("builder", ctx).unwrap(),
                Some(expected_electricity)
            );
            assert_eq!(
                frame
                    .agents
                    .latest_actor_stock("builder", ResourceKind::Electricity, ctx)
                    .unwrap(),
                Some(expected_electricity)
            );
            assert_eq!(
                frame
                    .materials
                    .build_balance(&thermal_ledger, "carbon_fuel", ctx)
                    .unwrap(),
                hot.ledger_material_balance(&thermal_ledger, "carbon_fuel")
            );
        });
    }
}
