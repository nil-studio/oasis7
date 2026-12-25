use super::*;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_formal_protocol::incremental_execution::TransactionLimits;
use std::sync::{Arc, atomic::Ordering};
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000_000,
        read_bytes_remaining: 64 << 30,
        write_bytes_remaining: 64 << 30,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 4_000_000_000,
        bytes_remaining: 64 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn a(id: u64) -> ActionEnvelope {
    ActionEnvelope {
        id,
        action: crate::events::Action::MoveAgent {
            agent_id: format!("agent-{id}"),
            to: GeoPos::new(1, 2, 3),
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 4096,
        max_writes: 1024,
        max_facts: 8,
        max_pending_node_bytes: 16 << 20,
    }
}
fn initial(p: &Pages, records: &VecDeque<ActionEnvelope>) -> RootSetV1 {
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&p.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    (*bootstrap_indexed_actions(
        &RootSetV1::empty("indexed".into(), [4; 32]).unwrap(),
        records,
        ActionOwnerMetadata {
            next_id: 77,
            era: 9,
            evicted: 0,
        },
        p,
        &mut p.clone(),
        &mut ctx,
    )
    .unwrap())
    .clone()
}
fn change(p: &Pages, roots: RootSetV1, edits: Vec<IndexedActionEdit<'_>>) -> RootSetV1 {
    let base = parent(roots);
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], p, &p.memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&p.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    for e in edits {
        edit_indexed_actions(&mut tx, p, &mut p.clone(), &mut ctx, e, 1 << 20).unwrap();
    }
    let guard = tx.guard();
    let done = tx.seal(&guard, &fence, 1).unwrap();
    for n in &done.new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                p.memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    done.record.after.clone()
}
fn read(p: &Pages, r: RootSetV1) -> Vec<ActionEnvelope> {
    let v = SnapshotView::new(Arc::new(r), Arc::new(p.clone())).unwrap();
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&p.memory, &mut quota, work(), 1_000_000, || false).unwrap();
    (*v.indexed_action_snapshot(&mut ctx, 8 << 20).unwrap()).clone()
}
#[test]
fn value_only_source_keeps_merkle_qualification_separate_and_rejects_bad_receipts() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Receipt {
        Valid,
        ForeignPool,
        Undercharged,
    }
    struct Values<'a> {
        pages: &'a Pages,
        foreign: &'a MemoryBudget,
        receipt: Receipt,
    }
    // Deliberately implements only the Value interface: Merkle qualification
    // belongs to the separate transaction source, not to this reader.
    impl ValueNodeReader for Values<'_> {
        fn read_node(
            &self,
            id: &[u8; 32],
            max: usize,
            memory: &MemoryBudget,
            class: MemoryClass,
        ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
            assert_eq!(class, MemoryClass::Ordinary);
            let node = ValueNodeReader::read_node(self.pages, id, max, memory, class)?;
            if self.receipt == Receipt::Valid {
                return Ok(node);
            }
            // Inject genuinely wrong ownership/coverage, not wrong content:
            // the original valid node remains paid in Pages throughout.
            let bytes = node.to_vec();
            let (pool, paid) = match self.receipt {
                Receipt::ForeignPool => (self.foreign, bytes.capacity()),
                Receipt::Undercharged => (memory, 0),
                Receipt::Valid => unreachable!(),
            };
            Ok(Arc::new(
                pool.reserve(paid, class)
                    .map_err(ValueTreeError::Memory)?
                    .retain(bytes),
            ))
        }
    }
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(128 << 20, 0).unwrap();
    let pages = Pages::new(&memory);
    let roots = initial(&pages, &VecDeque::from([a(41)]));
    let retained = memory.used();
    for receipt in [Receipt::Valid, Receipt::ForeignPool, Receipt::Undercharged] {
        let source = Values {
            pages: &pages,
            foreign: &foreign,
            receipt,
        };
        let mut tx =
            ExecutionTransaction::begin(parent(roots.clone()), [9; 32], &pages, &memory, limits())
                .unwrap();
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 10_000, || false).unwrap();
        let result = read_indexed_action_front(&mut tx, &source, &mut ctx, 1 << 20);
        if receipt == Receipt::Valid {
            let action = result.unwrap().unwrap();
            assert_eq!(*action, a(41));
            assert!(action.uses_budget(&memory));
            drop(action);
        } else {
            assert!(matches!(
                result,
                Err(ControlPageError::Value(ValueTreeError::Invalid(
                    "uncharged or wrong value root"
                )))
            ));
        }
        drop(ctx);
        drop(tx);
        assert_eq!(memory.used(), retained, "{receipt:?}");
        assert_eq!(foreign.used(), 0);
    }
}
#[test]
fn snapshot_index_workspace_is_admitted_before_any_source_io() {
    const CAPACITY: usize = 128 << 20;
    let memory = MemoryBudget::new(CAPACITY, 0).unwrap();
    let pages = Pages::new(&memory);
    let roots = initial(&pages, &VecDeque::from([a(51)]));
    let view = SnapshotView::new(Arc::new(roots), Arc::new(pages.clone())).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 10_000, || false).unwrap();
    let retained = memory.used();
    let pressure = memory
        .reserve(
            CAPACITY - retained - (PHASE_BYTES - 1),
            MemoryClass::Ordinary,
        )
        .unwrap();
    pages.reads.store(0, Ordering::SeqCst);
    assert!(matches!(
        view.indexed_action_snapshot(&mut ctx, 1 << 20),
        Err(ControlPageError::Value(ValueTreeError::Memory(_)))
    ));
    assert_eq!(pages.reads.load(Ordering::SeqCst), 0);
    assert!(ctx.is_poisoned());
    drop(pressure);
    assert_eq!(memory.used(), retained);
}
#[test]
fn sparse_identity_chains_remove_all_duplicates_and_unlink_first_middle_tail() {
    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let input: VecDeque<_> = (0..129)
        .map(|i| a(if i % 32 == 0 { 7 } else { 1000 + i }))
        .collect();
    let old = initial(&p, &input);
    assert_eq!(
        read(&p, old.clone()),
        input.iter().cloned().collect::<Vec<_>>()
    );
    // A real B1 locator delete consumes the same index transaction: remove
    // the middle sparse bucket without walking or reordering its neighbors.
    let base = parent(old.clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 10000, || false).unwrap();
    let current = schema(&mut tx, &p, &mut ctx).unwrap();
    let bucket: Bucket = index_read(&mut tx, &p, &index_key(7, Some(2)), &mut ctx)
        .unwrap()
        .unwrap();
    let loc = bucket.rows[0];
    edit_control_queue(
        &mut tx,
        &p,
        &mut p.clone(),
        &mut ctx,
        ControlQueueEdit::Remove(&loc),
    )
    .unwrap();
    remove_index(
        &mut TxIndex {
            tx: &mut tx,
            source: &p,
            sink: &mut p.clone(),
            ctx: &mut ctx,
        },
        7,
        loc,
    )
    .unwrap();
    index_save(
        &mut tx,
        &mut p.clone(),
        CATALOG.to_vec(),
        Some(&Catalog {
            version: 1,
            records: current.4 - 1,
        }),
        &mut ctx,
    )
    .unwrap();
    let guard = tx.guard();
    let done = tx.seal(&guard, &fence, 1).unwrap();
    for n in &done.new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&n.bytes).as_bytes(),
                memory
                    .reserve(n.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(n.bytes.clone()),
            )
            .unwrap();
    }
    let middle = done.record.after.clone();
    drop(done);
    assert_eq!(read(&p, middle.clone()).len(), 128);
    drop(ctx);
    let next = change(&p, middle, vec![IndexedActionEdit::RemoveId(7)]);

    assert_eq!(
        read(&p, next.clone()),
        input
            .iter()
            .filter(|a| a.id != 7)
            .cloned()
            .collect::<Vec<_>>()
    );
    assert_eq!(read(&p, old), input.iter().cloned().collect::<Vec<_>>());
    let last = a(7);
    let next = change(
        &p,
        next,
        vec![
            IndexedActionEdit::Append(&last),
            IndexedActionEdit::PopFront,
        ],
    );
    let v = read(&p, next);
    assert_eq!(v.last().unwrap().id, 7);
    assert_eq!(v.len(), 124);
    drop(p);
    // The exact revision guard deliberately retains its charged identity.
    assert!(memory.used() > 0);
    drop(guard);
    assert_eq!(memory.used(), 0);
}
#[test]
fn append_pop_and_identity_removal_share_one_prefix_and_failed_work_cannot_seal() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = initial(&p, &VecDeque::new());
    let mut v = a(19);
    v.action = crate::events::Action::WorldServiceIntent {
        request: serde_json::json!({"fraction":1.25}),
    };
    let next = change(
        &p,
        roots.clone(),
        vec![
            IndexedActionEdit::Append(&v),
            IndexedActionEdit::Append(&v),
            IndexedActionEdit::RemoveId(19),
            IndexedActionEdit::Append(&v),
        ],
    );
    assert_eq!(read(&p, next), vec![v.clone()]);
    let base = parent(roots.clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 2, || false).unwrap();
    assert_indexed_actions_err(
        &edit_indexed_actions(
            &mut tx,
            &p,
            &mut p.clone(),
            &mut ctx,
            IndexedActionEdit::Append(&v),
            1 << 20,
        ),
        "edit_indexed_actions( &mut tx, &p, &mut p.clone(), &mut ctx, IndexedA...",
    );
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert_indexed_actions_err(&tx.seal(&guard, &fence, 1), "tx.seal(&guard, &fence, 1)");
    assert!(read(&p, roots).is_empty());
}
#[test]
fn schema_missing_catalog_head_unknown_version_and_existing_scheduler_fail_closed() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = initial(&p, &VecDeque::from([a(3)]));
    for (k, unknown) in [
        (SCHEMA.to_vec(), false),
        (CATALOG.to_vec(), false),
        (key(ControlFamilyV1::PendingActions, None), false),
        (index_key(3, None), false),
        (SCHEMA.to_vec(), true),
    ] {
        let mut quota = io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 10000, || false).unwrap();
        let before = reader::lookup(roots.state_root(NS), &p, &k, &mut ctx).unwrap();
        let after = if unknown {
            let mut schema: Schema = decode(&p, &before.unwrap(), &mut ctx).unwrap();
            schema.version = 9;
            Some(writer::small(&schema, &mut p.clone(), &mut ctx).unwrap())
        } else {
            None
        };
        let delta = reader::build_state_delta(
            &p,
            roots.state_root(NS).clone(),
            vec![StateWriteV1 {
                key: k,
                before,
                after,
            }],
            2 << 20,
            &mut ctx,
        )
        .unwrap();
        bootstrap::put_delta(delta.delta(), &mut p.clone(), &mut ctx).unwrap();
        let mut bad_root = roots.clone();
        *bad_root
            .state
            .iter_mut()
            .find(|r| r.namespace == NS)
            .unwrap() = delta.delta().after.clone();
        let v = SnapshotView::new(Arc::new(bad_root), Arc::new(p.clone())).unwrap();
        assert_indexed_actions_err(
            &v.indexed_action_snapshot(&mut ctx, 1 << 20),
            "v.indexed_action_snapshot(&mut ctx, 1 << 20)",
        );
        assert!(ctx.is_poisoned());
    }
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 10000, || false).unwrap();
    assert_indexed_actions_err(
        &bootstrap_indexed_actions(
            &roots,
            &VecDeque::new(),
            ActionOwnerMetadata {
                next_id: 1,
                era: 0,
                evicted: 0,
            },
            &p,
            &mut p.clone(),
            &mut ctx,
        ),
        "bootstrap_indexed_actions( &roots, &VecDeque::new(), ActionOwnerMetad...",
    );
    assert_eq!(read(&p, roots).len(), 1);
}
#[test]
fn zero_io_foreign_pool_cancel_and_panics_are_sticky_without_output_or_partial_root() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = initial(&p, &VecDeque::from([a(1)]));
    let view = SnapshotView::new(Arc::new(roots), Arc::new(p.clone())).unwrap();
    let mut quota = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    let n = p.reads.load(Ordering::SeqCst);
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || false).unwrap();
    assert_indexed_actions_err(
        &view.indexed_action_snapshot(&mut ctx, 1 << 20),
        "view.indexed_action_snapshot(&mut ctx, 1 << 20)",
    );
    assert_eq!(p.reads.load(Ordering::SeqCst), n);
    assert!(ctx.is_poisoned());
    drop(ctx);
    let foreign = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&foreign, &mut quota, work(), 1000, || false).unwrap();
    assert_indexed_actions_err(
        &view.indexed_action_snapshot(&mut ctx, 1 << 20),
        "view.indexed_action_snapshot(&mut ctx, 1 << 20)",
    );
    drop(ctx);
    assert_eq!(foreign.used(), 0);
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1000, || true).unwrap();
    assert_indexed_actions_err(
        &view.indexed_action_snapshot(&mut ctx, 1 << 20),
        "view.indexed_action_snapshot(&mut ctx, 1 << 20)",
    );
    assert!(ctx.is_poisoned());
    drop(ctx);
    let mut quota = io();
    let mut ctx =
        ControlPageContext::new(&memory, &mut quota, work(), 1000, || panic!("cancel panic"))
            .unwrap();
    assert_indexed_actions_err(
        &std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            view.indexed_action_snapshot(&mut ctx, 1 << 20)
        })),
        "std::panic::catch_unwind(std::panic::AssertUnwindSafe( || view.indexe...",
    );
    assert!(ctx.is_poisoned());
}

