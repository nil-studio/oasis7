//! Actual Scheduler/backend component banks. Registry allocations retain Hot contract.
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, work};
use super::*;
use crate::CapabilityAuthorizationEvent as Event;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::safe_alternative::tests::{execute, fixture, proposal, signed};
use oasis7_client_api::safe_alternative::SafeAlternativeOperationV1 as Op;
use std::cell::Cell;
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, p);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&p.memory, &mut q, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap()
}
fn apply<R, W, C>(
    hot: &mut World,
    cold: &mut World,
    backend: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    event: &Event,
) where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    crate::world::world_service::apply_service_authorization_event(hot, event).unwrap();
    cold.apply_indexed_safe_alternative(event, backend, 1 << 20)
        .unwrap();
    assert_eq!(
        cold.capability_revocation_state.safe_alternatives,
        hot.capability_revocation_state.safe_alternatives
    );
    assert_eq!(
        (
            cold.next_action_id,
            cold.next_action_id_era,
            cold.runtime_backpressure_stats.pending_actions_evicted
        ),
        (
            hot.next_action_id,
            hot.next_action_id_era,
            hot.runtime_backpressure_stats.pending_actions_evicted
        )
    );
    assert!(cold.pending_actions.is_empty());
    backend.with_io(|tx, source, _, ctx| {
        assert_eq!(
            indexed_action_count(tx, source, ctx).unwrap(),
            hot.pending_actions.len() as u64
        );
        let front = read_indexed_action_front(tx, source, ctx, 1 << 20).unwrap();
        assert_eq!(
            front.as_ref().map(|v| serde_cbor::to_vec(&**v).unwrap()),
            hot.pending_actions
                .front()
                .map(|v| serde_cbor::to_vec(v).unwrap())
        );
    });
}
#[test]
fn indexed_safe_alternative_signed_lifecycle_retry_rollover_and_eviction_matches_hot() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let (mut hot, private) = fixture();
    hot.runtime_memory_limits.max_pending_actions = 1;
    hot.next_action_id = u64::MAX;
    hot.next_action_id_era = 7;
    hot.submit_action(Action::MoveAgent {
        agent_id: "agent".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
    });
    let mut cold = owner(hot.clone(), &p);
    let mut tx =
        ExecutionTransaction::begin(parent(cold.roots().clone()), [8; 32], &p, &memory, limits())
            .unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut sink = p.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let p_signed = proposal(&private, "cold-request");
    apply(
        &mut hot,
        &mut cold.state_mut().world,
        &backend,
        &Event::SafeAlternativeCommandRecorded {
            signed: p_signed.clone(),
        },
    );
    let record = hot
        .capability_revocation_state
        .safe_alternatives
        .values()
        .next()
        .unwrap()
        .clone();
    let confirm = signed(
        &private,
        Op::Confirm {
            request_id: record["request_id"].as_str().unwrap().into(),
            generation: record["generation"].as_u64().unwrap(),
            candidate_id: record["candidates"][0]["candidate_id"]
                .as_str()
                .unwrap()
                .into(),
            candidate_digest: record["candidates"][0]["candidate_digest"]
                .as_str()
                .unwrap()
                .into(),
            confirmation_id: "confirm".into(),
            valid_until_tick: 15,
        },
    );
    apply(
        &mut hot,
        &mut cold.state_mut().world,
        &backend,
        &Event::SafeAlternativeCommandRecorded { signed: confirm },
    );
    let record = hot
        .capability_revocation_state
        .safe_alternatives
        .values()
        .next()
        .unwrap()
        .clone();
    let execute = Event::SafeAlternativeCommandRecorded {
        signed: execute(&private, &record),
    };
    apply(&mut hot, &mut cold.state_mut().world, &backend, &execute);
    assert_eq!(hot.next_action_id, 2);
    assert_eq!(hot.next_action_id_era, 8);
    assert_eq!(hot.runtime_backpressure_stats.pending_actions_evicted, 1);
    apply(&mut hot, &mut cold.state_mut().world, &backend, &execute);
    assert_eq!(hot.pending_actions.len(), 1);
    drop(backend);
    assert!(!ctx.is_poisoned());
    drop(ctx);
    drop(tx);
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn indexed_safe_alternative_error_and_cancel_poison_actual_transaction_without_world_install() {
    for cancel in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let (hot, private) = fixture();
        let mut cold = owner(hot, &p);
        let before = cold.state().world.snapshot();
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
        let cancelled = Cell::new(false);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || cancelled.get())
                .unwrap();
        let mut sink = p.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
        let mut signed = proposal(&private, "bad");
        if cancel {
            cancelled.set(true);
        } else {
            signed.subject_public_key = "bad".into();
        }
        assert!(
            cold.state_mut()
                .world
                .apply_indexed_safe_alternative(
                    &Event::SafeAlternativeCommandRecorded { signed },
                    &backend,
                    1 << 20
                )
                .is_err()
        );
        drop(backend);
        assert!(ctx.is_poisoned());
        assert_eq!(cold.state().world.snapshot(), before);
        let guard = tx.guard();
        assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
        drop(ctx);
        drop(cold);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}
