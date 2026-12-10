use super::super::rule_frame::TickRulePrefix;
use super::*;
use crate::agent_cell::AgentCell;
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, RawCommandWorker,
};
use crate::world::paged_actions::PagedActionWorld;
use crate::world::paged_actions::tests::{Pages, limits, pages, parent, quota, work};
use crate::{RejectReason, WorldEventBody};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_formal_protocol::incremental_execution::{ExecutionTransaction, RootSetV1};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{FactoryModuleSpec, FactoryProfileV1, MaterialStack};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::{
    agent_state::AgentState,
    state::{
        AgentLocationAuthorityV1, FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1,
        FactorySiteAuthorityV1, LocationAnchorV1,
    },
};
use std::{
    cell::Cell,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const BUILDER: &str = "build-actor";
const SITE: &str = "build-site";
const PLACE: &str = "build-location";
const MAXIMUM: usize = 1 << 20;
pub(in super::super) const POOL_SIZE: usize = 256 << 20;

fn action(factory: &str) -> Action {
    Action::BuildFactory {
        builder_agent_id: BUILDER.into(),
        site_id: SITE.into(),
        spec: FactoryModuleSpec {
            factory_id: factory.into(),
            display_name: factory.into(),
            tier: 1,
            tags: Vec::new(),
            build_cost: vec![MaterialStack::new("ore", 2), MaterialStack::new("ore", 3)],
            build_time_ticks: 3,
            base_power_draw: 1,
            recipe_slots: 2,
            throughput_bps: 10_000,
            maintenance_per_tick: 0,
        },
    }
}

fn actor_ledger() -> MaterialLedgerId {
    MaterialLedgerId::agent(BUILDER)
}

fn world(factories: &[&str]) -> World {
    let mut world = World::new();
    world.state.agents.insert(
        BUILDER.into(),
        AgentCell::new(AgentState::new(BUILDER, GeoPos::new(0, 0, 0)), 0),
    );
    world.state.resources.insert(ResourceKind::Electricity, 900);
    world.state.materials.insert("ore".into(), 100);
    world
        .state
        .material_ledgers
        .insert(actor_ledger(), BTreeMap::from([("ore".into(), 7)]));
    world.state.factory_site_authorities.insert(
        SITE.into(),
        FactorySiteAuthorityV1 {
            site_id: SITE.into(),
            location_id: PLACE.into(),
            owner_agent_id: BUILDER.into(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        },
    );
    world.state.agent_location_authorities.insert(
        BUILDER.into(),
        AgentLocationAuthorityV1 {
            agent_id: BUILDER.into(),
            location_id: PLACE.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    world.state.location_anchors.insert(
        PLACE.into(),
        LocationAnchorV1 {
            location_id: PLACE.into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    for &factory in factories {
        world.state.factory_profiles.insert(
            factory.into(),
            FactoryProfileV1 {
                factory_id: factory.into(),
                tier: 1,
                recipe_slots: 2,
                tags: Vec::new(),
            },
        );
        world.state.factory_construction_power_profiles.insert(
            factory.into(),
            FactoryConstructionPowerProfileV1 {
                factory_id: factory.into(),
                factory_kind: "test".into(),
                source_module_id: None,
                electricity_amount: 3,
                mode: FactoryConstructionPowerMode::StartOnlySink,
                authority_revision: 1,
                active: true,
            },
        );
        world.submit_action(action(factory));
    }
    world
}

pub(in super::super) fn with_frame<C: FnMut() -> bool, T>(
    world: World,
    cancelled: C,
    run: impl FnOnce(&mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>, &MemoryBudget) -> T,
) -> T {
    with_frame_owner(world, cancelled, run).1
}

pub(in super::super) fn with_frame_owner<C: FnMut() -> bool, T>(
    world: World,
    cancelled: C,
    run: impl FnOnce(&mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>, &MemoryBudget) -> T,
) -> (PagedActionWorld<Pages>, T) {
    let memory = MemoryBudget::new(POOL_SIZE, 0).unwrap();
    let pages = pages(&memory);
    let mut sink = pages.clone();
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut roots = RootSetV1::empty("owner".into(), [9; 32]).unwrap();
        roots.simulation_tick = world.state.time;
        PagedActionWorld::bootstrap(
            Box::new(world),
            &roots,
            Arc::new(pages.clone()),
            &mut sink,
            &mut ctx,
        )
        .map_err(|(_, error)| error)
        .unwrap()
    };
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut sink, &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    with_live_owner_frame(owner, cancelled, run)
}

pub(in super::super) fn with_live_owner_frame<C: FnMut() -> bool, T>(
    owner: PagedActionWorld<Pages>,
    cancelled: C,
    run: impl FnOnce(&mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>, &MemoryBudget) -> T,
) -> (PagedActionWorld<Pages>, T) {
    let memory = owner.state().memory.clone();
    let pages = owner.state().source.clone();
    let mut sink = (*pages).clone();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancelled).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &*pages,
        &memory,
        limits(),
    )
    .unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &*pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    let result = run(&mut frame, &memory);
    drop(frame);
    (owner, result)
}

fn environment(
    memory: &MemoryBudget,
    electricity: i64,
) -> ReservedValue<BuildEnvironment<'static>> {
    memory
        .reserve(size_of::<BuildEnvironment<'_>>(), MemoryClass::Ordinary)
        .unwrap()
        .retain(BuildEnvironment {
            builder: BUILDER,
            electricity,
        })
}

#[test]
fn accepted_build_matches_hot_and_feeds_next_power_material_and_identity_reads() {
    let world = world(&["first", "second", "first"]);
    let mut hot = world.clone();
    hot.state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 3)
        .unwrap();
    with_frame(
        world,
        || false,
        |frame, memory| {
            hot.state.time = frame.clock.time();
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let before = memory.used();
            let discarded = frame
                .contribute_build_factory(
                    &front,
                    Some(environment(memory, 3)),
                    MAXIMUM,
                    |body, _| {
                        assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                        Ok(false)
                    },
                )
                .unwrap();
            assert!(discarded.is_none());
            assert_eq!(memory.used(), before);
            let accepted = frame
                .contribute_build_factory(&front, Some(environment(memory, 3)), MAXIMUM, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(accepted.value().clone()));
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.materials.build_balance(&actor_ledger(), "ore", ctx)?,
                        2
                    );
                    assert_eq!(
                        frame
                            .materials
                            .build_balance(&MaterialLedgerId::World, "ore", ctx)?,
                        100
                    );
                    assert_eq!(frame.agents.build_actor_electricity(BUILDER, ctx)?, 0);
                    assert_eq!(
                        frame.agents.read(BUILDER, ctx)?.unwrap().last_active(),
                        frame.clock.time()
                    );
                    assert_eq!(
                        frame
                            .pending_builds
                            .get(front.original.id, ctx)?
                            .unwrap()
                            .spec
                            .factory_id,
                        "first"
                    );
                    Ok(())
                })
                .unwrap();
            assert!(
                frame
                    .agents
                    .projection_base()
                    .state
                    .pending_factory_builds
                    .is_empty()
            );
            let second = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let power = frame
                .contribute_build_factory(&second, None, MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                power.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::InsufficientResource { available: 0, .. },
                    ..
                }
            ));
            let material = frame
                .contribute_build_factory(&second, Some(environment(memory, 3)), MAXIMUM, |_, _| {
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            assert!(matches!(
                material.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::InsufficientMaterial {
                        requested: 5,
                        available: 2,
                        ..
                    },
                    ..
                }
            ));
            let duplicate = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let duplicate = frame
                .contribute_build_factory(&duplicate, None, MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                duplicate.value(),
                DomainEvent::ActionRejected {
                    reason: RejectReason::RuleDenied { .. },
                    ..
                }
            ));
            assert_eq!(frame.pending_builds.jobs.len(), 1);
        },
    );
}

