use super::*;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{CausedBy, DomainEvent, ModuleRegistry, WorldError};
use oasis7_agent_api::world_action::{GeoPos, ModuleInstallTarget};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::{control_page_cbor::ControlPageContext, state::ModuleInstanceState};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MEMORY_LIMIT: usize = 256 << 20;

struct Fixture {
    memory: MemoryBudget,
    pages: Pages,
    owner: PagedActionWorld<Pages>,
}

fn fixture(world: World) -> Fixture {
    let memory = MemoryBudget::new(MEMORY_LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let owner = bootstrap(world, &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap();
    Fixture {
        memory,
        pages,
        owner,
    }
}

fn latest_m1_sources() -> (
    ModuleRegistry,
    BTreeMap<String, ModuleInstanceState>,
    BTreeMap<String, ModuleInstallTarget>,
) {
    let registry = ModuleRegistry::default();
    let instances = BTreeMap::from([(
        "latest-instance".into(),
        ModuleInstanceState {
            instance_id: "latest-instance".into(),
            module_id: crate::M1_STORAGE_POWER_MODULE_ID.into(),
            module_version: crate::M1_STORAGE_POWER_MODULE_VERSION.into(),
            wasm_hash: "m1-hash".into(),
            owner_agent_id: "owner".into(),
            install_target: ModuleInstallTarget::SelfAgent,
            active: true,
            installed_at: 0,
        },
    )]);
    (registry, instances, BTreeMap::new())
}

fn moved_event() -> WorldEvent {
    WorldEvent {
        id: 41,
        time: 7,
        caused_by: Some(CausedBy::Action(9)),
        body: WorldEventBody::Domain(DomainEvent::AgentMoved {
            agent_id: "moved".into(),
            from: GeoPos::new(0, 0, 0),
            to: GeoPos::new(1, 0, 0),
        }),
    }
}

fn indexed_control<'a, 'tx, 'ctx, C: FnMut() -> bool>(
    fixture: &'a Fixture,
    ctx: &'a mut ControlPageContext<'ctx, C>,
    tx: &'a mut ExecutionTransaction<'tx, Pages>,
    sink: &'a mut Pages,
) -> IndexedCommandControl<'a, 'tx, 'ctx, Pages, Pages, C> {
    IndexedCommandControl::new(tx, &fixture.pages, sink, ctx, 8192, 8 << 20).unwrap()
}

#[test]
fn era_zero_short_circuits_before_sources_or_cancelled_control_are_consulted() {
    let mut world = World::new();
    world.next_event_id_era = 0;
    let fixture = fixture(world);
    let memory = fixture.memory.clone();
    let mut io = quota();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_ctx = Arc::clone(&cancelled);
    let mut ctx = ControlPageContext::new(&fixture.memory, &mut io, work(), 1_000_000, move || {
        cancelled_ctx.load(Ordering::SeqCst)
    })
    .unwrap();
    let base = parent(fixture.owner.roots().clone());
    let mut tx =
        ExecutionTransaction::begin(base, [8; 32], &fixture.pages, &fixture.memory, limits())
            .unwrap();
    let mut sink = fixture.pages.clone();
    let control = indexed_control(&fixture, &mut ctx, &mut tx, &mut sink);
    let stage = TrustedCommandStage::new_indexed(&fixture.owner.state().world, &control).unwrap();
    let (registry, instances, installed_targets) = latest_m1_sources();
    let sources = ModuleSelectionSources {
        registry: &registry,
        instances: &instances,
        installed_targets: &installed_targets,
    };
    cancelled.store(true, Ordering::SeqCst);

    assert!(precheck_m1_storage_movement_era(&stage, &control, &moved_event(), sources).is_ok());
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));

    drop(stage);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(sink);
    drop(fixture);
    assert_eq!(memory.used(), 0);
}

#[test]
fn non_move_domain_event_does_not_run_the_m1_movement_precheck() {
    let mut world = World::new();
    world.next_event_id_era = 4;
    let fixture = fixture(world);
    let memory = fixture.memory.clone();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&fixture.memory, &mut io, work(), 1_000_000, || false).unwrap();
    let base = parent(fixture.owner.roots().clone());
    let mut tx =
        ExecutionTransaction::begin(base, [8; 32], &fixture.pages, &fixture.memory, limits())
            .unwrap();
    let mut sink = fixture.pages.clone();
    let control = indexed_control(&fixture, &mut ctx, &mut tx, &mut sink);
    let stage = TrustedCommandStage::new_indexed(&fixture.owner.state().world, &control).unwrap();
    let (registry, instances, installed_targets) = latest_m1_sources();
    let sources = ModuleSelectionSources {
        registry: &registry,
        instances: &instances,
        installed_targets: &installed_targets,
    };
    let event = WorldEvent {
        id: 1,
        time: 7,
        caused_by: None,
        body: WorldEventBody::Domain(DomainEvent::DataCollected {
            collector_agent_id: "collector".into(),
            electricity_cost: 1,
            data_amount: 2,
        }),
    };

    assert!(precheck_m1_storage_movement_era(&stage, &control, &event, sources).is_ok());
    assert!(!control.with_io(|_, _, _, ctx| ctx.is_poisoned()));

    drop(stage);
    drop(control);
    drop(tx);
    drop(ctx);
    drop(sink);
    drop(fixture);
    assert_eq!(memory.used(), 0);
}

