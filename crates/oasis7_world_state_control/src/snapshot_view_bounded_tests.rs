use super::*;
use oasis7_formal_protocol::incremental_value::{ValueIoBudget, ValueTreeError};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryReservation};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::sync::{
    Mutex, Weak,
    atomic::{AtomicUsize, Ordering},
};

type PaidRoots = Arc<ReservedValue<RootSetV1>>;
struct Pages {
    memory: MemoryBudget,
    class: MemoryClass,
    reads: Arc<AtomicUsize>,
    root: Weak<ReservedValue<RootSetV1>>,
    dropped: Arc<Mutex<Option<(bool, usize)>>>,
    _fee: MemoryReservation,
}
impl Drop for Pages {
    fn drop(&mut self) {
        *self.dropped.lock().unwrap() = Some((self.root.upgrade().is_some(), self.memory.used()));
    }
}
impl MerkleNodeReader for Pages {
    type Node = Vec<u8>;
    fn allocation_budget(&self) -> Option<&MemoryBudget> {
        Some(&self.memory)
    }
    fn allocation_class(&self) -> Option<MemoryClass> {
        Some(self.class)
    }
    fn read_node(&self, _: &str, _: usize) -> Result<Option<Vec<u8>>, String> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        panic!("snapshot capture must not read State nodes")
    }
}
impl ValueNodeReader for Pages {
    fn read_node(
        &self,
        _: &[u8; 32],
        _: usize,
        _: &MemoryBudget,
        _: MemoryClass,
    ) -> Result<Arc<ReservedValue<Vec<u8>>>, ValueTreeError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        panic!("snapshot capture must not read Value nodes")
    }
}
fn roots(memory: &MemoryBudget, bytes: usize) -> PaidRoots {
    let input = RootSetV1::empty("retained-snapshot".into(), [7; 32]).unwrap();
    let fee = memory.reserve(bytes, MemoryClass::Ordinary).unwrap();
    Arc::new(fee.retain(input.clone()))
}
fn pages(memory: &MemoryBudget, root: &PaidRoots) -> Arc<Pages> {
    let fee = memory.reserve(512, MemoryClass::Ordinary).unwrap();
    Arc::new(Pages {
        memory: memory.clone(),
        class: MemoryClass::Ordinary,
        reads: Arc::new(AtomicUsize::new(0)),
        root: Arc::downgrade(root),
        dropped: Arc::new(Mutex::new(None)),
        _fee: fee,
    })
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 1_000_000,
        bytes_remaining: 1 << 32,
        max_depth: 64,
        max_map_keys: 64,
        max_key_bytes: 4096,
    }
}

#[test]
fn bounded_clones_keep_exact_paid_root_after_original_owner_is_dropped() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let root = roots(&memory, 8192);
    let source = pages(&memory, &root);
    let reads = source.reads.clone();
    let dropped = source.dropped.clone();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let view = SnapshotView::new_bounded(root.clone(), source.clone(), &mut ctx).unwrap();
    let fork = view.clone();
    assert!(std::ptr::eq(view.roots(), fork.roots()));
    assert!(std::ptr::eq(view.roots(), &**root));
    assert_eq!(reads.load(Ordering::SeqCst), 0);
    drop(ctx);
    drop(root);
    drop(source);
    drop(view);
    assert_eq!(memory.used(), 8192 + 512);
    assert_eq!(fork.roots().world_id, "retained-snapshot");
    assert!(dropped.lock().unwrap().is_none());
    drop(fork);
    let (root_live_during_source_drop, used) = dropped.lock().unwrap().unwrap();
    assert!(
        root_live_during_source_drop,
        "opaque metadata owner must outlive source Drop"
    );
    assert_eq!(used, 8192 + 512);
    assert_eq!(memory.used(), 0);
}

#[test]
fn bounded_capture_rejects_foreign_pool_recovery_source_and_short_actual_metadata() {
    for fault in 0..5 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let other = MemoryBudget::new(1 << 20, 0).unwrap();
        let root = if fault == 4 {
            // Deliberately underpaid external input: len is legal, capacity is
            // not covered by its fee. Capture must not promote it to a view.
            let mut raw = RootSetV1::empty("retained-snapshot".into(), [7; 32]).unwrap();
            raw.world_id.reserve(16384);
            Arc::new(
                memory
                    .reserve(8192, MemoryClass::Ordinary)
                    .unwrap()
                    .retain(raw),
            )
        } else {
            roots(
                if fault == 0 { &other } else { &memory },
                if fault == 3 { 1 } else { 8192 },
            )
        };
        let mut source = pages(if fault == 1 { &other } else { &memory }, &root);
        if fault == 2 {
            Arc::get_mut(&mut source).unwrap().class = MemoryClass::Recovery;
        }
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(SnapshotView::new_bounded(root.clone(), source.clone(), &mut ctx).is_err());
        assert!(ctx.is_poisoned());
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        assert_eq!(memory.used(), baseline);
    }
}

#[test]
fn bounded_capture_cancellation_work_failure_and_panic_poison_without_io_or_leaks() {
    for fault in 0..4 {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let root = roots(&memory, 8192);
        let source = pages(&memory, &root);
        let calls = std::cell::Cell::new(0);
        let cancel = || {
            calls.set(calls.get() + 1);
            if fault == 2 {
                assert_ne!(calls.get(), 4, "capture cancellation panic");
            }
            fault == 0
        };
        let mut io = io();
        let mut budget = work();
        if fault == 1 {
            budget.visits_remaining = 0;
        }
        let mut ctx = ControlPageContext::new(&memory, &mut io, budget, 1000, cancel).unwrap();
        let _blocker = (fault == 3).then(|| {
            memory
                .reserve(
                    (1 << 20) - memory.used() - (64 * 1024 - 1),
                    MemoryClass::Ordinary,
                )
                .unwrap()
        });
        let baseline = memory.used();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            SnapshotView::new_bounded(root.clone(), source.clone(), &mut ctx).map(drop)
        }));
        if fault == 2 {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        assert!(ctx.is_poisoned());
        assert_eq!(source.reads.load(Ordering::SeqCst), 0);
        assert_eq!(memory.used(), baseline);
    }
}
