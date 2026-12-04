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