#[test]
fn admission_and_last_cancellation_do_not_leave_child_writes() {
    let cancelled = Cell::new(false);
    with_frame(
        world(&["first"]),
        || cancelled.get(),
        |frame, memory| {
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let before = memory.used();
            let result = frame.contribute_build_factory(
                &front,
                Some(environment(memory, 3)),
                MAXIMUM,
                |body, _| {
                    assert!(matches!(
                        body.value(),
                        DomainEvent::FactoryBuildStarted { .. }
                    ));
                    cancelled.set(true);
                    Ok(true)
                },
            );
            assert!(result.is_err());
            assert_eq!(memory.used(), before);
            assert!(frame.pending_builds.jobs.is_empty());
            let mut io = quota();
            let mut inspect =
                ControlPageContext::new(memory, &mut io, work(), 1_000_000, || false).unwrap();
            assert_eq!(
                frame
                    .agents
                    .build_actor_electricity(BUILDER, &mut inspect)
                    .unwrap(),
                0
            );
            assert_eq!(
                frame
                    .materials
                    .build_balance(&actor_ledger(), "ore", &mut inspect)
                    .unwrap(),
                7
            );
            assert_eq!(
                frame
                    .materials
                    .build_balance(&MaterialLedgerId::World, "ore", &mut inspect)
                    .unwrap(),
                100
            );
        },
    );
}

