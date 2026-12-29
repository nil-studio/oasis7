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
#[path = "../tests/unit/ordinary_memory_tests.rs"]
mod tests;