#[test]
fn moved_event_uses_the_latest_stage_era_and_explicit_selection_sources() {
    let mut world = World::new();
    world.next_event_id = u64::MAX;
    world.next_event_id_era = 0;
    let fixture = fixture(world);
    let memory = fixture.memory.clone();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&fixture.memory, &mut io, work(), 1_000_000, || false).unwrap();
    let base = parent(fixture.owner.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx =
        ExecutionTransaction::begin(base, [8; 32], &fixture.pages, &fixture.memory, limits())
            .unwrap();
    let mut sink = fixture.pages.clone();
    let control = indexed_control(&fixture, &mut ctx, &mut tx, &mut sink);
    let mut stage =
        TrustedCommandStage::new_indexed(&fixture.owner.state().world, &control).unwrap();
    assert_eq!(stage.event_era_for_publish(), 0);
    stage
        .append_event(WorldEventBody::Domain(
            DomainEvent::ModuleTickScheduleUpdated {
                instance_id: "prior-schedule-row".into(),
                next_tick: None,
            },
        ))
        .unwrap();
    assert_eq!(stage.event_era_for_publish(), 1);
    let head_before = stage.current_head();
    let (registry, instances, installed_targets) = latest_m1_sources();
    let sources = ModuleSelectionSources {
        registry: &registry,
        instances: &instances,
        installed_targets: &installed_targets,
    };
    let event = moved_event();

    let error = precheck_m1_storage_movement_era(&stage, &control, &event, sources)
        .expect_err("active M1 v2 must reject nonzero Stage event era");
    assert!(matches!(
        &error,
        PagedActionError::Effects(failure)
            if matches!(failure.world_error(), Some(WorldError::ModuleChangeInvalid { reason })
                if reason == M1_STORAGE_MOVEMENT_ERA_REASON)
    ));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(stage.current_head(), head_before);
    assert_eq!(stage.event_era_for_publish(), 1);
    drop(stage);
    drop(control);
    let guard = tx.guard();
    assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());

    drop(guard);
    drop(error);
    drop(ctx);
    drop(sink);
    drop(fixture);
    assert_eq!(memory.used(), 0);
}

#[test]
fn cancellation_during_indexed_precheck_poison_latches_the_real_transaction_and_context() {
    let mut world = World::new();
    world.next_event_id_era = 1;
    let fixture = fixture(world);
    let memory = fixture.memory.clone();
    let mut io = quota();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_ctx = Arc::clone(&cancelled);
    let mut ctx = ControlPageContext::new(&fixture.memory, &mut io, work(), 1_000_000, move || {
        cancelled_ctx.load(Ordering::SeqCst)
    })
    .unwrap();
    let base = parent(fixture.owner.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx =
        ExecutionTransaction::begin(base, [8; 32], &fixture.pages, &fixture.memory, limits())
            .unwrap();
    let mut sink = fixture.pages.clone();
    let control = indexed_control(&fixture, &mut ctx, &mut tx, &mut sink);
    let stage = TrustedCommandStage::new_indexed(&fixture.owner.state().world, &control).unwrap();
    let (registry, instances, installed_targets) = latest_m1_sources();
    let sources = ModuleSelectionSources {
        registry: &registry,
        instances: &instances,
        installed_targets: &installed_targets,
    };
    cancelled.store(true, Ordering::SeqCst);

    let error = precheck_m1_storage_movement_era(&stage, &control, &moved_event(), sources)
        .expect_err("cancelled indexed control must stop M1 precheck");
    assert!(matches!(error, PagedActionError::Page(_)));
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(stage);
    drop(control);
    let guard = tx.guard();
    assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());

    drop(guard);
    drop(error);
    drop(ctx);
    drop(sink);
    drop(fixture);
    assert_eq!(memory.used(), 0);
}

#[test]
fn error_graph_memory_failure_is_paid_and_latches_before_return() {
    let mut world = World::new();
    world.next_event_id_era = 1;
    let fixture = fixture(world);
    let memory = fixture.memory.clone();
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&fixture.memory, &mut io, work(), 1_000_000, || false).unwrap();
    let base = parent(fixture.owner.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx =
        ExecutionTransaction::begin(base, [8; 32], &fixture.pages, &fixture.memory, limits())
            .unwrap();
    let mut sink = fixture.pages.clone();
    let control = indexed_control(&fixture, &mut ctx, &mut tx, &mut sink);
    let stage = TrustedCommandStage::new_indexed(&fixture.owner.state().world, &control).unwrap();
    let (registry, instances, installed_targets) = latest_m1_sources();
    let sources = ModuleSelectionSources {
        registry: &registry,
        instances: &instances,
        installed_targets: &installed_targets,
    };
    let event = moved_event();
    let needed = std::mem::size_of::<WorldError>() + M1_STORAGE_MOVEMENT_ERA_REASON.len();
    let available = needed - 1;
    let used = fixture.memory.used();
    let blocker = fixture
        .memory
        .reserve(MEMORY_LIMIT - used - available, MemoryClass::Ordinary)
        .unwrap();

    let error = precheck_m1_storage_movement_era(&stage, &control, &event, sources)
        .expect_err("error owner must fail before its allocation is made");
    assert!(
        matches!(
            error,
            PagedActionError::Execution(ExecutionError::Memory(_))
        ),
        "{error:?}"
    );
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(stage);
    drop(control);
    let guard = tx.guard();
    assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());

    drop(guard);
    drop(error);
    drop(blocker);
    drop(ctx);
    drop(sink);
    drop(fixture);
    assert_eq!(memory.used(), 0);
}
