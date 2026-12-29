use super::RETAINED_OWNER_METADATA_BYTES;
use super::*;

#[test]
fn merge_preserves_admission_and_cross_pool_errors_preserve_both_charges() {
    let budget = MemoryBudget::new(100, 0).unwrap();
    let other_pool = MemoryBudget::new(100, 0).unwrap();
    let mut first = budget.reserve(30, MemoryClass::Ordinary).unwrap();
    let mut second = budget.reserve(40, MemoryClass::Ordinary).unwrap();
    first.merge(&mut second).unwrap();
    assert_eq!((first.bytes(), second.bytes(), budget.used()), (70, 0, 70));
    let mut foreign = other_pool.reserve(20, MemoryClass::Ordinary).unwrap();
    assert_memory_budget_err(&first.merge(&mut foreign), "first.merge(&mut foreign)");
    assert_eq!(
        (
            first.bytes(),
            foreign.bytes(),
            budget.used(),
            other_pool.used()
        ),
        (70, 20, 70, 20)
    );
    drop(first);
    drop(second);
    drop(foreign);
    assert_eq!((budget.used(), other_pool.used()), (0, 0));
}

#[test]
fn recovery_is_reserved_within_shared_total_and_overflow_is_rejected() {
    assert_memory_budget_err(&MemoryBudget::new(10, 11), "MemoryBudget::new(10, 11)");
    let budget = MemoryBudget::new(100, 20).unwrap();
    let ordinary = budget.reserve(80, MemoryClass::Ordinary).unwrap();
    assert_memory_budget_err(
        &budget.reserve(1, MemoryClass::Ordinary),
        "budget.reserve(1, MemoryClass::Ordinary)",
    );
    let recovery = budget.reserve(20, MemoryClass::Recovery).unwrap();
    assert_memory_budget_err(
        &budget.reserve(1, MemoryClass::Recovery),
        "budget.reserve(1, MemoryClass::Recovery)",
    );
    assert_memory_budget_err(
        &budget.reserve(usize::MAX, MemoryClass::Recovery),
        "budget.reserve(usize::MAX, MemoryClass::Recovery)",
    );
    assert_eq!(budget.used(), 100);
    drop(ordinary);
    assert_eq!(budget.used(), 20);
    drop(recovery);
    assert_eq!(budget.used(), 0);
}

#[test]
fn eviction_does_not_release_reader_owned_charge_and_split_transfers_accounting() {
    let budget = MemoryBudget::new(100, 0).unwrap();
    let mut charge = budget.reserve(100, MemoryClass::Ordinary).unwrap();
    let output_charge = charge.split(60).unwrap();
    assert_memory_budget_err(&charge.split(41), "charge.split(41)");
    assert_eq!(charge.bytes(), 40);
    assert_eq!(budget.used(), 100);
    let cached = Arc::new(output_charge.retain(vec![0u8; 60]));
    let reader = cached.clone();
    drop(cached);
    drop(charge);
    assert_eq!(budget.used(), 60);
    assert_eq!(reader.len(), 60);
    assert_eq!(reader.reserved_bytes(), 60);
    assert_memory_budget_err(
        &budget.reserve(41, MemoryClass::Ordinary),
        "budget.reserve(41, MemoryClass::Ordinary)",
    );
    drop(reader);
    assert_eq!(budget.used(), 0);
}

#[test]
fn concurrent_consumers_cannot_over_admit_and_cancel_releases_capacity() {
    let budget = MemoryBudget::new(64, 0).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(9));
    let mut workers = Vec::new();
    for _ in 0..8 {
        let budget = budget.clone();
        let barrier = barrier.clone();
        workers.push(std::thread::spawn(move || {
            let reservation = budget.reserve(16, MemoryClass::Ordinary);
            barrier.wait();
            barrier.wait();
            reservation.is_ok()
        }));
    }
    barrier.wait();
    assert_eq!(budget.used(), 64);
    barrier.wait();
    let accepted = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .filter(|accepted| *accepted)
        .count();
    assert_eq!(accepted, 4);
    assert_eq!(budget.used(), 0);
}

#[test]
fn retained_owner_defers_every_split_charge_including_zero_until_last_drop() {
    use std::sync::Arc;
    for zero in [false, true] {
        let budget = MemoryBudget::new(4096, 0).unwrap();
        let owner: Arc<dyn Send + Sync> = Arc::new(());
        let mut root = budget
            .reserve(2048, MemoryClass::Ordinary)
            .unwrap()
            .with_retained_owner(owner.clone())
            .unwrap();
        assert_eq!(root.bytes(), 2048 - RETAINED_OWNER_METADATA_BYTES);
        let split = root.split(if zero { 0 } else { root.bytes() }).unwrap();
        drop(root);
        assert_eq!(budget.used(), 2048);
        assert!(split.retains_owner(&owner));
        let retained = split.retain([7u8; 4]);
        assert_eq!(*retained, [7; 4]);
        drop(retained);
        assert_eq!(budget.used(), 0);
        assert_eq!(Arc::strong_count(&owner), 1);
    }
}