#[test]
fn nested_child_funding_succeeds_exactly_and_one_short_never_reaches_gate() {
    let run = |available: Option<usize>| {
        with_frame(
            world(&["first"]),
            || false,
            |frame, memory| {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let env = environment(memory, 3);
                let filler = available.map(|n| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - n, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut needed = 0;
                let result =
                    frame.contribute_build_factory(&front, Some(env), MAXIMUM, |event, ctx| {
                        assert!(matches!(
                            event.value(),
                            DomainEvent::FactoryBuildStarted { .. }
                        ));
                        needed = ctx.memory_budget().used() - before;
                        Ok(false)
                    });
                assert_eq!(memory.used(), before - size_of::<BuildEnvironment<'_>>());
                assert!(frame.pending_builds.jobs.is_empty());
                drop(filler);
                (result.is_ok(), needed)
            },
        )
    };
    let (ok, at_gate) = run(None);
    assert!(ok && at_gate > 1);
    // The borrowed replay plan also funds the aggregate map while all
    // detached writes are constructed. It releases that scratch before the gate.
    let scratch = requested_btree_bytes::<&str, i64>(2).unwrap();
    let peak = at_gate + scratch;
    assert_eq!(run(Some(peak)), (true, at_gate));
    assert_eq!(run(Some(peak - 1)), (false, 0));
}

#[test]
fn action_admission_can_succeed_before_exact_paid_replay_rejection() {
    let mut world = world(&["first"]);
    let id = world.pending_actions.front().unwrap().id;
    world.state.settled_factory_build_ids.insert(id);
    with_frame(
        world,
        || false,
        |frame, memory| {
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let before = memory.used();
            let result = frame.contribute_build_factory(
                &front,
                Some(environment(memory, 3)),
                MAXIMUM,
                |_, _| panic!("invalid replay cannot reach the acceptance gate"),
            );
            let Err(PagedActionError::Effects(failure)) = result else {
                panic!("expected funded replay error");
            };
            let expected = format!("factory build job already settled or pending: job_id={id}");
            assert!(
                matches!(failure.world_error(), Some(crate::WorldError::ResourceBalanceInvalid { reason }) if reason == &expected)
            );
            assert!(memory.used() > before);
            assert!(frame.pending_builds.jobs.is_empty());
            drop(failure);
            assert_eq!(memory.used(), before);
        },
    );
}

#[test]
fn actual_selected_build_journal_and_latest_queue_match_hot() {
    let mut source = world(&["first", "second"]);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 3)
        .unwrap();
    source.pending_actions[0].action = Action::MoveAgent {
        agent_id: BUILDER.into(),
        to: GeoPos::new(2, 0, 0),
    };
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            for index in 0..2 {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                let settled = if index == 0 {
                    frame
                        .settle_rule_override_for_test(&front, action("first"), &treasury, MAXIMUM)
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
                            MAXIMUM,
                        )
                        .unwrap_or_else(|_| panic!("native Factory build Rule admission"))
                };
                let envelope = frame.admitted_rule_action(&front, &settled).unwrap();
                if index == 0 {
                    hot.record_action_override(
                        crate::ActionOverrideRecord {
                            action_id: front.original.id,
                            original_action: front.original.action.clone(),
                            override_action: action("first"),
                        },
                        Some(crate::CausedBy::Action(front.original.id)),
                    )
                    .unwrap();
                }
                let expected = hot.action_to_event(envelope).unwrap();
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let id = hot
                    .append_event(expected, Some(crate::CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let published = frame
                    .dispatch_settled_action(&front, &mut pending, MAXIMUM)
                    .unwrap()
                    .unwrap();
                assert!(pending.is_none());
                let actual = published.result();
                assert_eq!(actual.id, id);
                {
                    let stage = frame.commands.stage.as_ref().unwrap();
                    let events = stage.indexed_lifecycle_fields_for_test().2;
                    assert_eq!(events[actual.index].id, id);
                    assert_eq!(events, hot.journal.events.as_slice());
                }
                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame.pending_builds.get(front.original.id, ctx)?,
                            hot.state.pending_factory_builds.get(&front.original.id)
                        );
                        assert_eq!(
                            frame.materials.raw_balance(&actor_ledger(), "ore", ctx)?,
                            hot.ledger_material_balance(&actor_ledger(), "ore")
                        );
                        assert_eq!(
                            frame.agents.build_actor_electricity(BUILDER, ctx)?,
                            hot.state.agents[BUILDER]
                                .state
                                .resources
                                .get(ResourceKind::Electricity)
                        );
                        Ok(())
                    })
                    .unwrap();
            }
            assert_eq!(hot.state.pending_factory_builds.len(), 1);
        },
    );
}

