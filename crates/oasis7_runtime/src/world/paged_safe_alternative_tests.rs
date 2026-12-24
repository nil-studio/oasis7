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
    // The real index permits multiple originals with one ActionId (rolling
    // identity reuse). Exercise physical all-by-ID deletion, not a lazy mask.
    let original = hot.pending_actions.front().unwrap().clone();
    hot.pending_actions.push_back(original.clone());
    backend.with_io(|tx, source, sink, ctx| {
        edit_indexed_actions(
            tx,
            source,
            sink,
            ctx,
            IndexedActionEdit::Append(&original),
            1 << 20,
        )
        .unwrap();
        assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 2);
    });
    hot.refresh_capability_authorization_root().unwrap();
    hot.step().unwrap();
    let (key, record) = hot
        .capability_revocation_state
        .safe_alternatives
        .iter()
        .next()
        .unwrap();
    let outcome = Event::SafeAlternativeOutcomeRecorded {
        key: key.clone(),
        action_id: original.id,
        event_id: record["outcome"]["event_id"].as_u64().unwrap(),
    };
    // The ordinary replay dispatcher has already installed these actual
    // journal originals before it reaches the outcome authorization event.
    cold.state_mut().world.journal = hot.journal.clone();
    apply(&mut hot, &mut cold.state_mut().world, &backend, &outcome);
    backend.with_io(|tx, source, _, ctx| {
        assert_eq!(indexed_action_count(tx, source, ctx).unwrap(), 0)
    });
    apply(&mut hot, &mut cold.state_mut().world, &backend, &outcome);
    drop(backend);
    assert!(!ctx.is_poisoned());
    drop(ctx);
    drop(tx);
    drop(cold);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn indexed_safe_alternative_error_and_cancel_poison_actual_transaction_without_world_install() {
    let (base_hot, base_private) = fixture();
    for cancel in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let (hot, private) = (base_hot.clone(), base_private.clone());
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
        let error = cold
            .state_mut()
            .world
            .apply_indexed_safe_alternative(
                &Event::SafeAlternativeCommandRecorded { signed },
                &backend,
                1 << 20,
            )
            .unwrap_err();
        if cancel {
            assert!(
                matches!(
                    &error,
                    PagedActionError::Page(ControlPageError::Value(
                        oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                    ))
                ),
                "{error:?}"
            );
        } else {
            assert!(
                matches!(
                    &error,
                    PagedActionError::World(crate::WorldError::DistributedValidationFailed { .. })
                ),
                "{error:?}"
            );
        }
        drop(backend);
        assert!(ctx.is_poisoned());
        assert_eq!(cold.state().world.snapshot(), before);
        let guard = tx.guard();
        assert_safe_alternative_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        drop(guard);
        drop(ctx);
        drop(cold);
        drop(sink);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}

struct IoSource {
    pages: Pages,
    fail_value: Cell<bool>,
}
impl MerkleNodeReader for IoSource {
    type Node = super::tests::Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.pages.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> Result<Option<Self::Node>, String> {
        <Pages as MerkleNodeReader>::read_node(&self.pages, id, max)
    }
}
impl ValueNodeReader for IoSource {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> Result<
        Arc<ReservedValue<Vec<u8>>>,
        oasis7_formal_protocol::incremental_value::ValueTreeError,
    > {
        if self.fail_value.get() {
            return Err(
                oasis7_formal_protocol::incremental_value::ValueTreeError::Io(
                    std::io::ErrorKind::ConnectionReset.into(),
                ),
            );
        }
        <Pages as ValueNodeReader>::read_node(&self.pages, id, max, memory, class)
    }
}
#[test]
fn indexed_safe_alternative_metadata_structure_and_source_io_remain_distinct() {
    let (base_world, base_private) = fixture();
    for corrupt in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let (world, private) = (base_world.clone(), base_private.clone());
        let mut cold = owner(world, &p);
        let source = IoSource {
            pages: p.clone(),
            fail_value: Cell::new(false),
        };
        let mut tx = ExecutionTransaction::begin(
            parent(cold.roots().clone()),
            [8; 32],
            &source,
            &memory,
            limits(),
        )
        .unwrap();
        if corrupt {
            // Fault-inject an authenticated but structurally wrong CBOR value,
            // through the real ValueDAG and same-transaction Scheduler leaf.
            let root = oasis7_formal_protocol::incremental_value::write_value(
                &mut &[0u8][..],
                1,
                &mut p.clone(),
                &memory,
                &mut quota(),
                || false,
            )
            .unwrap();
            tx.write(
                oasis7_formal_protocol::incremental_state::StateNamespaceV1::Scheduler,
                b"oasis7.actions.owner.v1",
                Some(root.digest().unwrap()),
            )
            .unwrap();
        }
        let before = cold.state().world.snapshot();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut sink = p.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &source, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        source.fail_value.set(!corrupt);
        let error = cold
            .state_mut()
            .world
            .apply_indexed_safe_alternative(
                &Event::SafeAlternativeCommandRecorded {
                    signed: proposal(&private, "rejected"),
                },
                &backend,
                1 << 20,
            )
            .unwrap_err();
        match &error {
            PagedActionError::Invalid("safe alternative Scheduler structure") if corrupt => {}
            PagedActionError::Page(ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::Io(error),
            )) if !corrupt => assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset),
            _ => panic!("wrong error category: {error:?}"),
        }
        drop(backend);
        assert!(ctx.is_poisoned());
        assert_eq!(cold.state().world.snapshot(), before);
        drop(ctx);
        drop(tx);
        drop(cold);
        drop(source);
        drop(sink);
        drop(p);
        // Keep the returned error alive: structural normalization owns no
        // unpaid library String/Box; the external IO cause is unchanged.
        assert_eq!(memory.used(), 0);
        drop(error);
    }
}

