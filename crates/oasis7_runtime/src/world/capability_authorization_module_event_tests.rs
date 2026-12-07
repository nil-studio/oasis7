use super::*;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::tests::{
    Pages, bootstrap, limits, owner_world, pages, parent, quota, work,
};
use crate::{
    AgentCell, ModuleRuntimeChargeEvent, OriginKind, PolicyDecision, PolicyDecisionRecord,
    WorldEvent, WorldEventBody,
};
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure, ModuleEmitEvent, ModuleStateUpdate};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde_json::json;
use std::cell::Cell;

fn owner(world: World, pages: &Pages) -> crate::world::paged_actions::PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

fn module_event(stage: &TrustedCommandStage<'_>, body: WorldEventBody) -> WorldEvent {
    let (id, _, _) = World::preview_next_event_id(stage.next_event_id, stage.next_event_id_era);
    WorldEvent {
        id,
        time: stage.now,
        caused_by: None,
        body,
    }
}

fn append_body<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    body: WorldEventBody,
) -> Result<u64, PagedActionError>
where
    R: oasis7_formal_protocol::incremental_state::MerkleNodeReader
        + oasis7_formal_protocol::incremental_value::ValueNodeReader,
    W: oasis7_formal_protocol::incremental_value::ValueNodeWriter,
    C: FnMut() -> bool,
{
    let source = module_event(stage, body);
    let owned = io.with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))?;
    stage.append_indexed_module_event(io, owned)
}