#[test]
fn paid_build_starts_hash_retained_and_selected_pending_jobs_in_native_order() {
    let mut source = world(&["lower", "retained", "upper"]);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 30)
        .unwrap();
    source
        .state
        .material_ledgers
        .get_mut(&actor_ledger())
        .unwrap()
        .insert("ore".into(), 30);

    let mut retained = source.pending_actions.remove(1).unwrap();
    retained.id = 6;
    source.pending_actions[0].id = 2;
    source.pending_actions[1].id = 10;
    source.next_action_id = 11;
    let retained_event = source.action_to_event(&retained).unwrap();
    assert!(matches!(
        retained_event,
        WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { job_id: 6, .. })
    ));
    source
        .append_event(retained_event, Some(crate::CausedBy::Action(6)))
        .unwrap();

    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            for job_id in [2, 10] {
                let front = frame
                    .next_governance_front(MAXIMUM, MAXIMUM)
                    .unwrap()
                    .unwrap();
                assert_eq!(front.original.id, job_id);
                let settled = frame
                    .run_and_settle_front_rule(
                        &front,
                        TickRulePrefix {
                            treasury: &treasury,
                            read_reducer_state: &no_reducer,
                        },
                        &mut worker,
                        &[],
                        MAXIMUM,
                    )
                    .unwrap_or_else(|_| panic!("native Factory rule selection"));
                let expected = hot
                    .action_to_event(frame.admitted_rule_action(&front, &settled).unwrap())
                    .unwrap();
                assert!(matches!(
                    expected,
                    WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { job_id: selected, .. })
                        if selected == job_id
                ));
                let expected_id = hot
                    .append_event(expected, Some(crate::CausedBy::Action(job_id)))
                    .unwrap();
                let mut settled = Some(settled);
                let result = frame
                    .dispatch_settled_action(&front, &mut settled, MAXIMUM)
                    .unwrap()
                    .expect("published native build start");
                assert_eq!(result.result().id, expected_id);
                assert!(settled.is_none());
                assert_eq!(
                    &*frame.prefix_state_root(MAXIMUM).unwrap(),
                    &hot.current_state_root_hash().unwrap(),
                    "pending ID {job_id}, including simultaneous Actor activity, mailbox, power and material writes"
                );
            }
            assert_eq!(
                hot.state
                    .pending_factory_builds
                    .keys()
                    .copied()
                    .collect::<Vec<_>>(),
                [2, 6, 10]
            );
            assert_eq!(
                frame
                    .base
                    .state
                    .pending_factory_builds
                    .keys()
                    .copied()
                    .collect::<Vec<_>>(),
                [6]
            );
            assert!(frame.base.state.factories.is_empty());
        },
    );
}

