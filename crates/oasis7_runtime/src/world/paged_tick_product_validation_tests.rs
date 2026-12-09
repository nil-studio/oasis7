use super::*;
use crate::world::paged_actions::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use crate::world::{World, capability_authorization_command_stage::IndexedCommandControl};
use crate::{RejectReason, WorldEventBody, agent_cell::AgentCell};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_wasm_abi::{MaterialStack, ProductValidationDecision};
use oasis7_world_state::{
    agent_state::AgentState,
    state::{TickStateOverlay, WorldStateProjection},
};
use std::{cell::Cell, collections::BTreeMap};

const REQUESTER: &str = "product-owner";
const OTHER: &str = "other-viewer";
const POOL: usize = 128 << 20;
const MAX: usize = 1 << 20;

fn with_frame<C: FnMut() -> bool, T>(
    world: World,
    cancel: C,
    run: impl FnOnce(&mut TickFrame<'_, '_, '_, '_, Pages, Pages, C>, &MemoryBudget) -> T,
) -> T {
    let memory = MemoryBudget::new(POOL, 0).unwrap();
    let pages = pages(&memory);
    let mut sink = pages.clone();
    let owner = bootstrap(world, &pages);
    let owner = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        owner
            .bootstrap_effects(&mut sink, &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap()
    };
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, cancel).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let control =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
    let mut frame = TickFrame::begin(&owner, &control).unwrap();
    run(&mut frame, &memory)
}

fn add_actor(world: &mut World, id: &str) {
    world.state.agents.insert(
        id.into(),
        AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
    );
}

fn source() -> World {
    let mut world = World::new();
    add_actor(&mut world, REQUESTER);
    add_actor(&mut world, OTHER);
    world
        .state
        .agents
        .get_mut(REQUESTER)
        .unwrap()
        .mailbox
        .push_back(DomainEvent::AgentRegistered {
            agent_id: REQUESTER.into(),
            pos: GeoPos::new(0, 0, 0),
            registration_contract_version: 0,
        });
    world
}

fn validation(kind: &str, accepted: bool, tradable: bool) -> Action {
    Action::ValidateProduct {
        requester_agent_id: REQUESTER.into(),
        module_id: "product.demo".into(),
        stack: MaterialStack::new(kind, 4),
        decision: ProductValidationDecision {
            product_id: kind.into(),
            accepted,
            notes: vec!["second".into(), "first".into()],
            stack_limit: 4,
            tradable,
            quality_levels: vec!["silver".into(), "bronze".into()],
        },
    }
}

#[test]
fn product_summary_quality_and_mailbox_match_real_hot_publication() {
    let mut source = source();
    source.state.latest_product_validation = Some(LastProductValidationState {
        product_id: "prior".into(),
        tradable: false,
    });
    for action in [
        validation("ore", true, false),
        validation("rejected", false, true),
        validation("plate", true, true),
    ] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for (index, (kind, count)) in [("ore", 2), ("ore", 2), ("plate", 3)]
                .into_iter()
                .enumerate()
            {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let body = frame
                    .contribute_product_validation(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(body.value().clone()));
                if index == 1 {
                    assert!(
                        matches!(body.value(), DomainEvent::ActionRejected { reason: RejectReason::RuleDenied { notes }, .. } if notes == &["second", "first"])
                    );
                }
                hot.append_event(expected, None).unwrap();
                frame
                    .contribute(|ctx| {
                        let base = frame.agents.projection_base();
                        let actual = frame.products.latest(&base.state, ctx)?.unwrap();
                        assert_eq!(actual.product_id, kind);
                        let resources = BTreeMap::new();
                        let actors = frame.agents.projection(&resources, ctx)?;
                        let projection = WorldStateProjection::borrowed(&base.state)
                            .with_tick_overlay(TickStateOverlay {
                                time: now,
                                agents: &actors.rows,
                                materials: None,
                                factories: None,
                            })
                            .with_tick_product_validation(actual);
                        let paid = serde_json::to_value(projection).unwrap();
                        let native = serde_json::to_value(&hot.state).unwrap();
                        assert_eq!(
                            paid["latest_product_validation"],
                            native["latest_product_validation"]
                        );
                        assert_eq!(paid["agents"], native["agents"]);
                        assert_eq!(
                            paid["agents"][REQUESTER]["mailbox"]
                                .as_array()
                                .unwrap()
                                .len(),
                            count
                        );
                        assert_eq!(paid["agents"][OTHER]["mailbox"], serde_json::json!([]));
                        Ok(())
                    })
                    .unwrap();
            }
        },
    );
}

