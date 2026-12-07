//! Original-Hot oracle coverage for the private EmitBodyAttributes DATA lane.
use super::*;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use crate::{Action, ActionEnvelope, AgentCell, DomainEvent, WorldEventBody};
use oasis7_agent_api::world_action::{BodyKernelView, GeoPos};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::control_page_cbor::{ControlPageContext, DomainEventParts};
use oasis7_world_state::state::core_policy_transition::BodyScalarChange;
use std::mem::size_of;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const LIMIT: usize = 256 << 20;
const MAXIMUM: usize = 8 << 20;
const AGENT_ID: &str = "actor";
const ACTION_ID: u64 = 73;

fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

fn world_with_agent(body_view: Option<BodyKernelView>) -> World {
    let mut world = World::new();
    if let Some(body_view) = body_view {
        let mut state = AgentState::new(AGENT_ID, GeoPos::new(1, 2, 3));
        state.body_view = body_view;
        world
            .state
            .agents
            .insert(AGENT_ID.into(), AgentCell::new(state, 0));
    }
    world
}

fn original_hot_event(
    world: &World,
    agent_id: &str,
    view: &BodyKernelView,
    reason: &str,
) -> DomainEvent {
    let envelope = ActionEnvelope {
        id: ACTION_ID,
        action: Action::EmitBodyAttributes {
            agent_id: agent_id.to_owned(),
            view: view.clone(),
            reason: reason.to_owned(),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    match world.action_to_event(&envelope).unwrap() {
        WorldEventBody::Domain(event) => event,
        _ => panic!("EmitBodyAttributes must produce its original DomainEvent"),
    }
}

fn compare_hot_and_paid(world: World, view: BodyKernelView, reason: &str) -> usize {
    let expected = original_hot_event(&world, AGENT_ID, &view, reason);
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAXIMUM).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
    let before = memory.used();
    let body = frame
        .prepare_body_attributes_event(ACTION_ID, AGENT_ID, &view, reason, MAXIMUM)
        .unwrap();
    assert_eq!(body.value(), &expected);
    let event_bytes = memory.used() - before;

    let stage = frame.commands.stage.take().unwrap();
    let parts = stage.into_indexed_parts().unwrap();
    assert!(
        parts.events.is_empty(),
        "DATA construction must not publish"
    );
    drop(parts);
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(
        memory.used(),
        event_bytes,
        "only the event owner should remain"
    );
    drop(body);
    assert_eq!(memory.used(), 0, "the event graph must refund on drop");
    event_bytes
}

fn valid_view() -> BodyKernelView {
    BodyKernelView {
        mass_kg: 100,
        radius_cm: 10,
        thrust_limit: 100,
        cross_section_cm2: 100,
    }
}

#[test]
fn matches_original_hot_for_missing_success_and_all_eight_guard_failures() {
    let base = valid_view();
    compare_hot_and_paid(
        world_with_agent(None),
        BodyKernelView::default(),
        "original-reason",
    );

    let mut cases = Vec::with_capacity(8);
    cases.push((base.clone(), "successful module reason"));

    let mut view = base.clone();
    view.mass_kg = 0;
    cases.push((view, "ignored on rejection"));
    let mut view = base.clone();
    view.radius_cm = 0;
    cases.push((view, "ignored on rejection"));
    let mut view = base.clone();
    view.thrust_limit = 10_000_000_001;
    cases.push((view, "ignored on rejection"));
    let mut view = base.clone();
    view.cross_section_cm2 = 401;
    cases.push((view, "ignored on rejection"));

    let mut view = base.clone();
    view.mass_kg = 1_001;
    cases.push((view, "ignored on rejection"));
    let mut view = base.clone();
    view.radius_cm = 101;
    cases.push((view, "ignored on rejection"));
    let mut view = base.clone();
    view.thrust_limit = 1_001;
    cases.push((view, "ignored on rejection"));
    for (view, reason) in cases {
        compare_hot_and_paid(world_with_agent(Some(valid_view())), view, reason);
    }
    let mut cross_rate_base = valid_view();
    cross_rate_base.cross_section_cm2 = 40;
    let mut cross_rate_candidate = cross_rate_base.clone();
    cross_rate_candidate.cross_section_cm2 = 1;
    compare_hot_and_paid(
        world_with_agent(Some(cross_rate_base)),
        cross_rate_candidate,
        "ignored on rejection",
    );
}

#[test]
fn reads_the_previously_contributed_latest_body_view() {
    let base = valid_view();
    let world = world_with_agent(Some(base.clone()));
    let mut oracle_world = world.clone();
    let latest = BodyKernelView {
        mass_kg: 200,
        ..base
    };
    oracle_world
        .state
        .agents
        .get_mut(AGENT_ID)
        .unwrap()
        .state
        .body_view = latest.clone();
    let mut candidate = latest.clone();
    candidate.mass_kg = 1_001;
    let reason = "latest body reason";
    let expected = original_hot_event(&oracle_world, AGENT_ID, &candidate, reason);
    assert!(matches!(
        &expected,
        DomainEvent::BodyAttributesUpdated { .. }
    ));

    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAXIMUM).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
    control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                frame.agents.contribute_body_scalars(
                    AGENT_ID,
                    BodyScalarChange::Replace(&latest),
                    9,
                    ctx,
                )
            })
        })
        .unwrap();
    let body = frame
        .prepare_body_attributes_event(ACTION_ID, AGENT_ID, &candidate, reason, MAXIMUM)
        .unwrap();
    assert_eq!(body.value(), &expected);
    assert_eq!(
        owner.state().world.state.agents[AGENT_ID].state.body_view,
        valid_view(),
        "the candidate must not mutate the borrowed base World"
    );

    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert!(memory.used() > 0, "the event owner retains its charge");
    drop(body);
    assert_eq!(memory.used(), 0);
}

