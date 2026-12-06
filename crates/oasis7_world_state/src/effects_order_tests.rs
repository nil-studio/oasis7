use super::*;
use crate::control_page_cbor::tests::{Pages, parent};
use oasis7_formal_protocol::incremental_execution::{RootSetV1, TransactionLimits};
use oasis7_formal_protocol::{
    incremental_state::{StateScanBudget, StateScanContext},
    incremental_value::ValueReadContext,
};
use std::{cell::RefCell, collections::BTreeSet, sync::Arc};

type Tree<'a, 'tx, 'io> = OrderIo<'a, 'tx, 'io, Pages, Pages, Pages, fn() -> bool>;

pub(super) fn change(
    p: &Pages,
    roots: RootSetV1,
    edit: impl FnOnce(&mut Tree<'_, '_, '_>) -> Result<()>,
) -> Result<RootSetV1> {
    let base = parent(roots);
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(
        base,
        [9; 32],
        p,
        &p.memory,
        TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 8,
            max_pending_node_bytes: 64 << 20,
        },
    )?;
    let mut quota = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    };
    let cancel: fn() -> bool = || false;
    let mut ctx = ControlPageContext::new(
        &p.memory,
        &mut quota,
        CanonicalCborWorkV1 {
            visits_remaining: 10_000_000,
            bytes_remaining: 1 << 34,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 64 << 10,
        },
        100_000,
        cancel,
    )?;
    let mut sink = p.clone();
    let result = tx.contribute(|tx| {
        ctx.run(|ctx| {
            let mut tree = OrderIo::new(tx, p, &mut sink, ctx, OrderKind::Links)?;
            edit(&mut tree)
        })
    });
    if let Err(error) = result {
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(tx.seal(&guard, &fence, 1).is_err());
        return Err(error);
    }
    let guard = tx.guard();
    let sealed = tx.seal(&guard, &fence, 1)?;
    for node in &sealed.new_nodes {
        p.clone().put_node(
            *blake3::hash(&node.bytes).as_bytes(),
            p.memory
                .reserve(node.bytes.len(), MemoryClass::Ordinary)?
                .retain(node.bytes.clone()),
        )?;
    }
    Ok(sealed.record.after.clone())
}

// Observe only the ordinary State and Value traversals. No Effects-specific
// CID recognizer and no copy of the original cache are allowed here.
struct ClosureReads<'a> {
    source: &'a Pages,
    seen: RefCell<BTreeSet<[u8; 32]>>,
}
impl MerkleNodeReader for ClosureReads<'_> {
    type Node = crate::control_page_cbor::tests::Node;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.source.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(MemoryClass::Ordinary)
    }
    fn read_node(&self, id: &str, max: usize) -> std::result::Result<Option<Self::Node>, String> {
        let result = MerkleNodeReader::read_node(self.source, id, max)?;
        if result.is_some() {
            self.seen.borrow_mut().insert(
                *blake3::Hash::from_hex(id)
                    .map_err(|e| e.to_string())?
                    .as_bytes(),
            );
        }
        Ok(result)
    }
}
impl ValueNodeReader for ClosureReads<'_> {
    fn read_node(
        &self,
        id: &[u8; 32],
        max: usize,
        memory: &MemoryBudget,
        class: MemoryClass,
    ) -> std::result::Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        let value = ValueNodeReader::read_node(self.source, id, max, memory, class)?;
        self.seen.borrow_mut().insert(*id);
        Ok(value)
    }
}
fn copy_standard_closure(source: &Pages, roots: &RootSetV1) -> Pages {
    let reads = ClosureReads {
        source,
        seen: RefCell::new(BTreeSet::new()),
    };
    let mut state_io = StateScanBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        leaves_remaining: 10_000,
    };
    let mut value_io = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 0,
    };
    for root in &roots.state {
        StateScanContext {
            source: &reads,
            memory: &source.memory,
            class: MemoryClass::Ordinary,
            io: &mut state_io,
        }
        .visit_entries(
            root,
            |entry| -> std::result::Result<(), ValueTreeError> {
                ValueReadContext {
                    source: &reads,
                    memory: &source.memory,
                    class: MemoryClass::Ordinary,
                    io: &mut value_io,
                }
                .verify_closure(&entry.value, 1 << 30, || false)?;
                Ok(())
            },
            || false,
        )
        .unwrap();
    }
    let copy = Pages::new(&source.memory);
    let nodes = source.nodes.lock().unwrap();
    for id in reads.seen.into_inner() {
        copy.nodes
            .lock()
            .unwrap()
            .insert(id, nodes.get(&id).unwrap().clone());
    }
    copy
}

