use super::*;

fn committed(hot: &Hot, source: &Pages, memory: &MemoryBudget) -> RootSetV1 {
    committed_with_fault(hot, source, memory, None)
}
fn committed_with_fault(
    hot: &Hot,
    source: &Pages,
    memory: &MemoryBudget,
    fault: Option<u8>,
) -> RootSetV1 {
    let mut roots = RootSetV1::empty("snapshot-root-bank".into(), [7; 32]).unwrap();
    // Each parent is a real sealed transaction. Snapshot hashing never makes
    // an empty transaction merely to manufacture a current-prefix guard.
    for start in (0..hot.links.len().max(1)).step_by(32) {
        let base = parent(roots);
        let live = base.fence().unwrap();
        let mut tx = ExecutionTransaction::begin(base, [9; 32], source, memory, limits()).unwrap();
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx = ControlPageContext::new(memory, &mut quota, work(), 100_000, cancel).unwrap();
        fill(
            &mut tx,
            source,
            &mut ctx,
            hot.links.iter().skip(start).take(32),
            start == 0,
        )
        .unwrap();
        if let Some(fault) = fault {
            let mut sink = source.clone();
            let mut tree =
                OrderIo::new(&mut tx, source, &mut sink, &mut ctx, OrderKind::Links).unwrap();
            if fault < 2 {
                tree.save_anchor(0, fault == 1, None).unwrap();
            } else if fault == 3 {
                let mut node = tree.find(b"key").unwrap().unwrap();
                let mut raw =
                    ValueStreamWriter::new(tree.sink, memory, &mut *tree.ctx.io, 2, || false)
                        .unwrap();
                raw.write_all(&[0x61, 0x80]).unwrap();
                node.key = raw.finish().unwrap().digest().unwrap();
                node.key_bytes = 1;
                tree.write(node.id, Some(node)).unwrap();
            } else {
                tree.save(
                    OrderKind::Links.key(None),
                    Some(&OrderHead {
                        root: NONE,
                        count: 1,
                        next: 1,
                    }),
                )
                .unwrap();
            }
        }
        let guard = tx.guard();
        let sealed = tx.seal(&guard, &live, 1).unwrap();
        for node in &sealed.new_nodes {
            source
                .clone()
                .put_node(
                    *blake3::hash(&node.bytes).as_bytes(),
                    memory
                        .reserve(node.bytes.len(), MemoryClass::Ordinary)
                        .unwrap()
                        .retain(node.bytes.clone()),
                )
                .unwrap();
        }
        roots = sealed.record.after.clone();
    }
    roots
}

