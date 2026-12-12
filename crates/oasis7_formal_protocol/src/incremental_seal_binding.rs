//! A process-local witness of ONE successful real transaction seal.
//! It is neither execution acceptance nor durable/selected-head authority.
//! It binds only the source guard, memory pool and after-root digest, not the
//! complete transition's operation, read/write/fact payloads or new-node bytes.
//! Consumers must not use root equality as authentication of a modified package.
use super::*;
/// No public constructor or Clone: arbitrary public PreparedTransition values
/// cannot manufacture the opaque guard owner captured by the actual seal.
#[derive(Debug)]
pub struct SealedExecutionBindingV1 {
    guard: PreparedGuard,
    after_roots: [u8; 32],
    memory: MemoryBudget,
}
impl SealedExecutionBindingV1 {
    pub fn after_roots_digest(&self) -> [u8; 32] {
        self.after_roots
    }
    pub fn validate_source_guard(
        &self,
        guard: &PreparedGuard,
        memory: &MemoryBudget,
    ) -> Result<(), ExecutionError> {
        if !self.memory.same_pool(memory)
            || !self.guard.owner.uses_budget(memory)
            || !guard.owner.uses_budget(memory)
        {
            return Err(ExecutionError::Invalid("sealed binding memory pool"));
        }
        if !Arc::ptr_eq(&self.guard.owner, &guard.owner)
            || self.guard.revision != guard.revision
            || self.guard.fence != guard.fence
        {
            return Err(ExecutionError::StaleGuard);
        }
        Ok(())
    }
    pub fn validate_after_roots(
        &self,
        roots: &RootSetV1,
        memory: &MemoryBudget,
    ) -> Result<(), ExecutionError> {
        if !self.memory.same_pool(memory) {
            return Err(ExecutionError::Invalid("sealed binding memory pool"));
        }
        // RootSet's original format bounds world_id to 256 and the canonical image
        // to 1024 bytes. This phase pays for its actual canonical digest buffer.
        let _phase = memory.reserve(4096, MemoryClass::Ordinary)?;
        if roots.digest()? != self.after_roots {
            return Err(ExecutionError::Invalid("sealed binding after roots"));
        }
        Ok(())
    }
}
/// The transition remains ordinary provisional material. The private binding
/// only authenticates its actual same-process seal/source-guard relationship.
pub struct SealedExecutionTransitionV1 {
    transition: ReservedValue<PreparedTransition>,
    binding: ReservedValue<SealedExecutionBindingV1>,
}
impl SealedExecutionTransitionV1 {
    pub fn transition(&self) -> &ReservedValue<PreparedTransition> {
        &self.transition
    }
    pub fn binding(&self) -> &ReservedValue<SealedExecutionBindingV1> {
        &self.binding
    }
    pub fn into_parts(
        self,
    ) -> (
        ReservedValue<PreparedTransition>,
        ReservedValue<SealedExecutionBindingV1>,
    ) {
        (self.transition, self.binding)
    }
}
impl<R: MerkleNodeReader> ExecutionTransaction<'_, R> {
    /// Preserve legacy seal behavior and mint a witness only AFTER its real
    /// success. Failure never exposes a binding for a partial/forged transition.
    pub fn seal_with_binding(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
    ) -> Result<SealedExecutionTransitionV1, ExecutionError> {
        self.validate_guard(guard, live)?;
        let memory = self.memory.clone();
        let charge = memory.reserve(
            std::mem::size_of::<SealedExecutionBindingV1>()
                + std::mem::size_of::<SealedExecutionTransitionV1>()
                + 128,
            MemoryClass::Ordinary,
        )?;
        let _phase = memory.reserve(4096, MemoryClass::Ordinary)?;
        let captured = self.guard();
        let transition = self.seal(guard, live, next_tick)?;
        let after_roots = transition.record.after.digest()?;
        Ok(SealedExecutionTransitionV1 {
            transition,
            binding: charge.retain(SealedExecutionBindingV1 {
                guard: captured,
                after_roots,
                memory,
            }),
        })
    }

    /// Seal a replayed delta and its exact after roots under the caller's Work.
    // dark: #8601
    pub fn seal_with_binding_with_work(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<SealedExecutionTransitionV1, ExecutionError> {
        work(1, 0)?;
        self.validate_guard(guard, live)?;
        let memory = self.memory.clone();
        let charge = memory.reserve(
            std::mem::size_of::<SealedExecutionBindingV1>()
                + std::mem::size_of::<SealedExecutionTransitionV1>()
                + 128,
            MemoryClass::Ordinary,
        )?;
        let captured = self.guard();
        let transition = self
            .seal_inner(
                guard,
                live,
                next_tick,
                &mut || false,
                None::<fn(&RootSetV1) -> Result<[ExecutionFactRefV1; 0], std::convert::Infallible>>,
                work,
            )
            .map_err(|error| match error {
                SealWithFinalFactError::Execution(error) => error,
                SealWithFinalFactError::Cancelled => ExecutionError::Aborted,
                SealWithFinalFactError::Producer(never) => match never {},
            })?;
        let after_roots = transition.record.after.digest_bounded_with_work(
            &memory,
            MemoryClass::Ordinary,
            work,
        )?;
        work(1, 0)?;
        Ok(SealedExecutionTransitionV1 {
            transition,
            binding: charge.retain(SealedExecutionBindingV1 {
                guard: captured,
                after_roots,
                memory,
            }),
        })
    }

    /// The same witness for the complete profile: final Result originals still
    /// come only from the existing frozen-after-root producer and real seal.
    #[allow(clippy::too_many_arguments)]
    pub fn seal_with_final_results_and_binding<E>(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
        mut cancelled: impl FnMut() -> bool,
        produce: impl FnOnce(&RootSetV1) -> Result<[ExecutionFactRefV1; 2], E>,
    ) -> Result<SealedExecutionTransitionV1, SealWithFinalFactError<E>> {
        self.seal_with_final_results_and_binding_with_work(
            guard,
            live,
            next_tick,
            &mut cancelled,
            produce,
            &mut |_, _| Ok(()),
        )
    }
    pub fn seal_with_final_results_and_binding_with_work<E>(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
        mut cancelled: impl FnMut() -> bool,
        produce: impl FnOnce(&RootSetV1) -> Result<[ExecutionFactRefV1; 2], E>,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<SealedExecutionTransitionV1, SealWithFinalFactError<E>> {
        work(1, 0)?;
        self.validate_guard(guard, live)?;
        let memory = self.memory.clone();
        let charge = memory
            .reserve(
                std::mem::size_of::<SealedExecutionBindingV1>()
                    + std::mem::size_of::<SealedExecutionTransitionV1>()
                    + 128,
                MemoryClass::Ordinary,
            )
            .map_err(ExecutionError::Memory)?;
        let _phase = memory
            .reserve(4096, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        let captured = self.guard();
        let transition =
            self.seal_inner(guard, live, next_tick, &mut cancelled, Some(produce), work)?;
        let roots = &transition.record.after;
        let n = b"oasis7.iws.root-set.v1\0".len()
            + 4
            + 2
            + roots.world_id.len()
            + 48
            + 6 * crate::incremental_state::STATE_ROOT_BYTES;
        work(
            20,
            (n * 2 + roots.world_id.len() + 6 * 64 + 6 * crate::incremental_state::STATE_ROOT_BYTES)
                as u64,
        )?;
        let after_roots = transition.record.after.digest()?;
        if cancelled() {
            return Err(SealWithFinalFactError::Cancelled);
        }
        Ok(SealedExecutionTransitionV1 {
            transition,
            binding: charge.retain(SealedExecutionBindingV1 {
                guard: captured,
                after_roots,
                memory,
            }),
        })
    }
    /// Opaque same-transaction seal for the independent three-Result profile.
    #[allow(clippy::too_many_arguments)]
    pub fn seal_with_proof_ledger_results_and_binding<E>(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
        mut cancelled: impl FnMut() -> bool,
        produce: impl FnOnce(&RootSetV1) -> Result<[ExecutionFactRefV1; 3], E>,
    ) -> Result<SealedExecutionTransitionV1, SealWithFinalFactError<E>> {
        self.seal_with_proof_ledger_results_and_binding_with_work(
            guard,
            live,
            next_tick,
            &mut cancelled,
            produce,
            &mut |_, _| Ok(()),
        )
    }
    pub fn seal_with_proof_ledger_results_and_binding_with_work<E>(
        self,
        guard: &PreparedGuard,
        live: &ExecutionFence,
        next_tick: u64,
        mut cancelled: impl FnMut() -> bool,
        produce: impl FnOnce(&RootSetV1) -> Result<[ExecutionFactRefV1; 3], E>,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> Result<SealedExecutionTransitionV1, SealWithFinalFactError<E>> {
        work(1, 0)?;
        self.validate_guard(guard, live)?;
        let memory = self.memory.clone();
        let charge = memory
            .reserve(
                std::mem::size_of::<SealedExecutionBindingV1>()
                    + std::mem::size_of::<SealedExecutionTransitionV1>()
                    + 128,
                MemoryClass::Ordinary,
            )
            .map_err(ExecutionError::Memory)?;
        let _phase = memory
            .reserve(4096, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        let captured = self.guard();
        let transition =
            self.seal_inner(guard, live, next_tick, &mut cancelled, Some(produce), work)?;
        let roots = &transition.record.after;
        let n = b"oasis7.iws.root-set.v1\0".len()
            + 4
            + 2
            + roots.world_id.len()
            + 48
            + 6 * crate::incremental_state::STATE_ROOT_BYTES;
        work(
            20,
            (n * 2 + roots.world_id.len() + 6 * 64 + 6 * crate::incremental_state::STATE_ROOT_BYTES)
                as u64,
        )?;
        let after_roots = transition.record.after.digest()?;
        if cancelled() {
            return Err(SealWithFinalFactError::Cancelled);
        }
        Ok(SealedExecutionTransitionV1 {
            transition,
            binding: charge.retain(SealedExecutionBindingV1 {
                guard: captured,
                after_roots,
                memory,
            }),
        })
    }
}
#[cfg(test)]
#[path = "incremental_seal_binding_tests.rs"]
mod tests;