#[test]
fn direct_anchors_survive_ordinary_closure_copy_and_two_child_delete_keeps_old_root() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let long = "legacy-identity-".repeat(5000);
    let mut removed = None;
    let old = change(
        &p,
        RootSetV1::empty("effects-closure".into(), [7; 32]).unwrap(),
        |tree| {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
            for (i, key) in ["c", "a", "e", "b", "d", "f", "z", "aa"].iter().enumerate() {
                let payload = writer::small(&(1000 + i), tree.sink, tree.ctx)?;
                tree.put(key, payload, true)?;
            }
            let payload = writer::small(&"payload".repeat(12_000), tree.sink, tree.ctx)?;
            tree.put(&long, payload, false)?;
            let victim = tree.find(b"c")?.unwrap();
            assert_ne!(victim.left, NONE);
            assert_ne!(victim.right, NONE);
            removed = Some(victim);
            assert_eq!(tree.inorder(|_, _| Ok(()))?, 9);
            Ok(())
        },
    )
    .unwrap();
    let old_copy = copy_standard_closure(&p, &old);
    let new = change(&p, old.clone(), |tree| {
        assert!(tree.delete("c")?);
        assert_eq!(tree.inorder(|_, _| Ok(()))?, 8);
        Ok(())
    })
    .unwrap();
    let new_copy = copy_standard_closure(&p, &new);
    let victim = removed.unwrap();
    for payload in [false, true] {
        let key = OrderKind::Links.anchor(victim.id, payload);
        assert!(
            old.state_root(StateNamespaceV1::Effects)
                .get(&key, &old_copy)
                .unwrap()
                .is_some()
        );
        assert!(
            new.state_root(StateNamespaceV1::Effects)
                .get(&key, &new_copy)
                .unwrap()
                .is_none()
        );
    }
    assert!(!new_copy.nodes.lock().unwrap().contains_key(&victim.key));
    assert!(!new_copy.nodes.lock().unwrap().contains_key(&victim.payload));
    p.nodes.lock().unwrap().clear();
    change(&old_copy, old, |tree| {
        assert!(tree.find(b"c")?.is_some());
        assert!(tree.find(long.as_bytes())?.is_some());
        assert_eq!(tree.inorder(|_, _| Ok(()))?, 9);
        Ok(())
    })
    .unwrap();
    change(&new_copy, new, |tree| {
        assert!(tree.find(b"c")?.is_none());
        assert!(tree.find(long.as_bytes())?.is_some());
        assert_eq!(tree.inorder(|_, _| Ok(()))?, 8);
        Ok(())
    })
    .unwrap();
}