#[test]
fn completed_factory_candidate_waits_for_the_saturating_ready_tick() {
    let mut source = world(&["latest-completion"]);
    source.state.time = u64::MAX - 2;
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 30)
        .unwrap();
    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    let job_id = with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            assert_eq!(now, u64::MAX - 1);
            hot.state.time = now;
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let job_id = front.original.id;
            assert!(
                frame
                    .prepare_factory_built(job_id, MAXIMUM)
                    .unwrap()
                    .is_none()
            );
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-build-rule-module")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAXIMUM as u64,
                    max_request_bytes: MAXIMUM as u64,
                    max_output_bytes: MAXIMUM as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAXIMUM,
            };
            let settled = frame
                .run_and_settle_front_rule(
                    &front,
                    TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &no_reducer,
                    },
                    &mut worker,
                    &[],
                    MAXIMUM,
                )
                .unwrap_or_else(|_| panic!("native Factory rule selection"));
            let started = hot
                .action_to_event(frame.admitted_rule_action(&front, &settled).unwrap())
                .unwrap();
            assert!(matches!(
                started,
                WorldEventBody::Domain(DomainEvent::FactoryBuildStarted {
                    ready_at: u64::MAX,
                    ..
                })
            ));
            assert_eq!(hot.pending_actions.pop_front().unwrap().id, job_id);
            hot.append_event(started, Some(crate::CausedBy::Action(job_id)))
                .unwrap();
            let mut settled = Some(settled);
            frame
                .dispatch_settled_action(&front, &mut settled, MAXIMUM)
                .unwrap()
                .unwrap();
            assert!(
                frame
                    .prepare_factory_built(job_id, MAXIMUM)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(
                frame.commands.stage.as_ref().unwrap().private_event_count(),
                1
            );
            frame
                .contribute(|ctx| {
                    let pending = frame.pending_builds.get(job_id, ctx)?.unwrap();
                    let original = &hot.state.pending_factory_builds[&job_id];
                    assert_eq!(pending.ready_at, original.ready_at);
                    assert_eq!(pending.spec, original.spec);
                    Ok(())
                })
                .unwrap();
            assert!(!frame.base.state.settled_factory_build_ids.contains(&job_id));
            assert!(frame.base.state.factories.is_empty());

            job_id
        },
    );

    // A start must be strictly before readiness. Retain the actual Hot start
    // event at MAX-1, then compare both completion paths on the following tick.
    let retained = hot.clone();
    hot.state.time = u64::MAX;
    let events = hot.process_due_industrial_completions().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].caused_by, None);
    assert!(hot.state.settled_factory_build_ids.contains(&job_id));
    assert!(hot.state.factories.contains_key("latest-completion"));
    with_frame(
        retained,
        || false,
        |frame, _| {
            assert_eq!(frame.clock.time(), u64::MAX);
            let staged = frame
                .prepare_factory_built(job_id, MAXIMUM)
                .unwrap()
                .unwrap();
            assert_eq!(
                &events[0].body,
                &WorldEventBody::Domain(staged.value().clone())
            );

            // Funding failure must leave the retained job and the original
            // event boundary untouched.
            assert!(frame.prepare_factory_built(job_id, 1).is_err());
            assert!(frame.commands.stage.is_none());
            assert!(
                frame
                    .base
                    .state
                    .pending_factory_builds
                    .contains_key(&job_id)
            );
            assert!(!frame.base.state.settled_factory_build_ids.contains(&job_id));
            assert!(frame.base.state.factories.is_empty());
        },
    );
}