#[test]
fn owned_module_events_reuse_stage_reducers_and_advance_the_real_event_prefix() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.state.time = 77;
    world.next_event_id = u64::MAX;
    let mut payer = AgentCell::new(AgentState::new("payer", GeoPos::new(0, 0, 0)), 1);
    payer.state.resources.amounts.insert(ResourceKind::Data, 20);
    payer
        .state
        .resources
        .amounts
        .insert(ResourceKind::Electricity, 20);
    world.state.agents.insert("payer".into(), payer);
    let owner = owner(world, &pages);

    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();

    let state_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "module".into(),
            trace_id: "trace-state".into(),
            state: vec![1, 2, 3],
        }),
    )
    .unwrap();
    let emit_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::ModuleEmitted(ModuleEmitEvent {
            module_id: "module".into(),
            trace_id: "trace-emit".into(),
            kind: "module_visual_entity_upserted".into(),
            payload: json!({
                "entity": {
                    "entity_id": "visual-1",
                    "module_id": "module",
                    "kind": "sprite",
                    "anchor": {
                        "type": "absolute",
                        "data": {"pos": {"x_cm": 0, "y_cm": 0, "z_cm": 0}}
                    }
                }
            }),
        }),
    )
    .unwrap();
    let charge_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::ModuleRuntimeCharged(ModuleRuntimeChargeEvent {
            module_id: "module".into(),
            trace_id: "trace-charge".into(),
            payer_agent_id: "payer".into(),
            compute_fee_kind: ResourceKind::Data,
            compute_fee_amount: 2,
            electricity_fee_kind: ResourceKind::Electricity,
            electricity_fee_amount: 3,
            input_bytes: 4,
            output_bytes: 5,
            effect_count: 0,
            emit_count: 0,
        }),
    )
    .unwrap();
    let effect_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::EffectQueued(crate::EffectIntent {
            birth_era: None,
            intent_id: "intent-1".into(),
            kind: "render".into(),
            params: json!({"sprite": "visual-1"}),
            cap_ref: "visual".into(),
            origin: crate::EffectOrigin::Module {
                module_id: "module".into(),
            },
        }),
    )
    .unwrap();
    let policy_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::PolicyDecisionRecorded(PolicyDecisionRecord {
            intent_id: "intent-1".into(),
            decision: PolicyDecision::Allow,
            effect_kind: "render".into(),
            cap_ref: "visual".into(),
            origin_kind: OriginKind::Module,
        }),
    )
    .unwrap();

    assert_eq!(
        [state_id, emit_id, charge_id, effect_id, policy_id],
        [u64::MAX, 1, 2, 3, 4]
    );
    assert_eq!(stage.next_event_id(), 5);
    assert!(stage.events.iter().all(|event| event.time == 77));
    assert!(stage.events.iter().all(|event| event.caused_by.is_none()));
    assert_eq!(
        stage.borrowed_module_state("module").unwrap(),
        Some(&[1, 2, 3][..])
    );
    assert!(stage.module_visual_entities.contains_key("visual-1"));
    let resources = &stage.agent_resource_updates["payer"].resources;
    assert_eq!(resources.get(ResourceKind::Data), 18);
    assert_eq!(resources.get(ResourceKind::Electricity), 17);
    assert!(backend.contains_identity("intent-1").unwrap());
    assert!(!backend.has_failure());
    assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));

    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn ordinary_module_call_failures_are_owned_data_and_do_not_poison_control() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();

    for (index, (code, detail)) in [
        (
            ModuleCallErrorCode::PolicyDenied,
            "runtime fee insufficient",
        ),
        (
            ModuleCallErrorCode::Interrupted,
            "module invocation cancelled",
        ),
        (ModuleCallErrorCode::Trap, "provider trapped"),
    ]
    .into_iter()
    .enumerate()
    {
        let id = append_body(
            &mut stage,
            &backend,
            WorldEventBody::ModuleCallFailed(ModuleCallFailure {
                module_id: "module".into(),
                trace_id: format!("trace-{index}"),
                code,
                detail: detail.into(),
            }),
        )
        .unwrap();
        assert_eq!(id, index as u64 + 1);
        assert!(!backend.has_failure());
        assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    }
    assert_eq!(stage.events.len(), 3);
    assert!(
        stage
            .events
            .iter()
            .all(|event| matches!(&event.body, WorldEventBody::ModuleCallFailed(_)))
    );

    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn foreign_pool_event_is_rejected_before_stage_mutation_and_poisoned_as_typed_fatal() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let foreign_memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
    let baseline = memory.used();
    let expected_id = stage.next_event_id();
    let source = module_event(
        &stage,
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "foreign".into(),
            trace_id: "foreign-trace".into(),
            state: vec![9],
        }),
    );
    let mut foreign_io = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign_memory, &mut foreign_io, work(), 1_000_000, || {
            false
        })
        .unwrap();
    let foreign_event = foreign_ctx
        .clone_tick_event_graph(&source, 1 << 20)
        .unwrap();
    drop(foreign_ctx);
    assert!(foreign_memory.used() > 0);

    assert!(matches!(
        stage.append_indexed_module_event(&backend, foreign_event),
        Err(PagedActionError::Page(ControlPageError::Invalid(
            "ordinary module event memory pool mismatch"
        )))
    ));
    assert_eq!(stage.events.len(), 0);
    assert_eq!(stage.next_event_id(), expected_id);
    assert!(stage.module_states.is_empty());
    assert_eq!(memory.used(), baseline);
    assert_eq!(foreign_memory.used(), 0);
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(stage);
    assert!(matches!(
        backend.finish(1, 0),
        Err(ControlPageError::Poisoned)
    ));
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign_memory.used(), 0);
}

