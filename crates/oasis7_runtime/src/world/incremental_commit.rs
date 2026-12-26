//! Runtime World delegation to `oasis7_runtime_paged_domain_steps::world::incremental_commit`.
use super::World;
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionFence, ExecutionTransaction},
    incremental_state::MerkleNodeReader,
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
pub use oasis7_runtime_paged_domain_steps::world::incremental_commit::{
    CommitPreparationRequest, ParentCommitView, PreparedRuntimeCommit, prepare_runtime_commit,
};

impl World {
    pub fn prepare_iws_commit<R: MerkleNodeReader, E: From<ExecutionError>>(
        &self,
        request: &CommitPreparationRequest<'_>,
        source: &R,
        memory: &MemoryBudget,
        live_fence: impl FnMut() -> Result<ExecutionFence, E>,
        apply: impl FnOnce(&World, &mut ExecutionTransaction<'_, R>) -> Result<(), E>,
    ) -> Result<ReservedValue<PreparedRuntimeCommit>, E> {
        prepare_runtime_commit(request, source, memory, live_fence, |txn| apply(self, txn))
    }
}