#[test]
fn completed_factory_candidate_replays_only_matching_native_terminal_receipt() {
    let mut source = world(&["legacy-completion"]);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 30)
        .unwrap();
    let front = source.pending_actions.pop_front().unwrap();
    let job_id = front.id;
    let started = source.action_to_event(&front).unwrap();
    source
        .append_event(started, Some(crate::CausedBy::Action(job_id)))
        .unwrap();
    let job = source.state.pending_factory_builds[&job_id].clone();
    source.state.time = job.ready_at;
    let mut completions = source.process_due_industrial_completions().unwrap();
    let expected = completions.pop().unwrap().body;
    assert!(source.state.settled_factory_build_ids.contains(&job_id));
    source.state.pending_factory_builds.insert(job_id, job);
    assert!(source.state.factories.contains_key("legacy-completion"));

    for mismatch in [false, true] {
        let mut selected = source.clone();
        if mismatch {
            selected
                .state
                .pending_factory_builds
                .get_mut(&job_id)
                .unwrap()
                .spec
                .display_name
                .push_str(" changed");
        }
        with_frame(
            selected,
            || false,
            |frame, _| {
                let result = frame.prepare_factory_built(job_id, MAXIMUM);
                if mismatch {
                    let Err(PagedActionError::Effects(error)) = result else {
                        panic!("mismatched settled completion must fail");
                    };
                    assert!(matches!(error.world_error(),
                        Some(crate::WorldError::ResourceBalanceInvalid { reason })
                            if reason == &format!("settled factory build completion does not match receipt: job_id={job_id}")));
                } else {
                    let body = result.unwrap().unwrap();
                    assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                }
                assert!(frame.commands.stage.is_none());
                assert!(frame.pending_builds.jobs.is_empty());
                if !mismatch {
                    assert!(
                        frame
                            .contribute_factory_built(job_id, MAXIMUM)
                            .unwrap()
                            .is_some()
                    );
                    assert_eq!(
                        frame.commands.stage.as_ref().unwrap().private_event_count(),
                        1
                    );
                    assert!(frame.pending_builds.settled.is_empty());
                    frame
                        .contribute(|ctx| {
                            let builder = frame.agents.read(BUILDER, ctx)?.unwrap();
                            assert_eq!(
                                builder.last_active(),
                                frame.base.state.agents[BUILDER].last_active
                            );
                            assert_eq!(
                                frame.factories.built.receipt("legacy-completion", ctx)?,
                                None
                            );
                            Ok(())
                        })
                        .unwrap();
                }
            },
        );
    }
}

fn retained_due_build() -> (World, ActionId) {
    let mut source = world(&["install-completion"]);
    source
        .state
        .agents
        .get_mut(BUILDER)
        .unwrap()
        .state
        .resources
        .set(ResourceKind::Electricity, 30)
        .unwrap();
    let front = source.pending_actions.pop_front().unwrap();
    let started = source.action_to_event(&front).unwrap();
    source
        .append_event(started, Some(crate::CausedBy::Action(front.id)))
        .unwrap();
    source.state.time = source.state.pending_factory_builds[&front.id].ready_at - 1;
    // Legacy compatibility must normalize from the retained nonempty World
    // ledger, not from the stale compatibility copy.
    source.state.materials.insert("ore".into(), 99);
    source.state.material_ledgers.insert(
        MaterialLedgerId::World,
        BTreeMap::from([("ore".into(), 12)]),
    );
    (source, front.id)
}

#[test]
fn admitted_factory_completion_applies_exact_hot_owned_rows_and_journal() {
    let (source, job_id) = retained_due_build();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let mut expected = hot.process_due_industrial_completions().unwrap();
            let expected = expected.pop().unwrap();
            assert_eq!(
                frame.contribute_factory_built(job_id, MAXIMUM).unwrap(),
                Some(expected.id)
            );
            assert_eq!(
                frame.contribute_factory_built(job_id, MAXIMUM).unwrap(),
                None
            );
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), 1);
            assert_eq!(
                stage
                    .clone_private_tick_event(frame.control, 0, MAXIMUM)
                    .unwrap()
                    .value(),
                &expected
            );
            frame
                .contribute(|ctx| {
                    assert!(frame.pending_builds.completed(job_id, ctx)?);
                    let id = "install-completion";
                    assert_eq!(
                        frame.factories.read(id, ctx)?.unwrap().factory(),
                        &hot.state.factories[id]
                    );
                    assert_eq!(
                        frame.factories.built.receipt(id, ctx)?,
                        hot.state.factory_construction_receipts.get(id)
                    );
                    assert_eq!(
                        frame.factories.industry_stage(),
                        hot.state.industry_progress.stage
                    );
                    let actual = frame.agents.read(BUILDER, ctx)?.unwrap();
                    let expected = &hot.state.agents[BUILDER];
                    assert_eq!(actual.last_active(), expected.last_active);
                    assert_eq!(actual.mailbox().len(ctx)?, expected.mailbox.len());
                    for (index, entry) in expected.mailbox.iter().enumerate() {
                        assert_eq!(actual.mailbox().get(index, ctx)?, Some(entry));
                    }
                    assert_eq!(
                        frame
                            .materials
                            .raw_balance(&MaterialLedgerId::World, "ore", ctx)?,
                        12
                    );
                    Ok(())
                })
                .unwrap();
            assert!(
                frame
                    .base
                    .state
                    .pending_factory_builds
                    .contains_key(&job_id)
            );
            assert!(!frame.base.state.settled_factory_build_ids.contains(&job_id));
            assert!(matches!(
                frame.prefix_state_root(MAXIMUM),
                Err(PagedActionError::Unsupported(
                    "paid factory completion state root"
                ))
            ));
        },
    );
}