#[test]
fn newly_registered_actor_is_current_and_validation_preserves_prior_power() {
    let mut source = World::new();
    source.submit_action(validation("ore", true, true));
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            frame
                .contribute_registration(REQUESTER, GeoPos::new(0, 0, 0), MAX)
                .unwrap();
            let prior_power = frame
                .contribute(|ctx| {
                    frame
                        .agents
                        .prepare_build_actor(REQUESTER, Some(7), now, ctx)
                })
                .unwrap();
            prior_power.apply(&mut frame.agents);
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_product_validation(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                event.value(),
                DomainEvent::ProductValidated { .. }
            ));
            frame
                .contribute(|ctx| {
                    assert_eq!(frame.agents.build_actor_electricity(REQUESTER, ctx)?, 7);
                    let actor = frame.agents.read(REQUESTER, ctx)?.unwrap();
                    assert_eq!(actor.last_active(), now);
                    assert_eq!(actor.mailbox().len(ctx)?, 1);
                    assert_eq!(actor.mailbox().get(0, ctx)?, Some(event.value()));
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn product_rejection_order_matches_native_for_competing_failures() {
    let world = source();
    let stack = MaterialStack::new("ore", -1);
    let mut decision = ProductValidationDecision::accepted("other-kind", 0, false, Vec::new());
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut run = |world: &World, module_id, decision: &ProductValidationDecision, amount| {
        let mut stack = stack.clone();
        stack.amount = amount;
        let expected =
            world.product_validation_result_to_event(121, REQUESTER, module_id, &stack, decision);
        let request = ProductResult {
            action_id: 121,
            requester: REQUESTER,
            module_id,
            stack: &stack,
            decision,
        };
        let paid = prepare_event(
            request,
            world.state.agents.contains_key(REQUESTER),
            MAX,
            &mut ctx,
        )
        .unwrap();
        assert_eq!(expected, WorldEventBody::Domain(paid.value().clone()));
    };
    let mut missing = world.clone();
    missing.state.agents.clear();
    decision.accepted = false;
    run(&missing, "  ", &decision, -1);
    run(&world, "  ", &decision, -1);
    run(&world, "module", &decision, -1);
    decision.notes = vec!["ordered b".into(), "ordered a".into()];
    run(&world, "module", &decision, -1);
    decision.accepted = true;
    run(&world, "module", &decision, -1);
    decision.product_id = "ore".into();
    run(&world, "module", &decision, 0);
    run(&world, "module", &decision, 1);
}

#[test]
fn full_product_writes_need_exact_funding_and_late_cancellation_commits_nothing() {
    let run = |free: Option<usize>, cancel_at_gate: bool| {
        let mut source = source();
        source.submit_action(validation("ore", true, true));
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let filler = free.map(|free| {
                    memory
                        .reserve(POOL - memory.used() - free, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let seen = Cell::new(0);
                let result = frame.contribute_product_validation(&front, MAX, |_, ctx| {
                    seen.set(ctx.memory_budget().used() - before);
                    cancelled.set(cancel_at_gate);
                    Ok(cancel_at_gate)
                });
                assert_eq!(memory.used(), before);
                drop(filler);
                let mut io = quota();
                let mut inspect =
                    ControlPageContext::new(memory, &mut io, work(), 1_000_000, || false).unwrap();
                let base = frame.agents.projection_base();
                assert!(
                    frame
                        .products
                        .latest(&base.state, &mut inspect)
                        .unwrap()
                        .is_none()
                );
                let actor = frame.agents.read(REQUESTER, &mut inspect).unwrap().unwrap();
                assert_eq!(actor.last_active(), 0);
                assert_eq!(actor.mailbox().len(&mut inspect).unwrap(), 1);
                (result.is_ok(), seen.get())
            },
        )
    };
    let (ok, exact) = run(None, false);
    assert!(ok && exact > 0);
    assert_eq!(run(Some(exact - 1), false), (false, 0));
    assert_eq!(run(Some(exact), false), (true, exact));
    assert_eq!(run(Some(exact), true), (false, exact));
}