#[test]
fn safe_alternative_scheduler_reader_short_work_keeps_resource_and_bounded_io() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let cold = owner(World::new(), &p);
    let before = cold.state().world.snapshot();
    let base = parent(cold.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut short = work();
    short.visits_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut q, short, 1_000_000, || false).unwrap();
    let reads = p.reads.load(std::sync::atomic::Ordering::SeqCst);
    let error = read_action_owner_metadata(&mut tx, &p, &mut ctx).unwrap_err();
    assert!(
        matches!(
            &error,
            ControlPageError::Value(
                oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                    "control CBOR preflight"
                )
            )
        ),
        "{error:?}"
    );
    assert!(ctx.is_poisoned());
    // The TX path prepays its separate 257-node IO bound before CBOR work.
    let actual = p.reads.load(std::sync::atomic::Ordering::SeqCst) - reads;
    assert!(actual > 0 && actual <= 259, "metadata reads: {actual}");
    assert_eq!(cold.state().world.snapshot(), before);
    let guard = tx.guard();
    assert_safe_alternative_err(
        &tx.seal_with_binding(&guard, &fence, tick),
        "tx.seal_with_binding(&guard, &fence, tick)",
    );
    drop(guard);
    drop(ctx);
    drop(cold);
    drop(p);
    assert_eq!(memory.used(), 0);
    drop(error);
}

#[test]
fn indexed_safe_alternative_append_memory_failure_retires_prepared_action_without_install() {
    const LIMIT: usize = 256 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let p = pages(&memory);
    let (mut world, private) = fixture();
    let record = world
        .apply_authenticated_safe_alternative(&proposal(&private, "partial"))
        .unwrap();
    let record = world
        .apply_authenticated_safe_alternative(&signed(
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
        ))
        .unwrap();
    let event = Event::SafeAlternativeCommandRecorded {
        signed: execute(&private, &record),
    };
    let mut cold = owner(world, &p);
    let before = cold.state().world.snapshot();
    let base = parent(cold.roots().clone());
    let fence = base.fence().unwrap();
    let tick = base.roots.simulation_tick;
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut sink = p.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    // Read-only metadata/plan fits; the actual indexed append's existing
    // 512-KiB workspace does not. No product allowance is enlarged.
    let hold = memory
        .reserve(LIMIT - memory.used() - (400 << 10), MemoryClass::Ordinary)
        .unwrap();
    let error = cold
        .state_mut()
        .world
        .apply_indexed_safe_alternative(&event, &backend, 1 << 20)
        .unwrap_err();
    assert!(matches!(
        &error,
        PagedActionError::Page(ControlPageError::Value(
            oasis7_formal_protocol::incremental_value::ValueTreeError::Memory(_)
        )) | PagedActionError::Execution(ExecutionError::Memory(_))
    ));
    drop(backend);
    assert!(ctx.is_poisoned());
    assert_eq!(cold.state().world.snapshot(), before);
    let guard = tx.guard();
    assert_safe_alternative_err(
        &tx.seal_with_binding(&guard, &fence, tick),
        "tx.seal_with_binding(&guard, &fence, tick)",
    );
    drop(guard);
    drop(hold);
    drop(ctx);
    drop(cold);
    drop(sink);
    drop(p);
    assert_eq!(memory.used(), 0);
    drop(error);
}

fn assert_safe_alternative_err<T, E: std::fmt::Debug>(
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
