use super::*;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::incremental_execution::{RootSetV1, TransactionLimits};

fn entries(tx: &ExecutionTransaction<'_, Pages>) -> usize {
    let mut left = EXECUTION_MAX_READS;
    tx.visit_pending_writes::<ControlPageError>(
        StateNamespaceV1::Effects,
        &mut left,
        || Ok(()),
        |_, _, _| Ok(()),
    )
    .unwrap();
    EXECUTION_MAX_READS - left
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 34,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 64 << 10,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: EXECUTION_MAX_READS,
        max_writes: EXECUTION_MAX_WRITES,
        max_facts: 8,
        max_pending_node_bytes: 64 << 20,
    }
}
#[test]
fn frozen_prefix_keeps_tombstones_and_current_values_without_registering_hash_reads() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = super::super::tests::change(
        &p,
        RootSetV1::empty("effects-prefix".into(), [7; 32]).unwrap(),
        |tree| {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
            for key in ["a", "b", "z"] {
                let value = writer::small(&key, tree.sink, tree.ctx)?;
                tree.put(key, value, true)?;
            }
            Ok(())
        },
    )
    .unwrap();
    let base = parent(roots);
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut sink = p.clone();
    let (removed, updated) = {
        let mut tree = OrderIo::new(&mut tx, &p, &mut sink, &mut ctx, OrderKind::Links).unwrap();
        let a = tree.find(b"a").unwrap().unwrap();
        tree.delete("a").unwrap();
        let value = writer::small(&77, tree.sink, tree.ctx).unwrap();
        tree.put("b", value, true).unwrap();
        tree.put("x", value, true).unwrap();
        (a.id, tree.find(b"b").unwrap().unwrap())
    };
    // The inspection allowance must include these unchanged/missing reads,
    // not merely the handful of changed final writes delivered to the visitor.
    for n in 0u64..1100 {
        tx.read(StateNamespaceV1::Effects, &n.to_be_bytes())
            .unwrap();
    }
    let before = entries(&tx);
    assert!(before > EXECUTION_MAX_WRITES);
    let before_fee = memory.used();
    let before_visits = ctx.work.as_ref().unwrap().visits_remaining;
    let mut prefix = FrozenEffectsPrefix::new(&tx, &p, &mut ctx, &live).unwrap();
    let inspected_work = before_visits - prefix.ctx.work.as_ref().unwrap().visits_remaining;
    assert!(inspected_work >= before as u64 + 2);
    let actual_owned_capacity = prefix.delta.capacity() * std::mem::size_of::<Delta>()
        + prefix.delta.iter().map(|d| d.key.capacity()).sum::<usize>();
    assert!(memory.used() >= before_fee + actual_owned_capacity);
    assert_eq!(
        prefix.lookup(&OrderKind::Links.key(Some(removed))).unwrap(),
        None
    );
    assert_eq!(
        prefix
            .lookup(&OrderKind::Links.anchor(updated.id, true))
            .unwrap(),
        Some(updated.payload)
    );
    assert_eq!(
        prefix
            .order(OrderKind::Links)
            .inorder(|_, _| Ok(()))
            .unwrap(),
        3
    );
    assert_eq!(entries(&tx), before);
    prefix.finish(&live).unwrap();
    assert_eq!(entries(&tx), before);
    assert_eq!(memory.used(), before_fee);
}

fn stream_encoded_key(encoded: &[u8], utf8_bytes: usize) -> Result<Vec<u8>> {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let base = parent(RootSetV1::empty("effects-key-shape".into(), [7; 32]).unwrap());
    let live = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], &p, &memory, limits()).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let mut sink = p.clone();
    let node = {
        let mut tree = OrderIo::new(&mut tx, &p, &mut sink, &mut ctx, OrderKind::Links)?;
        tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
        let payload = writer::small(&7, tree.sink, tree.ctx)?;
        tree.put("placeholder", payload, true)?;
        let mut n = tree.find(b"placeholder")?.unwrap();
        let mut raw = ValueStreamWriter::new(
            tree.sink,
            &memory,
            &mut *tree.ctx.io,
            encoded.len() as u64,
            || false,
        )?;
        raw.write_all(encoded)?;
        n.key = raw.finish()?.digest()?;
        n.key_bytes = utf8_bytes as u64;
        tree.write(n.id, Some(n))?;
        n
    };
    let mut output = Vec::new();
    let result = tx.contribute(|tx| {
        ctx.run(|ctx| {
            let mut prefix = FrozenEffectsPrefix::new(tx, &p, ctx, &live)?;
            prefix
                .order(OrderKind::Links)
                .stream_key(node, &mut output)?;
            prefix.finish(&live)
        })
    });
    if let Err(err) = &result {
        assert!(!format!("{err:?}").is_empty());
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_effects_prefix_err(tx.seal(&guard, &live, 1), "tx.seal(&guard, &live, 1)");
    }
    result.map(|_| output)
}