#[test]
fn retained_merge_preserves_both_zero_sources_and_rejects_distinct_escrows() {
    use std::sync::Arc;
    let budget = MemoryBudget::new(8192, 0).unwrap();
    let owner: Arc<dyn Send + Sync> = Arc::new(());
    let mut a = budget
        .reserve(1024, MemoryClass::Ordinary)
        .unwrap()
        .with_retained_owner(owner.clone())
        .unwrap();
    let mut b = a.split(100).unwrap();
    a.merge(&mut b).unwrap();
    assert_eq!(b.bytes(), 0);
    let mut bare = budget.reserve(512, MemoryClass::Recovery).unwrap();
    bare.merge(&mut a).unwrap();
    assert!(bare.retains_owner(&owner) && a.retains_owner(&owner));
    let mut foreign = budget
        .reserve(1024, MemoryClass::Ordinary)
        .unwrap()
        .with_retained_owner(owner.clone())
        .unwrap();
    let before = (bare.bytes(), foreign.bytes(), budget.used());
    assert_memory_budget_err(&bare.merge(&mut foreign), "bare.merge(&mut foreign)");
    assert_eq!((bare.bytes(), foreign.bytes(), budget.used()), before);
    drop(bare);
    drop(a);
    assert_eq!(budget.used(), 2560);
    drop(foreign);
    assert_eq!(budget.used(), 1536);
    drop(b);
    assert_eq!(budget.used(), 0);
}

#[test]
fn retained_metadata_is_paid_before_allocating_and_cannot_be_replaced() {
    use std::sync::Arc;
    let budget = MemoryBudget::new(4096, 0).unwrap();
    let owner: Arc<dyn Send + Sync> = Arc::new(());
    for bytes in [0, RETAINED_OWNER_METADATA_BYTES - 1] {
        let reservation = budget.reserve(bytes, MemoryClass::Ordinary).unwrap();
        let rejected = reservation.with_retained_owner(owner.clone()).unwrap_err();
        assert_eq!(rejected.bytes(), bytes);
        assert_eq!(Arc::strong_count(&owner), 1);
        drop(rejected);
    }
    let reservation = budget
        .reserve(1024, MemoryClass::Ordinary)
        .unwrap()
        .with_retained_owner(owner.clone())
        .unwrap();
    let other: Arc<dyn Send + Sync> = Arc::new(());
    let rejected = reservation.with_retained_owner(other.clone()).unwrap_err();
    assert!(rejected.retains_owner(&owner));
    assert!(!rejected.retains_owner(&other));
    assert_eq!(Arc::strong_count(&other), 1);
    drop(rejected);
    assert_eq!(budget.used(), 0);
}

#[test]
fn retained_owner_finishes_drop_before_any_escrow_capacity_is_returned() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct ObserveDrop {
        budget: MemoryBudget,
        observed: Arc<AtomicUsize>,
    }
    impl Drop for ObserveDrop {
        fn drop(&mut self) {
            self.observed.store(self.budget.used(), Ordering::Release);
        }
    }
    let budget = MemoryBudget::new(4096, 0).unwrap();
    let observed = Arc::new(AtomicUsize::new(usize::MAX));
    let owner: Arc<dyn Send + Sync> = Arc::new(ObserveDrop {
        budget: budget.clone(),
        observed: observed.clone(),
    });
    let reservation = budget
        .reserve(2048, MemoryClass::Ordinary)
        .unwrap()
        .with_retained_owner(owner)
        .unwrap();
    drop(reservation);
    assert_eq!(observed.load(Ordering::Acquire), 2048);
    assert_eq!(budget.used(), 0);
}

#[test]
fn borrowed_zero_floor_checks_recovery_without_owning_the_pool() {
    let pool = MemoryBudget::new(64, 16).unwrap();
    let ordinary = pool.reserve_ordinary(48).unwrap();
    let refs = Arc::strong_count(&pool.0);
    let guard = pool.borrow_ordinary_zero().unwrap();
    assert_eq!(Arc::strong_count(&pool.0), refs);
    let recovery = std::thread::scope(|scope| {
        scope
            .spawn(|| pool.reserve(1, MemoryClass::Recovery).unwrap())
            .join()
            .unwrap()
    });
    assert_eq!(pool.used(), 49);
    assert_eq!(
        pool.borrow_ordinary_zero().unwrap_err(),
        pool.reserve_ordinary(0).unwrap_err()
    );
    drop(guard);
    assert_eq!(pool.used(), 49);
    drop(recovery);
    drop(pool.borrow_ordinary_zero().unwrap());
    assert_eq!(Arc::strong_count(&pool.0), refs);
    drop(ordinary);
    assert_eq!(pool.used(), 0);
}

fn assert_memory_budget_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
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

#[test]
fn scoped_frames_share_capacity_without_cloning_the_pool() {
    let pool = MemoryBudget::new(128, 32).unwrap();
    let peer = pool.clone();
    let refs = Arc::strong_count(&pool.0);
    let outer = pool.borrow_ordinary_frame(64).unwrap();
    let inner = peer.borrow_ordinary_frame(32).unwrap();
    assert_eq!(Arc::strong_count(&pool.0), refs);
    assert_eq!(peer.used(), 96);
    for bytes in [1, usize::MAX] {
        assert_eq!(
            peer.borrow_ordinary_frame(bytes).unwrap_err(),
            pool.reserve_ordinary(bytes).unwrap_err()
        );
    }
    drop(outer);
    assert_eq!(peer.used(), 32);
    let recovery = peer.reserve(65, MemoryClass::Recovery).unwrap();
    assert_eq!(
        pool.borrow_ordinary_frame(0).unwrap_err(),
        peer.reserve_ordinary(0).unwrap_err()
    );
    drop(inner);
    assert_eq!(pool.used(), 65);
    drop(recovery);
    assert_eq!(peer.used(), 0);
}
