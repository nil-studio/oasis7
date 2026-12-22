//! Single-parent incremental execution transactions and complete transitions.
//! Integrity checks here never replace execution legality or original authority.
use crate::incremental_state::{
    MerkleNodeReader, STATE_MAX_KEY_BYTES, StateDeltaV1, StateNamespaceV1, StateNodeWriteV1,
    StateRootV1, StateWriteV1,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation, ReservedValue};

pub use oasis7_formal_incremental::incremental_execution::RootSetV1;
#[path = "incremental_transaction.rs"]
mod transaction;
pub use transaction::{
    CurrentRootsPreviewErrorV1, CurrentRootsPreviewV1, ExecutionTransaction, PreparedGuard,
    SealWithFinalFactError, SealedExecutionBindingV1, SealedExecutionTransitionV1,
    StagedBranchDispositionV1, StagedBranchRejoinEvidenceV1, StagedExecutionBranchErrorV1,
    StagedExecutionBranchV1, TransactionLimits,
};
#[path = "incremental_transition.rs"]
mod transition;
pub use transition::{PreparedTransition, TransitionRecordV1, TransitionVerifier};
#[path = "incremental_execution_codec.rs"]
mod codec;

pub use oasis7_formal_incremental::incremental_execution::{
    EXECUTION_MAX_FACTS, EXECUTION_MAX_READS, EXECUTION_MAX_RECORD_BYTES, EXECUTION_MAX_WRITES,
    ExecutionError,
};
pub(crate) use oasis7_formal_incremental::incremental_execution::{
    NAMESPACES, namespace_index, validate_source_budget,
};

/// An exact binding supplied by the original authority adapter. Possessing
/// these bytes alone does not prove writer qualification or grant a new epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthorityBinding {
    pub token: [u8; 32],
    pub epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionFence {
    pub parent_commit: [u8; 32],
    pub parent_roots: [u8; 32],
    pub authority: AuthorityBinding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionParent {
    pub commit: [u8; 32],
    pub roots: RootSetV1,
    pub authority: AuthorityBinding,
}
impl ExecutionParent {
    pub fn fence(&self) -> Result<ExecutionFence, ExecutionError> {
        Ok(ExecutionFence {
            parent_commit: self.commit,
            parent_roots: self.roots.digest()?,
            authority: self.authority,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionReadV1 {
    pub namespace: StateNamespaceV1,
    pub key: Vec<u8>,
    pub before: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionWriteV1 {
    pub namespace: StateNamespaceV1,
    pub mutation: StateWriteV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExecutionFactKindV1 {
    Input = 1,
    Result = 2,
    Event = 3,
}

/// Original facts stay in execution order even if final writes cancel out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionFactRefV1 {
    pub kind: ExecutionFactKindV1,
    pub id: [u8; 32],
}

fn validate_key(key: &[u8]) -> Result<(), ExecutionError> {
    if key.len() > STATE_MAX_KEY_BYTES {
        return Err(ExecutionError::Invalid("state key bound"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "incremental_execution_tests.rs"]
mod tests;