#[test]
fn canonical_key_text_rejects_valid_cids_with_invalid_utf8_and_keeps_cross_chunk_unicode() {
    for body in [
        &[0x80][..],
        &[0xc0, 0xaf],
        &[0xe0, 0x80, 0xaf],
        &[0xed, 0xa0, 0x80],
        &[0xf4, 0x90, 0x80, 0x80],
        &[0xe2, 0x82],
    ] {
        let mut encoded = vec![0x60 | body.len() as u8];
        encoded.extend_from_slice(body);
        assert_effects_prefix_err(
            stream_encoded_key(&encoded, body.len()),
            &format!("invalid text {body:?}"),
        );
    }
    // A three-byte CBOR header places the first byte of é at output offset255.
    let text = format!("{}é{}", "a".repeat(252), "b".repeat(9));
    let expected = serde_cbor::to_vec(&text).unwrap();
    assert_eq!(expected[255], 0xc3);
    assert_eq!(stream_encoded_key(&expected, text.len()).unwrap(), expected);
    assert_eq!(stream_encoded_key(&[0x60], 0).unwrap(), [0x60]);
}

#[test]
fn runtime_work_gate_uses_the_same_counter_and_sticks_on_short_budget_or_cancel() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut budget = work();
    budget.visits_remaining = 3;
    budget.bytes_remaining = 7;
    let mut ctx = ControlPageContext::new(&memory, &mut io, budget, 10, || false).unwrap();
    ctx.qualify_owned_control_allocations().unwrap();
    ctx.charge_work(2, 5).unwrap();
    assert_eq!(
        (
            ctx.work.as_ref().unwrap().visits_remaining,
            ctx.work.as_ref().unwrap().bytes_remaining
        ),
        (1, 2)
    );
    assert_effects_prefix_err(ctx.charge_work(1, 3), "ctx.charge_work(1, 3)");
    assert!(ctx.is_poisoned());
    assert_effects_prefix_err(ctx.charge_work(0, 0), "ctx.charge_work(0, 0)");
    let mut depth_io = quota();
    let mut depth_work = work();
    depth_work.max_depth = 3;
    let mut depth_ctx =
        ControlPageContext::new(&memory, &mut depth_io, depth_work, 10, || false).unwrap();
    depth_ctx.charge_work_at_depth(1, 1, 3).unwrap();
    assert_effects_prefix_err(
        depth_ctx.charge_work_at_depth(0, 0, 4),
        "depth_ctx.charge_work_at_depth(0, 0, 4)",
    );
    assert!(depth_ctx.is_poisoned());
    for kind in 0..3 {
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10, || false).unwrap();
        let n = match kind {
            0 => ctx.event_json_map_allocation_bytes(10),
            1 => ctx.event_action_set_allocation_bytes(10),
            _ => ctx.event_signature_map_allocation_bytes(10),
        }
        .unwrap();
        assert!(n > 0);
        let overflow = match kind {
            0 => ctx.event_json_map_allocation_bytes(usize::MAX),
            1 => ctx.event_action_set_allocation_bytes(usize::MAX),
            _ => ctx.event_signature_map_allocation_bytes(usize::MAX),
        };
        assert_effects_prefix_err(overflow, "overflow");
        assert!(ctx.is_poisoned());
    }
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 10, || true).unwrap();
    assert_effects_prefix_err(
        ctx.qualify_owned_control_allocations(),
        "ctx.qualify_owned_control_allocations()",
    );
    assert!(ctx.is_poisoned());
}