#[test]
fn same_pool_event_still_requires_the_stages_actual_indexed_control() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);

    let mut io_a = quota();
    let mut ctx_a =
        ControlPageContext::new(&memory, &mut io_a, work(), 1_000_000, || false).unwrap();
    let mut tx_a = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink_a = pages.clone();
    let backend_a =
        IndexedCommandControl::new(&mut tx_a, &pages, &mut sink_a, &mut ctx_a, 8192, 1 << 20)
            .unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend_a).unwrap();

    let mut io_b = quota();
    let mut ctx_b =
        ControlPageContext::new(&memory, &mut io_b, work(), 1_000_000, || false).unwrap();
    let mut tx_b = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink_b = pages.clone();
    let backend_b =
        IndexedCommandControl::new(&mut tx_b, &pages, &mut sink_b, &mut ctx_b, 8192, 1 << 20)
            .unwrap();
    let source = module_event(
        &stage,
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "same-pool".into(),
            trace_id: "trace".into(),
            state: vec![7],
        }),
    );
    let before_event = memory.used();
    let event = backend_b
        .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
        .unwrap();
    assert!(event.uses_budget(&memory));
    assert!(memory.used() > before_event);

    assert!(matches!(
        stage.append_indexed_module_event(&backend_b, event),
        Err(PagedActionError::Page(ControlPageError::Invalid(
            "ordinary module event Stage control mismatch"
        )))
    ));
    assert!(stage.events.is_empty());
    assert!(stage.module_states.is_empty());
    assert!(backend_b.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert!(!backend_a.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    assert_eq!(memory.used(), before_event);

    drop(stage);
    assert!(matches!(
        backend_b.finish(1, 0),
        Err(ControlPageError::Poisoned)
    ));
    drop(backend_a);
    drop(tx_a);
    drop(ctx_a);
    drop(sink_a);
    drop(tx_b);
    drop(ctx_b);
    drop(owner);
    drop(sink_b);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn cancellation_while_appending_is_fatal_but_leaves_the_event_prefix_untouched() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let cancelled = Cell::new(false);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get()).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
    let source = module_event(
        &stage,
        WorldEventBody::ModuleCallFailed(ModuleCallFailure {
            module_id: "module".into(),
            trace_id: "cancel-trace".into(),
            code: ModuleCallErrorCode::Interrupted,
            detail: "provider returned cancellation DATA".into(),
        }),
    );
    let event = backend
        .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
        .unwrap();
    cancelled.set(true);
    let expected_id = stage.next_event_id();
    assert!(matches!(
        stage.append_indexed_module_event(&backend, event),
        Err(PagedActionError::Page(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
        )))
    ));
    assert!(stage.events.is_empty());
    assert_eq!(stage.next_event_id(), expected_id);
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(stage);
    assert!(matches!(
        backend.finish(expected_id, 0),
        Err(ControlPageError::Poisoned)
    ));

    drop(tx);
    drop(ctx);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn stage_event_capacity_failure_after_owned_event_preserves_prefix_and_poison() {
    const MEMORY_LIMIT: usize = 128 << 20;

    let memory = MemoryBudget::new(MEMORY_LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();

    let prefix_id = append_body(
        &mut stage,
        &backend,
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "prefix-state".into(),
            trace_id: "prefix-trace".into(),
            state: vec![1, 2, 3],
        }),
    )
    .unwrap();
    assert_eq!(stage.events.len(), 1);
    assert_eq!(stage.events.capacity(), 1);
    assert_eq!(stage.events[0].id, prefix_id);
    assert_eq!(
        stage.borrowed_module_state("prefix-state").unwrap(),
        Some(&[1, 2, 3][..])
    );

    let source = module_event(
        &stage,
        WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: "failed-state".into(),
            trace_id: "failed-trace".into(),
            state: vec![4, 5, 6],
        }),
    );
    let used_before_event = memory.used();
    let event = backend
        .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
        .unwrap();
    assert!(memory.used() > used_before_event);
    assert!(event.uses_budget(&memory));

    // The Stage already owns a one-event Vec. Growing it for the second event
    // requests space for two WorldEvents, so leave exactly one byte less than
    // that request after the incoming OwnedTickEvent is fully constructed.
    let event_capacity_bytes = std::mem::size_of::<WorldEvent>()
        .checked_mul(stage.events.len() + 1)
        .unwrap();
    let remaining = MEMORY_LIMIT.checked_sub(memory.used()).unwrap();
    assert!(remaining >= event_capacity_bytes);
    let blocker_bytes = remaining - event_capacity_bytes + 1;
    let blocker = memory
        .reserve(blocker_bytes, MemoryClass::Ordinary)
        .unwrap();
    let expected_used_at_reservation = MEMORY_LIMIT - event_capacity_bytes + 1;
    assert_eq!(memory.used(), expected_used_at_reservation);

    let next_event_id = stage.next_event_id();
    let error = stage
        .append_indexed_module_event(&backend, event)
        .unwrap_err();
    match error {
        PagedActionError::Page(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(error),
        )) => {
            assert_eq!(error.requested, event_capacity_bytes);
            assert_eq!(error.used, expected_used_at_reservation);
            assert_eq!(error.admission_limit, MEMORY_LIMIT);
        }
        other => panic!("expected Stage event capacity memory failure, got {other:?}"),
    }

    assert_eq!(stage.events.len(), 1);
    assert_eq!(stage.events[0].id, prefix_id);
    assert_eq!(stage.next_event_id(), next_event_id);
    assert_eq!(
        stage.module_states.get("prefix-state").map(Vec::as_slice),
        Some(&[1, 2, 3][..])
    );
    assert!(!stage.module_states.contains_key("failed-state"));
    assert!(stage.borrowed_module_state("prefix-state").is_err());
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(matches!(
            tx.validate_transaction_identity(&guard),
            Err(oasis7_formal_protocol::incremental_execution::ExecutionError::Aborted)
        ));
    });

    drop(stage);
    assert!(matches!(
        backend.finish(next_event_id, 0),
        Err(ControlPageError::Execution(
            oasis7_formal_protocol::incremental_execution::ExecutionError::Aborted
        ))
    ));
    drop(tx);
    drop(ctx);
    drop(blocker);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn historical_hot_append_domain_still_rejects_module_call_failed() {
    let world = World::new();
    let mut stage = TrustedCommandStage::new(&world).unwrap();
    let before = stage.events.len();
    assert!(matches!(
        stage.append_event(WorldEventBody::ModuleCallFailed(ModuleCallFailure {
            module_id: "module".into(),
            trace_id: "trace".into(),
            code: ModuleCallErrorCode::Trap,
            detail: "not part of the old command append domain".into(),
        })),
        Err(crate::WorldError::CapabilityAuthorizationDenied { .. })
    ));
    assert_eq!(stage.events.len(), before);
}

