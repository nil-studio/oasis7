//! Paid in-place speculative overlay with one-way parent-source inheritance.
//! DATA-only commit/discard: this never authorizes a business effect or Core.
use super::*;
use crate::controlled_authority::formal::{
    FormalError,
    bounded_context::{FormalBoundedContextV1, WorkIdentityV1},
};
use std::sync::atomic::Ordering;
#[derive(Debug)]
pub enum StagedExecutionBranchErrorV1 {
    Execution(ExecutionError),
    Formal(FormalError),
}
impl std::fmt::Display for StagedExecutionBranchErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execution(e) => write!(f, "{e}"),
            Self::Formal(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for StagedExecutionBranchErrorV1 {}
impl From<ExecutionError> for StagedExecutionBranchErrorV1 {
    fn from(e: ExecutionError) -> Self {
        Self::Execution(e)
    }
}
impl From<FormalError> for StagedExecutionBranchErrorV1 {
    fn from(e: FormalError) -> Self {
        Self::Formal(e)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagedBranchDispositionV1 {
    Committed,
    Discarded,
}
/// Opaque evidence for one actual child->parent finish. It is DATA provenance,
/// never permission to publish a discarded source or skip its business checks.
pub struct StagedBranchRejoinEvidenceV1 {
    child: PreparedGuard,
    child_final_revision: u64,
    parent: PreparedGuard,
    disposition: StagedBranchDispositionV1,
    core: WorkIdentityV1,
    memory: MemoryBudget,
    _fee: MemoryReservation,
}
impl StagedBranchRejoinEvidenceV1 {
    pub fn disposition(&self) -> StagedBranchDispositionV1 {
        self.disposition
    }
    pub fn validate_parent<R: MerkleNodeReader>(
        &self,
        tx: &ExecutionTransaction<'_, R>,
        common: &FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
    ) -> Result<(), StagedExecutionBranchErrorV1> {
        tx.validate_exact_transaction_identity(&self.parent)?;
        tx.validate_guard(&self.parent, live)?;
        if self.core != common.work().identity()
            || !self.memory.same_pool(common.memory())
            || !self._fee.uses_budget(common.memory())
        {
            return Err(ExecutionError::Invalid("staged rejoin Core/pool").into());
        }
        Ok(())
    }
    /// A private Runtime source owner must first validate all of its own child
    /// facts/fields. This accepts only that exact finished child's retained guard
    /// and returns the actual captured parent finish guard, never a refreshed one.
    /// The caller must separately enforce committed vs historical-discarded DATA.
    pub fn rebind_source_guard<R: MerkleNodeReader>(
        &self,
        source: &PreparedGuard,
        tx: &ExecutionTransaction<'_, R>,
        common: &FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
    ) -> Result<PreparedGuard, StagedExecutionBranchErrorV1> {
        self.validate_parent(tx, common, live)?;
        if !Arc::ptr_eq(&source.owner, &self.child.owner)
            || source.fence != self.child.fence
            || source.revision > self.child_final_revision
        {
            return Err(ExecutionError::StaleGuard.into());
        }
        Ok(PreparedGuard {
            owner: self.parent.owner.clone(),
            revision: self.parent.revision,
            // Existing branch rebind carries exact execution lineage, not
            // a claim that old readonly DATA equals the resolved parent.
            mutation_revision: None,
            fence: self.parent.fence,
        })
    }
}
/// Must be finished explicitly. Unwind, forgotten finalization, or any finish
/// failure permanently poisons the still-installed child transaction.
pub struct StagedExecutionBranchV1<'a, R: MerkleNodeReader> {
    parent: Option<ExecutionTransaction<'a, R>>,
    child: PreparedGuard,
    poison: Arc<TransactionLineageV1>,
    core: WorkIdentityV1,
    _charge: MemoryReservation,
}
impl<R: MerkleNodeReader> Drop for StagedExecutionBranchV1<'_, R> {
    fn drop(&mut self) {
        if self.parent.is_some() {
            self.poison.poison.store(true, Ordering::Release)
        }
    }
}
fn charge(
    common: &mut FormalBoundedContextV1<'_>,
    steps: usize,
    bytes: usize,
) -> Result<(), StagedExecutionBranchErrorV1> {
    common.charge(
        u64::try_from(steps).map_err(|_| ExecutionError::ResourceLimited("staged branch steps"))?,
        u64::try_from(bytes).map_err(|_| ExecutionError::ResourceLimited("staged branch bytes"))?,
    )?;
    Ok(())
}
impl<'a, R: MerkleNodeReader> ExecutionTransaction<'a, R> {
    pub fn begin_staged_branch_v1(
        &mut self,
        common: &mut FormalBoundedContextV1<'_>,
        guard: &PreparedGuard,
        live: &ExecutionFence,
    ) -> Result<StagedExecutionBranchV1<'a, R>, StagedExecutionBranchErrorV1> {
        let result = (|| {
            self.validate_guard(guard, live)?;
            if !self.uses_budget(common.memory()) {
                return Err(ExecutionError::Invalid("staged branch source/core").into());
            }
            let workspace_bytes = BASE_WORKSPACE
                .checked_add(self.parent.roots.world_id.len())
                .and_then(|n| n.checked_add(512))
                .ok_or(ExecutionError::ResourceLimited("staged branch workspace"))?;
            charge(common, 1, workspace_bytes)?;
            let workspace = self
                .memory
                .reserve(workspace_bytes, MemoryClass::Ordinary)
                .map_err(ExecutionError::Memory)?;
            let identity = self
                .memory
                .reserve(
                    owner_admission_bytes().max(GUARD_BYTES),
                    MemoryClass::Ordinary,
                )
                .map_err(ExecutionError::Memory)?;
            let token_fee = self
                .memory
                .reserve(
                    std::mem::size_of::<StagedExecutionBranchV1<R>>(),
                    MemoryClass::Ordinary,
                )
                .map_err(ExecutionError::Memory)?;
            let mut entries: [BTreeMap<Vec<u8>, Entry>; 6] =
                std::array::from_fn(|_| BTreeMap::new());
            for (target, source) in entries.iter_mut().zip(&self.entries) {
                for (key, value) in source {
                    let bytes = key
                        .len()
                        .checked_add(512)
                        .ok_or(ExecutionError::ResourceLimited("staged branch entry"))?;
                    let depth = 1 + source.len().ilog2() as usize;
                    charge(
                        common,
                        depth,
                        key.len()
                            .checked_mul(depth)
                            .and_then(|n| n.checked_add(512))
                            .ok_or(ExecutionError::ResourceLimited("staged clone comparisons"))?,
                    )?;
                    let fee = self
                        .memory
                        .reserve(bytes, MemoryClass::Ordinary)
                        .map_err(ExecutionError::Memory)?;
                    target.insert(
                        key.clone(),
                        Entry {
                            before: value.before,
                            after: value.after,
                            _charge: fee,
                        },
                    );
                }
            }
            let mut facts = BTreeMap::new();
            for (index, fact) in &self.facts {
                charge(common, 1 + self.facts.len().ilog2() as usize, 512)?;
                let fee = self
                    .memory
                    .reserve(512, MemoryClass::Ordinary)
                    .map_err(ExecutionError::Memory)?;
                facts.insert(
                    *index,
                    Fact {
                        value: fact.value,
                        _charge: fee,
                    },
                );
            }
            // No ancestor graph/query: one paid O(1) owner per actual DFS child.
            // The same domain's poison immediately reaches every active level.
            charge(
                common,
                2,
                owner_admission_bytes()
                    .max(GUARD_BYTES)
                    .checked_add(std::mem::size_of::<StagedExecutionBranchV1<R>>())
                    .ok_or(ExecutionError::ResourceLimited("staged owner metadata"))?,
            )?;
            let domain = self.owner.domain.clone();
            let start = domain
                .next
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |next| {
                    next.checked_add(1)
                })
                .map_err(|_| ExecutionError::ResourceLimited("staged lineage position"))?;
            let owner = Arc::new(TransactionOwnerV1 {
                domain: domain.clone(),
                start,
                closed_end: std::sync::atomic::AtomicU64::new(0),
                _charge: identity,
            });
            let child = Self {
                parent: self.parent.clone(),
                operation: self.operation,
                fence: self.fence,
                source: self.source,
                memory: self.memory,
                limits: self.limits,
                entries,
                facts,
                reads: self.reads,
                dirty: self.dirty,
                revision: self.revision,
                mutation_revision: self.mutation_revision,
                owner,
                aborted: false,
                branch_ancestor: Some(self.owner.clone()),
                world_event_counter_claimed: std::sync::atomic::AtomicBool::new(
                    self.world_event_counter_claimed.load(Ordering::Acquire),
                ),
                _workspace: workspace,
            };
            let parent = std::mem::replace(self, child);
            Ok(StagedExecutionBranchV1 {
                parent: Some(parent),
                child: self.guard(),
                poison: domain,
                core: common.work().identity(),
                _charge: token_fee,
            })
        })();
        if result.is_err() {
            self.aborted = true
        }
        result
    }
}
impl<'a, R: MerkleNodeReader> StagedExecutionBranchV1<'a, R> {
    pub fn validate_current_branch(
        &self,
        tx: &ExecutionTransaction<'_, R>,
        common: &FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
    ) -> Result<(), StagedExecutionBranchErrorV1> {
        tx.validate_exact_transaction_identity(&self.child)?;
        tx.validate_guard(&tx.guard(), live)?;
        if self.parent.is_none()
            || self.core != common.work().identity()
            || !tx.uses_budget(common.memory())
            || !self._charge.uses_budget(common.memory())
        {
            return Err(ExecutionError::Invalid("staged branch actual identity/core").into());
        }
        Ok(())
    }
    /// Authenticate the actual parent's retained participant guard without
    /// accepting a guard minted by the child itself.
    pub fn validate_parent_participant(
        &self,
        guard: &PreparedGuard,
    ) -> Result<(), StagedExecutionBranchErrorV1> {
        let parent = self
            .parent
            .as_ref()
            .ok_or(ExecutionError::Invalid("staged parent missing"))?;
        parent.validate_exact_transaction_identity(guard)?;
        Ok(())
    }
    /// Commit final state/facts while preserving the actual parent's identity.
    pub fn commit(
        self,
        tx: &mut ExecutionTransaction<'a, R>,
        common: &mut FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
    ) -> Result<StagedBranchRejoinEvidenceV1, StagedExecutionBranchErrorV1> {
        self.finish(tx, common, live, true)
    }
    /// Discard writes/facts, retaining every genuine newly observed read. Consensus
    /// work and decoder/IO allowances belong to the caller and are never restored.
    pub fn discard(
        self,
        tx: &mut ExecutionTransaction<'a, R>,
        common: &mut FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
    ) -> Result<StagedBranchRejoinEvidenceV1, StagedExecutionBranchErrorV1> {
        self.finish(tx, common, live, false)
    }
    fn finish(
        mut self,
        tx: &mut ExecutionTransaction<'a, R>,
        common: &mut FormalBoundedContextV1<'_>,
        live: &ExecutionFence,
        commit: bool,
    ) -> Result<StagedBranchRejoinEvidenceV1, StagedExecutionBranchErrorV1> {
        self.validate_current_branch(tx, common, live)?;
        let parent = self
            .parent
            .as_ref()
            .ok_or(ExecutionError::Invalid("staged branch parent"))?;
        // Validate the copied immutable fact prefix; child operations can append only.
        let prefix_depth = tx
            .facts
            .len()
            .checked_add(1)
            .ok_or(ExecutionError::ResourceLimited("staged prefix depth"))?
            .ilog2() as usize
            + 1;
        charge(
            common,
            parent
                .facts
                .len()
                .checked_mul(prefix_depth)
                .and_then(|n| n.checked_add(1))
                .ok_or(ExecutionError::ResourceLimited("staged prefix steps"))?,
            parent
                .facts
                .len()
                .checked_mul(64)
                .and_then(|n| n.checked_mul(prefix_depth))
                .ok_or(ExecutionError::ResourceLimited("staged fact prefix"))?,
        )?;
        if tx.facts.len() < parent.facts.len()
            || parent
                .facts
                .iter()
                .any(|(i, f)| tx.facts.get(i).is_none_or(|v| v.value != f.value))
        {
            return Err(ExecutionError::Invalid("staged branch fact prefix").into());
        }
        let revision = tx
            .revision
            .checked_add(1)
            .ok_or(ExecutionError::ResourceLimited("staged branch revision"))?;
        if !commit {
            for (entries, old) in tx.entries.iter().zip(&parent.entries) {
                let depth = old
                    .len()
                    .checked_add(1)
                    .ok_or(ExecutionError::ResourceLimited("staged merge depth"))?
                    .ilog2() as usize
                    + 1;
                charge(common, entries.len(), 0)?;
                for key in entries.keys() {
                    charge(
                        common,
                        depth,
                        key.len()
                            .checked_mul(depth)
                            .ok_or(ExecutionError::ResourceLimited("staged merge keys"))?,
                    )?;
                }
            }
        }
        charge(common, 2, 512)?;
        let fee = tx
            .memory
            .reserve(
                std::mem::size_of::<StagedBranchRejoinEvidenceV1>(),
                MemoryClass::Ordinary,
            )
            .map_err(ExecutionError::Memory)?;
        let evidence = StagedBranchRejoinEvidenceV1 {
            child: PreparedGuard {
                owner: self.child.owner.clone(),
                revision: self.child.revision,
                mutation_revision: self.child.mutation_revision,
                fence: self.child.fence,
            },
            child_final_revision: tx.revision,
            parent: PreparedGuard {
                owner: parent.owner.clone(),
                revision,
                mutation_revision: Some(revision),
                fence: parent.fence,
            },
            disposition: if commit {
                StagedBranchDispositionV1::Committed
            } else {
                StagedBranchDispositionV1::Discarded
            },
            core: self.core,
            memory: tx.memory.clone(),
            _fee: fee,
        };
        self.child.owner.closed_end.store(
            self.child.owner.domain.next.load(Ordering::Acquire),
            Ordering::Release,
        );
        let mut parent = self.parent.take().expect("validated opaque staged parent");
        if !commit {
            for (entries, old) in tx.entries.iter_mut().zip(&parent.entries) {
                for (key, entry) in entries {
                    entry.after = old.get(key).map_or(entry.before, |base| base.after)
                }
            }
        }
        parent.entries =
            std::mem::replace(&mut tx.entries, std::array::from_fn(|_| BTreeMap::new()));
        parent.reads = tx.reads;
        if commit {
            parent.facts = std::mem::take(&mut tx.facts);
            parent.dirty = tx.dirty;
        }
        parent.revision = revision;
        parent.mutation_revision = revision;
        *tx = parent;
        Ok(evidence)
    }
}

#[cfg(test)]
#[path = "incremental_transaction_branch_tests.rs"]
mod tests;