#[test]
fn destination_memory_failure_keeps_the_temporary_guard_reason_funded_until_drop() {
    let base = valid_view();
    let world = world_with_agent(Some(base));
    let mut invalid = valid_view();
    invalid.mass_kg = 0;
    let expected = original_hot_event(&world, AGENT_ID, &invalid, "unused");
    let DomainEvent::BodyAttributesRejected { reason, .. } = expected else {
        panic!("invalid body must use the original rejection event");
    };

    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAXIMUM).unwrap();
    let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));

    // Measure the exact destination reservation through the existing typed
    // graph constructor. The oracle text still comes from original Hot.
    let destination_bytes = control.with_io(|_, _, _, ctx| {
        let before = memory.used();
        let event = ctx
            .construct_tick_domain_event_body(
                DomainEventParts::BodyAttributesRejected {
                    agent_id: AGENT_ID,
                    reason: &reason,
                },
                MAXIMUM,
            )
            .unwrap();
        let bytes = memory.used() - before;
        drop(event);
        bytes
    });
    let failure = body::BodyKernelValidationFailure::OutOfRange {
        field: "mass_kg",
        value: 0,
        min: 1,
        max: 1_000_000_000,
    };
    let temporary_reason_bytes = size_of::<String>() + guard_reason_maximum_bytes(failure).unwrap();
    let available = temporary_reason_bytes + destination_bytes - 1;
    let before_blocker = memory.used();
    let blocker_bytes = LIMIT - before_blocker - available;
    let blocker = memory
        .reserve(blocker_bytes, MemoryClass::Ordinary)
        .unwrap();
    let before_call = memory.used();

    let error = frame
        .prepare_body_attributes_event(ACTION_ID, AGENT_ID, &invalid, "unused", MAXIMUM)
        .err()
        .expect("the destination must fail while its source reason remains live");
    assert!(matches!(&error, PagedActionError::Page(_)), "{error:?}");
    assert!(
        control.with_io(|_, _, _, ctx| ctx.is_poisoned()),
        "the real memory failure must poison the shared context"
    );
    assert_eq!(
        memory.used(),
        before_call,
        "the temporary reason reservation must be refunded after destination failure"
    );

    drop(error);
    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), blocker_bytes);
    drop(blocker);
    assert_eq!(memory.used(), 0);
}

#[test]
fn cancellation_after_context_creation_rejects_before_any_body_event_is_allocated() {
    let world = world_with_agent(Some(valid_view()));
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let owner = owner(world, &p);
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancelled_check = Arc::clone(&cancelled);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, move || {
        cancelled_check.load(Ordering::SeqCst)
    })
    .unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &p,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = p.clone();
    let control =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, MAXIMUM).unwrap();
    let frame = TickFrame::begin(&owner, &control).unwrap_or_else(|_| panic!("begin frame"));
    let before = memory.used();
    cancelled.store(true, Ordering::SeqCst);

    assert!(
        frame
            .prepare_body_attributes_event(ACTION_ID, AGENT_ID, &valid_view(), "reason", MAXIMUM)
            .is_err()
    );
    assert!(control.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(
        memory.used(),
        before,
        "cancelled preparation must allocate no body"
    );

    drop(frame);
    drop(control);
    drop(ctx);
    drop(tx);
    drop(owner);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}