#[test]
fn immutable_snapshot_and_current_prefix_use_identical_seven_field_bytes() {
    for count in [0, 1, 33] {
        let links = (0..count)
            .map(|i| {
                (
                    format!("key-{i:03}-{}", "é".repeat(140)),
                    CapabilityEffectReceiptLink {
                        authorization_receipt_id: format!("receipt-{i}"),
                    },
                )
            })
            .collect();
        let hot = Hot::populated(links);
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let source = Pages::new(&memory);
        let roots = committed(&hot, &source, &memory);
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
        let baseline = memory.used();
        let depth = ctx.work.as_ref().unwrap().max_depth;
        let mut snapshot = SnapshotOrder::new(&roots, &source, &mut ctx).unwrap();
        let mut bytes = Vec::new();
        stream_cold_authorization_root(
            &mut snapshot.order(OrderKind::Links),
            &hot.view(),
            1 << 20,
            &mut bytes,
        )
        .unwrap();
        snapshot.finish().unwrap();
        assert_eq!(bytes, hot.oracle());
        assert_eq!(
            Sha256::digest(&bytes).as_slice(),
            Sha256::digest(hot.oracle()).as_slice()
        );
        assert_eq!(ctx.work.as_ref().unwrap().max_depth, depth);
        assert_eq!(memory.used(), baseline);
        with_order(&hot, |order| {
            let mut current = Vec::new();
            stream_cold_authorization_root(order, &hot.view(), 1 << 20, &mut current)?;
            assert_eq!(current, bytes);
            Ok(())
        })
        .unwrap();
        drop(ctx);
        drop(source);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn snapshot_source_and_metadata_fail_before_node_io_and_poison_context() {
    use std::sync::atomic::Ordering;
    for fault in 0..5 {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let other = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut source = Pages::new(if fault == 0 { &other } else { &memory });
        let mut roots = RootSetV1::empty("snapshot-reject".into(), [7; 32]).unwrap();
        match fault {
            1 => source.class = MemoryClass::Recovery,
            2 => roots.state.swap(0, 1),
            3 => roots.state[0].node_root.replace_range(..1, "z"),
            4 => roots.world_id.clear(),
            _ => {}
        }
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
        let baseline = memory.used();
        assert_effects_snapshot_err(
            &SnapshotOrder::new(&roots, &source, &mut ctx),
            "SnapshotOrder::new(&roots, &source, &mut ctx)",
        );
        assert!(ctx.is_poisoned());
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn snapshot_output_error_and_panic_restore_depth_and_release_typed_link() {
    struct Fault {
        panic: bool,
        hit: bool,
    }
    impl Write for Fault {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.windows(32).any(|w| w.iter().all(|b| *b == b'r')) {
                self.hit = true;
                assert!(!self.panic, "snapshot output panic");
                return Err(std::io::Error::other("snapshot output error"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for panic in [false, true] {
        let hot = Hot::populated(BTreeMap::from([(
            "key".into(),
            CapabilityEffectReceiptLink {
                authorization_receipt_id: "r".repeat(8192),
            },
        )]));
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let source = Pages::new(&memory);
        let roots = committed(&hot, &source, &memory);
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
        let baseline = memory.used();
        let depth = ctx.work.as_ref().unwrap().max_depth;
        let mut snapshot = SnapshotOrder::new(&roots, &source, &mut ctx).unwrap();
        let mut output = Fault { panic, hit: false };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            stream_cold_authorization_root(
                &mut snapshot.order(OrderKind::Links),
                &hot.view(),
                1 << 20,
                &mut output,
            )
        }));
        assert!(output.hit);
        if panic {
            assert_effects_snapshot_err(&result, "result");
        } else {
            assert_effects_snapshot_err(&result.unwrap(), "result.unwrap()");
        }
        assert_effects_snapshot_err(&snapshot.finish(), "snapshot.finish()");
        assert!(ctx.is_poisoned());
        if panic {
            // The shared encoder deliberately consumes its work capability on
            // unwind; a poisoned context cannot resume with a restored grant.
            assert!(ctx.work.is_none());
        } else {
            assert_eq!(ctx.work.as_ref().unwrap().max_depth, depth);
        }
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        drop(source);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn snapshot_creation_cancel_work_and_memory_failure_do_not_read_source() {
    use std::{cell::Cell, sync::atomic::Ordering};
    for fault in 0..4 {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let source = Pages::new(&memory);
        let roots = RootSetV1::empty("snapshot-admission".into(), [7; 32]).unwrap();
        let mut quota = quota();
        let calls = Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            if fault == 3 {
                assert_ne!(calls.get(), 2, "snapshot admission panic");
            }
            fault == 0
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
        if fault == 1 {
            ctx.work.as_mut().unwrap().visits_remaining = 0;
        }
        let blocker = (fault == 2).then(|| {
            memory
                .reserve((32 << 20) - memory.used() - 8191, MemoryClass::Ordinary)
                .unwrap()
        });
        let baseline = memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            SnapshotOrder::new(&roots, &source, &mut ctx).map(drop)
        }));
        if fault == 3 {
            assert_effects_snapshot_err(&result, "result");
        } else {
            assert_effects_snapshot_err(&result.unwrap(), "result.unwrap()");
        }
        assert!(ctx.is_poisoned());
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        assert_eq!(memory.used(), baseline);
        drop(blocker);
    }
}

#[test]
fn immutable_snapshot_rejects_missing_direct_anchors_and_invalid_descriptor() {
    let hot = Hot::populated(BTreeMap::from([(
        "key".into(),
        CapabilityEffectReceiptLink {
            authorization_receipt_id: "receipt".into(),
        },
    )]));
    for fault in 0..4 {
        let memory = MemoryBudget::new(64 << 20, 0).unwrap();
        let source = Pages::new(&memory);
        // A real State transaction persists intentionally invalid Effects DATA.
        // Its valid RootSet digest never grants an Effects schema certificate.
        let roots = committed_with_fault(&hot, &source, &memory, Some(fault));
        let mut quota = quota();
        let cancel: fn() -> bool = || false;
        let mut ctx =
            ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
        let baseline = memory.used();
        let mut snapshot = SnapshotOrder::new(&roots, &source, &mut ctx).unwrap();
        let mut output = Vec::new();
        assert_effects_snapshot_err(
            &stream_cold_authorization_root(
                &mut snapshot.order(OrderKind::Links),
                &hot.view(),
                1 << 20,
                &mut output,
            ),
            "stream_cold_authorization_root( &mut snapshot.order(OrderKind::Links)...",
        );
        assert_effects_snapshot_err(&snapshot.finish(), "snapshot.finish()");
        assert!(ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        if fault == 2 {
            assert!(output.is_empty());
        }
    }
}

#[test]
fn snapshot_finish_rechecks_cancellation_after_transient_hash_phase_is_gone() {
    use std::cell::Cell;
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let source = Pages::new(&memory);
    let hot = Hot::populated(BTreeMap::new());
    let roots = committed(&hot, &source, &memory);
    let mut quota = quota();
    let armed = Cell::new(false);
    let phase_seen = Cell::new(false);
    let hit = Cell::new(false);
    let retained = Cell::new(0);
    let cancel = || {
        if !armed.get() {
            return false;
        }
        if memory.used() == retained.get() + 64 * 1024 {
            phase_seen.set(true);
        }
        let stop = phase_seen.get() && memory.used() == retained.get();
        if stop {
            hit.set(true);
        }
        stop
    };
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 100_000, cancel).unwrap();
    let baseline = memory.used();
    let snapshot = SnapshotOrder::new(&roots, &source, &mut ctx).unwrap();
    retained.set(memory.used());
    armed.set(true);
    let error = snapshot.finish().unwrap_err();
    assert!(phase_seen.get(), "must reach the real bounded hash phase");
    assert!(
        hit.get(),
        "must check cancellation after its transient fee drops"
    );
    assert!(matches!(
        error,
        ControlPageError::Value(ValueTreeError::Cancelled)
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(memory.used(), baseline);
}

fn assert_effects_snapshot_err<T, E: std::fmt::Debug>(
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
