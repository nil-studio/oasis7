//! Ordinary class is minted by the real parent, never asserted for a raw lease.
use super::{MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation};
use std::sync::Arc;

/// A reservation known to originate from the parent's Ordinary admission limit.
/// This is a financial fact, not an allocation, graph, CAS scope or action grant.
/// No reverse conversion from an untyped (possibly Recovery) lease exists.
/// ```compile_fail
/// use oasis7_proto::memory_budget::{MemoryBudget,MemoryClass,OrdinaryReservation};
/// let pool=MemoryBudget::new(64,16).unwrap();
/// let recovery=pool.reserve(16,MemoryClass::Recovery).unwrap();
/// let forged:OrdinaryReservation=recovery.into();
/// ```
#[derive(Debug)]
#[repr(transparent)]
pub struct OrdinaryReservation(MemoryReservation);
impl MemoryBudget {
    pub fn reserve_ordinary(
        &self,
        bytes: usize,
    ) -> Result<OrdinaryReservation, MemoryLimitExceeded> {
        self.reserve(bytes, MemoryClass::Ordinary)
            .map(OrdinaryReservation)
    }
}
impl OrdinaryReservation {
    pub fn bytes(&self) -> usize {
        self.0.bytes()
    }
    /// Compare two live Ordinary allocations without granting a budget handle.
    // dark: #8602
    pub fn same_pool(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.pool, &other.0.pool)
    }
    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.0.uses_budget(budget)
    }
    pub fn retains_owner(&self, owner: &Arc<dyn Send + Sync>) -> bool {
        self.0.retains_owner(owner)
    }
    pub fn split(&mut self, bytes: usize) -> Result<Self, &'static str> {
        self.0.split(bytes).map(Self)
    }
    pub fn merge(&mut self, other: &mut Self) -> Result<(), &'static str> {
        self.0.merge(&mut other.0)
    }
    pub fn with_retained_owner(self, owner: Arc<dyn Send + Sync>) -> Result<Self, Self> {
        self.0.with_retained_owner(owner).map(Self).map_err(Self)
    }
    /// Erases only the class fact while preserving the same reservation/owner.
    pub fn downgrade(self) -> MemoryReservation {
        self.0
    }
}

#[cfg(test)]
mod tests {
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
}