#[test]
fn rule_audit_consumer_preserves_hot_cause_and_rejects_wrong_action_before_append() {
    for wrong_cause in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let world = World::new();
        let owner = owner(world, &pages);
        let mut quota = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
        let record = crate::RuleDecisionRecord {
            action_id: 7,
            module_id: "instance/规则".into(),
            stage: crate::ModuleSubscriptionStage::PreAction,
            verdict: crate::RuleVerdict::Allow,
            override_action: None,
            cost: crate::ResourceDelta::default(),
            notes: vec!["literal oracle".into()],
        };
        let cause = Some(crate::CausedBy::Action(if wrong_cause { 8 } else { 7 }));
        let (id, _, _) = World::preview_next_event_id(stage.next_event_id, stage.next_event_id_era);
        let source = WorldEvent {
            id,
            time: stage.now,
            caused_by: cause,
            body: WorldEventBody::RuleDecisionRecorded(record.clone()),
        };
        let paid = backend
            .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
            .unwrap();
        let before = stage.events.len();
        let next = stage.next_event_id;
        let result = stage.append_indexed_rule_event(&backend, 7, paid);
        if wrong_cause {
            assert!(result.is_err());
            assert_eq!(stage.events.len(), before);
            assert_eq!(stage.next_event_id, next);
            assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        } else {
            assert_eq!(result.unwrap(), id);
            let mut hot = World::new();
            hot.next_event_id = next;
            hot.state.time = stage.now;
            hot.record_rule_decision(record, Some(crate::CausedBy::Action(7)))
                .unwrap();
            assert_eq!(
                stage.events.last().unwrap(),
                hot.journal.events.last().unwrap()
            );
            assert!(!backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        }
    }
}