#[test]
fn missing_or_foreign_direct_anchors_and_short_work_poison_the_same_transaction() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let roots = change(
        &p,
        RootSetV1::empty("effects-invalid".into(), [7; 32]).unwrap(),
        |tree| {
            tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))?;
            let payload = writer::small(&7, tree.sink, tree.ctx)?;
            tree.put("x", payload, true)
        },
    )
    .unwrap();
    for fault in 0..5 {
        let result = change(&p, roots.clone(), |tree| {
            match fault {
                0 => tree.save_anchor(0, true, None)?,
                1 => tree.save_anchor(0, false, None)?,
                2 | 3 => {
                    let other = writer::small(&"y", tree.sink, tree.ctx)?;
                    tree.save_anchor(0, fault == 2, Some(other))?;
                }
                4 => tree.save::<Node>(OrderKind::Links.key(Some(0)), None)?,
                _ => unreachable!(),
            }
            tree.find(b"x")?;
            Ok(())
        });
        assert!(
            matches!(result, Err(ControlPageError::Invalid(_))),
            "fault {fault}"
        );
    }
    let result = change(&p, roots.clone(), |tree| {
        tree.ctx.work.as_mut().unwrap().visits_remaining = 0;
        tree.find(b"x")?;
        Ok(())
    });
    assert!(matches!(
        result,
        Err(ControlPageError::Value(ValueTreeError::ResourceLimited(_)))
    ));
    // Every failed branch left the original sealed prefix usable.
    change(&p, roots, |tree| {
        assert!(tree.find(b"x")?.is_some());
        assert_eq!(tree.inorder(|_, _| Ok(()))?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn real_effects_transaction_orders_long_keys_and_rebalances_after_delete() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = Pages::new(&memory);
    let base = parent(RootSetV1::empty("effects-order".into(), [7; 32]).unwrap());
    let mut tx = ExecutionTransaction::begin(
        base,
        [9; 32],
        &p,
        &p.memory,
        TransactionLimits {
            max_reads: 4096,
            max_writes: 1024,
            max_facts: 8,
            max_pending_node_bytes: 64 << 20,
        },
    )
    .unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    };
    let mut ctx = ControlPageContext::new(
        &p.memory,
        &mut io,
        CanonicalCborWorkV1 {
            visits_remaining: 10_000_000,
            bytes_remaining: 1 << 34,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 64 << 10,
        },
        100_000,
        || false,
    )
    .unwrap();
    let mut sink = p.clone();
    let mut tree = OrderIo::new(&mut tx, &p, &mut sink, &mut ctx, OrderKind::Links).unwrap();
    tree.save(OrderKind::Links.key(None), Some(&OrderHead::default()))
        .unwrap();
    for n in 0..96 {
        let payload = writer::small(&n, tree.sink, tree.ctx).unwrap();
        if let Err(error) = tree.put(&format!("key-{n:03}"), payload, n % 2 == 0) {
            let work = tree.ctx.work.as_ref().unwrap();
            panic!(
                "insert {n}: {error:?}; remaining visits={} bytes={} depth={}",
                work.visits_remaining, work.bytes_remaining, work.max_depth
            );
        }
    }
    let long = "long-identity-".repeat(400);
    let long_payload = writer::small(&101, tree.sink, tree.ctx).unwrap();
    let z_payload = writer::small(&102, tree.sink, tree.ctx).unwrap();
    let aa_payload = writer::small(&103, tree.sink, tree.ctx).unwrap();
    tree.put(&long, long_payload, true).unwrap();
    tree.put("z", z_payload, false).unwrap();
    tree.put("aa", aa_payload, false).unwrap();
    assert_eq!(tree.head().unwrap().count, 99);
    let long_node = tree.find(long.as_bytes()).unwrap().unwrap();
    assert_eq!(long_node.payload, long_payload);
    assert_eq!(tree.anchor(long_node, true).unwrap(), long_payload);
    let aa = tree.find(b"aa").unwrap().unwrap();
    assert_eq!(tree.compare(b"z", aa).unwrap(), Ordering::Less);
    assert_eq!(tree.inorder(|_, _| Ok(())).unwrap(), 99);
    let before = tree.head().unwrap();
    tree.put("aa", aa_payload, true).unwrap();
    assert_eq!(tree.head().unwrap().next, before.next);
    assert_eq!(tree.first_eligible().unwrap().unwrap().payload, aa_payload);
    for n in (0..96).step_by(3) {
        assert!(tree.delete(&format!("key-{n:03}")).unwrap());
    }
    assert!(!tree.delete("not-present").unwrap());
    assert_eq!(tree.head().unwrap().count, 67);
    assert_eq!(tree.inorder(|_, _| Ok(())).unwrap(), 67);
    for n in 0..96 {
        assert_eq!(
            tree.find(format!("key-{n:03}").as_bytes())
                .unwrap()
                .is_some(),
            n % 3 != 0
        );
    }
    assert!(tree.delete(&long).unwrap());
    assert!(tree.find(long.as_bytes()).unwrap().is_none());
}

#[test]
fn isolated_effects_bootstrap_uses_real_direct_anchors_without_an_execution_parent() {
    // Finite setup work includes paid State comparisons/replay. The old 10m
    // visits stopped at row 30; 100m visits then exhausted 2^34 virtual work
    // bytes after 26,933,326 visits. These are neither IO/wire limits nor a
    // production default or M1 performance qualification.
    let duplicates = if cfg!(feature = "test_tier_full") {
        66
    } else {
        10
    };
    isolated_effects_bootstrap_fixture(duplicates, 100_000_000, 1 << 36, false);
}

#[test]
fn isolated_effects_bootstrap_insufficient_work_keeps_parent_and_originals() {
    let (duplicates, visits) = if cfg!(feature = "test_tier_full") {
        (66, 10_000_000)
    } else {
        (10, 500_000)
    };
    isolated_effects_bootstrap_fixture(duplicates, visits, 1 << 34, true);
}

fn isolated_effects_bootstrap_fixture(
    duplicates: usize,
    visits: u64,
    virtual_bytes: u64,
    insufficient: bool,
) {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = Pages::new(&memory);
    let parent = RootSetV1::empty("effects-bootstrap".into(), [7; 32]).unwrap();
    let mut pending = crate::control_page_cbor::tests::effects(3, 64);
    for _ in 0..duplicates {
        pending.push_back(pending[0].clone());
    }
    let mut other_era = pending[0].clone();
    other_era.birth_era = Some(9);
    pending.push_back(other_era);
    let mut inflight = std::collections::BTreeMap::new();
    inflight.insert("z".into(), pending[0].clone());
    inflight.insert("aa".into(), pending[1].clone());
    let mut links = std::collections::BTreeMap::new();
    links.insert(
        "z".into(),
        crate::capability_authorization::CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".repeat(1000),
        },
    );
    let parent_before = parent.clone();
    let originals_before = serde_cbor::to_vec(&(&pending, &inflight, &links)).unwrap();
    let nodes_before = pages.nodes.lock().unwrap().len();
    let metadata = EffectOwnerMetadata {
        next_id: 9,
        era: 2,
        pending_evicted: 4,
        inflight_evicted: 5,
        dispatch_blocked: 0,
        next_event_id: 1,
        next_event_era: 0,
        event_batch_count: 0,
        event_batch_hash: [0; 32],
    };
    let mut quota = ValueIoBudget {
        nodes_remaining: 10_000_000,
        read_bytes_remaining: 1 << 34,
        write_bytes_remaining: 1 << 34,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut quota,
        CanonicalCborWorkV1 {
            visits_remaining: visits,
            bytes_remaining: virtual_bytes,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 64 << 10,
        },
        100_000,
        || false,
    )
    .unwrap();
    let result = bootstrap_indexed_effects(
        &parent,
        EffectBootstrapView {
            pending: &pending,
            inflight: &inflight,
            links: &links,
        },
        metadata,
        &pages,
        &mut pages.clone(),
        &mut ctx,
    );
    let consumed = visits - ctx.work.as_ref().unwrap().visits_remaining;
    let virtual_bytes_consumed = virtual_bytes - ctx.work.as_ref().unwrap().bytes_remaining;
    assert_eq!(parent, parent_before);
    assert_eq!(
        serde_cbor::to_vec(&(&pending, &inflight, &links)).unwrap(),
        originals_before
    );
    eprintln!(
        "isolated Effects bootstrap: visits_allowance={visits}, visits_consumed={consumed}, virtual_bytes_allowance={virtual_bytes}, virtual_bytes_consumed={virtual_bytes_consumed}, insufficient={insufficient}"
    );
    if insufficient {
        let Err(error) = result else {
            panic!("insufficient work returned a DATA candidate");
        };
        assert!(matches!(
            error,
            ControlPageError::Value(ValueTreeError::ResourceLimited("control consumer visits"))
        ));
        assert!(ctx.is_poisoned());
        assert_eq!(consumed, visits);
        let nodes = pages.nodes.lock().unwrap();
        assert!(
            nodes.len() > nodes_before,
            "negative control must reach actual provisional writes"
        );
        for (id, raw) in nodes.iter() {
            assert_eq!(*blake3::hash(raw.as_slice()).as_bytes(), *id);
        }
        // This is isolated DATA bootstrap: Err exposes no candidate RootSet.
        // Runtime's separate owner bank covers absence of World installation.
        return;
    }
    let roots = (*result.unwrap()).clone();
    assert!(!ctx.is_poisoned());
    assert!(consumed > 0 && consumed < visits);
    assert!(virtual_bytes_consumed > 0 && virtual_bytes_consumed < virtual_bytes);
    assert_eq!(parent.state_root(StateNamespaceV1::Effects).leaf_count, 0);
    assert_eq!(pending.len(), 4 + duplicates);
    assert_eq!(inflight.len(), 2);
    let copied = copy_standard_closure(&pages, &roots);
    change(&copied, roots, |io| {
        assert_eq!(io.inorder(|_, _| Ok(()))?, 1);
        let head_id = io
            .state_read(&key(ControlFamilyV1::PendingEffects, None))?
            .unwrap();
        let head = decode_head(io.source, &head_id, ControlFamilyV1::PendingEffects, io.ctx)?;
        let mut sequences = Vec::new();
        assert_eq!(
            identity::visit(io, &pending[0], head.8, |_, loc| {
                sequences.push(loc.sequence);
                Ok(())
            })?,
            (1 + duplicates) as u64
        );
        assert_eq!(sequences[0], 0);
        assert_eq!(sequences[duplicates], (2 + duplicates) as u64);
        assert_eq!(
            identity::visit(io, &pending[3 + duplicates], head.8, |_, _| Ok(()))?,
            1
        );
        let linked = io.find(b"z")?.unwrap();
        let value = reader::read_link_value_owned(io.source, &linked.payload, io.ctx, 32 << 10)?;
        assert_eq!(value.value(), links.get("z").unwrap());
        io.kind = OrderKind::Inflight;
        assert_eq!(io.inorder(|_, _| Ok(()))?, 2);
        assert!(!io.find(b"z")?.unwrap().eligible);
        assert!(io.find(b"aa")?.unwrap().eligible);
        Ok(())
    })
    .unwrap();
}