#[test]
fn other_namespace_is_retained_while_empty_scheduler_bootstraps_atomically() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let mut roots = RootSetV1::empty("other-namespaces".into(), [9; 32]).unwrap();
    let mut quota = io();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 10000, || false).unwrap();
    let id = writer::small(&17u64, &mut p.clone(), &mut ctx).unwrap();
    let ns = StateNamespaceV1::Business;
    let delta = reader::build_state_delta(
        &p,
        roots.state_root(ns).clone(),
        vec![StateWriteV1 {
            key: b"retained-business".to_vec(),
            before: None,
            after: Some(id),
        }],
        2 << 20,
        &mut ctx,
    )
    .unwrap();
    bootstrap::put_delta(delta.delta(), &mut p.clone(), &mut ctx).unwrap();
    *roots.state.iter_mut().find(|r| r.namespace == ns).unwrap() = delta.delta().after.clone();
    let before = roots.clone();
    let result = bootstrap_indexed_actions(
        &roots,
        &VecDeque::new(),
        ActionOwnerMetadata {
            next_id: 7,
            era: 2,
            evicted: 4,
        },
        &p,
        &mut p.clone(),
        &mut ctx,
    )
    .unwrap();
    assert_eq!(result.state_root(ns), before.state_root(ns));
    assert_eq!(result.height, before.height);
    assert_eq!(result.simulation_tick, before.simulation_tick);
    assert_eq!(result.state_root(NS).leaf_count, 3);
    assert!(read(&p, (*result).clone()).is_empty());
}

fn assert_indexed_actions_err<T, E: std::fmt::Debug>(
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