#[test]
fn core_actor_event_domain_keeps_module_domain_closed_and_checks_action_link() {
    for case in 0..4 {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(World::new(), &pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
        let body = if case == 2 {
            WorldEventBody::ModuleEmitted(ModuleEmitEvent {
                module_id: "wrong-domain".into(),
                trace_id: "trace".into(),
                kind: "data".into(),
                payload: json!(null),
            })
        } else {
            WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                action_id: if case == 1 { 8 } else { 7 },
                reason: crate::RejectReason::AgentNotFound {
                    agent_id: "absent".into(),
                },
            })
        };
        let mut source = module_event(&stage, body);
        if case != 3 {
            source.caused_by = Some(crate::CausedBy::Action(7));
        }
        let event = backend
            .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
            .unwrap();
        let prefix = (
            stage.next_event_id,
            stage.next_event_id_era,
            stage.events.len(),
        );
        let checked = Cell::new(false);
        let applied = Cell::new(false);
        let result = stage.append_indexed_core_actor_event_using(
            &backend,
            7,
            event,
            |actual, value| {
                checked.set(true);
                assert_eq!(value, &source);
                assert_eq!(actual.next_event_id, prefix.0);
                Ok(())
            },
            |_, _| {
                applied.set(true);
                Ok(())
            },
        );
        if case == 0 {
            assert!(result.is_ok());
            assert!(checked.get() && applied.get());
            assert_eq!(stage.events.len(), prefix.2 + 1);
            assert_eq!(stage.events.last(), Some(&source));
        } else {
            assert!(result.is_err());
            assert!(!checked.get() && !applied.get());
            assert_eq!(
                (
                    stage.next_event_id,
                    stage.next_event_id_era,
                    stage.events.len()
                ),
                prefix
            );
            assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
        }
    }
}

#[test]
fn core_actor_precheck_preserves_original_failure_before_capacity_admission() {
    const LIMIT: usize = 128 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
    let mut source = module_event(
        &stage,
        WorldEventBody::Domain(crate::DomainEvent::AgentMoved {
            agent_id: "actor".into(),
            from: GeoPos::new(0, 0, 0),
            to: GeoPos::new(1, 0, 0),
        }),
    );
    source.caused_by = Some(crate::CausedBy::Action(7));
    let event = backend
        .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
        .unwrap();
    let blocker = memory
        .reserve(LIMIT - memory.used(), MemoryClass::Ordinary)
        .unwrap();
    let prefix = (
        stage.next_event_id,
        stage.next_event_id_era,
        stage.events.len(),
        stage.events.capacity(),
    );
    let applied = Cell::new(false);
    let error = stage
        .append_indexed_core_actor_event_using(
            &backend,
            7,
            event,
            |actual, _| {
                assert_eq!(actual.next_event_id_era, prefix.1);
                Err(PagedActionError::Invalid("original movement-era gate"))
            },
            |_, _| {
                applied.set(true);
                Ok(())
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        PagedActionError::Invalid("original movement-era gate")
    ));
    assert!(!applied.get());
    assert_eq!(
        (
            stage.next_event_id,
            stage.next_event_id_era,
            stage.events.len(),
            stage.events.capacity()
        ),
        prefix
    );
    assert!(backend.with_io(|_, _, _, ctx| ctx.is_poisoned()));
    drop(blocker);
}

#[test]
fn factory_depreciation_storage_checks_real_metadata_and_domain_before_callbacks() {
    for case in 0..4 {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let pages = pages(&memory);
        let owner = owner(World::new(), &pages);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed(owner_world(&owner), &backend).unwrap();
        let body = if case == 2 {
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: "module".into(),
                trace_id: "state".into(),
                state: Vec::new(),
            })
        } else {
            WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged {
                factory_id: "factory".into(),
                previous_durability_ppm: 700_000,
                durability_ppm: 699_000,
                reason: "depreciation_tick".into(),
            })
        };
        let mut source = module_event(&stage, body);
        if case == 1 {
            source.caused_by = Some(crate::CausedBy::Action(7));
        }
        if case == 3 {
            source.time = source.time.saturating_add(1);
        }
        let event = backend
            .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&source, 1 << 20))
            .unwrap();
        let prechecked = Cell::new(false);
        let applied = Cell::new(false);
        let result = stage.append_indexed_factory_depreciation_using(
            &backend,
            event,
            |_, _| {
                prechecked.set(true);
                Ok(())
            },
            |_, _| {
                applied.set(true);
                Ok(())
            },
        );
        if case == 0 {
            assert_eq!(result.unwrap(), source.id);
            assert!(prechecked.get() && applied.get());
            assert_eq!(stage.indexed_events_for_test(), &[source]);
        } else {
            assert!(result.is_err());
            assert!(!prechecked.get() && !applied.get());
            assert!(stage.indexed_events_for_test().is_empty());
            backend.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
        }
    }
}