#[test]
fn factory_completion_late_cancel_does_not_change_candidate_rows() {
    let (source, job_id) = retained_due_build();
    let polls = Cell::new(0usize);
    let total = with_frame(
        source.clone(),
        || {
            polls.set(polls.get() + 1);
            false
        },
        |frame, _| {
            polls.set(0);
            assert!(
                frame
                    .contribute_factory_built(job_id, MAXIMUM)
                    .unwrap()
                    .is_some()
            );
            polls.get()
        },
    );
    let armed = Cell::new(false);
    with_frame(
        source,
        || {
            if !armed.get() {
                return false;
            }
            polls.set(polls.get() + 1);
            polls.get() == total
        },
        |frame, _| {
            polls.set(0);
            armed.set(true);
            assert!(frame.contribute_factory_built(job_id, MAXIMUM).is_err());
            assert_eq!(polls.get(), total);
            assert!(frame.pending_builds.settled.is_empty());
            assert!(
                frame
                    .base
                    .state
                    .pending_factory_builds
                    .contains_key(&job_id)
            );
            assert_eq!(
                frame.commands.stage.as_ref().unwrap().private_event_count(),
                0
            );
            assert!(frame.contribute(|_| Ok(())).is_err());
        },
    );
}

#[test]
fn factory_completion_uses_native_stable_history_after_prior_paid_pause() {
    use oasis7_world_state::state::FactoryProductionSnapshot;

    let (mut source, job_id) = retained_due_build();
    let mut previous = source.clone();
    previous.state.time += 1;
    let mut stable = {
        previous.process_due_industrial_completions().unwrap();
        previous
            .state
            .factories
            .remove("install-completion")
            .unwrap()
    };
    let paused_id = "prior-stable-line";
    stable.factory_id = paused_id.into();
    stable.spec.factory_id = paused_id.into();
    stable.production.completed_jobs = 4;
    stable.production.last_completed_recipe_id = Some("recipe".into());
    stable.production.same_recipe_repeat_count = 3;
    stable.production.last_completed_canonical_snapshot = Some(FactoryProductionSnapshot {
        recipe_id: "recipe".into(),
        ..Default::default()
    });
    source.state.factories.insert(paused_id.into(), stable);
    source.state.industry_progress.stage = crate::IndustryStage::ScaleOut;
    source.submit_action(Action::PauseFactoryProduction {
        requester_agent_id: BUILDER.into(),
        factory_id: paused_id.into(),
        reason: "pause prior line".into(),
    });

    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            let front = frame
                .next_governance_front(MAXIMUM, MAXIMUM)
                .unwrap()
                .unwrap();
            let expected = hot.action_to_event(&front.original).unwrap();
            let paused = frame
                .contribute_factory_service(&front, MAXIMUM, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert_eq!(expected, WorldEventBody::Domain(paused.value().clone()));
            hot.state.apply_domain_event(paused.value(), now).unwrap();
            assert_eq!(
                frame.factories.industry_stage(),
                crate::IndustryStage::Bootstrap
            );
            assert!(
                frame
                    .contribute_factory_built(job_id, MAXIMUM)
                    .unwrap()
                    .is_some()
            );
            hot.process_due_industrial_completions().unwrap();
            assert_eq!(
                hot.state.industry_progress.stage,
                crate::IndustryStage::Bootstrap
            );
            assert_eq!(
                frame.factories.industry_stage(),
                hot.state.industry_progress.stage
            );
        },
    );
}