#[test]
fn repeated_frozen_node_and_anchors_reuse_verified_io_but_recheck_guard() {
    use std::sync::atomic::Ordering as AtomicOrdering;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = super::super::tests::change(
        &p,
        RootSetV1::empty("read-reuse".into(), [7; 32]).unwrap(),
        |tree| {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
            for key in ["a", "b", "c"] {
                let payload = writer::small(&key, tree.sink, tree.ctx)?;
                tree.put(key, payload, false)?;
            }
            Ok(())
        },
    )
    .unwrap();
    let base = parent(roots);
    let live = base.fence().unwrap();
    let tx = ExecutionTransaction::begin(base, [9; 32], &p, &memory, limits()).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let baseline = memory.used();
    let mut prefix = FrozenEffectsPrefix::new(&tx, &p, &mut ctx, &live).unwrap();
    {
        let mut order = prefix.order(OrderKind::Links);
        let head = order.head().unwrap();
        let node = order.read(head.root).unwrap();
        let first = p.reads.load(AtomicOrdering::SeqCst);
        assert!(first > 0, "first verification reaches the actual source");
        order.read(node.id).unwrap();
        order.anchor(node, false).unwrap();
        order.anchor(node, true).unwrap();
        assert_eq!(
            p.reads.load(AtomicOrdering::SeqCst),
            first,
            "same immutable node and both direct anchors must not be reread"
        );
        let mut forged = node;
        forged.key[0] ^= 1;
        assert_effects_prefix_err(
            order.anchor(forged, false),
            "cached identity must bind every node field",
        );
        order.prefix.ctx.poisoned = true;
        let before = p.reads.load(AtomicOrdering::SeqCst);
        assert_effects_prefix_err(
            order.read(node.id),
            "a cache hit never bypasses the source/guard check",
        );
        assert_eq!(p.reads.load(AtomicOrdering::SeqCst), before);
    }
    drop(prefix);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn direct_prefix_retires_only_its_new_state_workspace_on_finish_and_unwind() {
    for existing in [false, true] {
        for unwind in [false, true] {
            let memory = MemoryBudget::new(256 << 20, 0).unwrap();
            let pages = Pages::new(&memory);
            let roots = super::super::tests::change(
                &pages,
                RootSetV1::empty("prefix-workspace-lifetime".into(), [7; 32]).unwrap(),
                |tree| tree.save(OrderKind::Links.key(None), Some(&OrderHead::default())),
            )
            .unwrap();
            let state = roots.state_root(StateNamespaceV1::Effects).clone();
            let base = parent(roots);
            let live = base.fence().unwrap();
            let tx = ExecutionTransaction::begin(base, [9; 32], &pages, &memory, limits()).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let head = OrderKind::Links.key(None);
            if existing {
                let before = memory.used();
                assert!(
                    reader::lookup(&state, &pages, &head, &mut ctx)
                        .unwrap()
                        .is_some()
                );
                assert_eq!(memory.used(), before + 64 * 1024);
            }
            let baseline = memory.used();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ctx.run(|ctx| {
                    let mut prefix = FrozenEffectsPrefix::new(&tx, &pages, ctx, &live)?;
                    assert!(prefix.lookup(&head)?.is_some());
                    assert!(prefix.ctx.state_data.is_some());
                    if unwind {
                        panic!("direct prefix unwind after actual State lookup");
                    }
                    prefix.finish(&live)
                })
            }));
            if unwind {
                assert_effects_prefix_err(result, "result");
                assert!(ctx.is_poisoned());
            } else {
                result.unwrap().unwrap();
                assert!(!ctx.is_poisoned());
            }
            assert_eq!(ctx.state_data.is_some(), existing);
            assert_eq!(
                memory.used(),
                baseline,
                "existing={existing}, unwind={unwind}"
            );
            drop(ctx);
            drop(tx);
            drop(pages);
            assert_eq!(memory.used(), 0);
        }
    }
}

fn assert_effects_prefix_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected effects prefix validation rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
