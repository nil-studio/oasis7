use super::*;
#[test]
fn ordinary_limit_cannot_spend_the_recovery_reserve() {
    let pool = MemoryBudget::new(64, 16).unwrap();
    let ordinary = pool.reserve_ordinary(48).unwrap();
    assert_eq!(
        pool.reserve_ordinary(1).unwrap_err(),
        MemoryLimitExceeded {
            requested: 1,
            used: 48,
            admission_limit: 48
        }
    );
    let recovery = pool.reserve(16, MemoryClass::Recovery).unwrap();
    assert_eq!(pool.used(), 64);
    drop(recovery);
    drop(ordinary);
    assert_eq!(pool.used(), 0);
}
#[test]
fn split_merge_foreign_pool_and_one_way_downgrade_preserve_exact_credit() {
    let pool = MemoryBudget::new(128, 16).unwrap();
    let foreign = MemoryBudget::new(128, 16).unwrap();
    let mut source = pool.reserve_ordinary(32).unwrap();
    let mut child = source.split(8).unwrap();
    assert_eq!((source.bytes(), child.bytes()), (24, 8));
    assert!(child.uses_budget(&pool));
    assert!(!child.uses_budget(&foreign));
    let mut other = foreign.reserve_ordinary(16).unwrap();
    assert!(source.merge(&mut other).is_err());
    assert_eq!((source.bytes(), other.bytes()), (24, 16));
    source.merge(&mut child).unwrap();
    assert_eq!((source.bytes(), child.bytes()), (32, 0));
    assert!(source.split(33).is_err());
    assert_eq!(pool.used(), 32);
    let raw = source.downgrade();
    assert!(raw.uses_budget(&pool));
    assert_eq!(raw.bytes(), 32);
    drop(raw);
    drop(child);
    drop(other);
    assert_eq!((pool.used(), foreign.used()), (0, 0));
}
#[test]
fn retained_zero_child_keeps_the_original_owner_credit_after_downgrade() {
    let pool = MemoryBudget::new(4096, 0).unwrap();
    let owner: Arc<dyn Send + Sync> = Arc::new(());
    let mut credit = pool
        .reserve_ordinary(1024)
        .unwrap()
        .with_retained_owner(owner.clone())
        .unwrap();
    let child = credit.split(0).unwrap();
    assert!(child.retains_owner(&owner));
    drop(credit);
    assert_eq!(pool.used(), 1024);
    let raw = child.downgrade();
    assert!(raw.retains_owner(&owner));
    drop(raw);
    assert_eq!(pool.used(), 0);
}
