use super::{
    World,
    incremental_body::{BodyMutationContext, BodyMutationError, write_field_bytes},
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, ExecutionTransaction},
    incremental_state::{MerkleNodeReader, StateNamespaceV1 as Ns},
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryClass;
pub use oasis7_runtime_paged_domain_steps::world::incremental_allocators::*;

impl World {
    /// Borrow all four original pairs. No journal scan, ID allocation or head publication.
    pub fn write_iws_allocator_genesis<
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        F: FnMut(&[u8], [u8; 32]) -> Result<(), BodyMutationError>,
    >(
        &self,
        context: &mut BodyMutationContext<'_, W, C>,
        mut emit: F,
    ) -> Result<(), BodyMutationError> {
        let _charge = context
            .memory
            .reserve(4096, MemoryClass::Ordinary)
            .map_err(ExecutionError::Memory)?;
        for (allocator, next, era) in [
            (
                RuntimeAllocatorV1::Event,
                self.next_event_id,
                self.next_event_id_era,
            ),
            (
                RuntimeAllocatorV1::Action,
                self.next_action_id,
                self.next_action_id_era,
            ),
            (
                RuntimeAllocatorV1::Intent,
                self.next_intent_id,
                self.next_intent_id_era,
            ),
            (
                RuntimeAllocatorV1::Proposal,
                self.next_proposal_id,
                self.next_proposal_id_era,
            ),
        ] {
            check(context)?;
            let (key, length) = allocator.key();
            let (bytes, size) = allocator.encode(RuntimeSequenceV1 { next, era });
            let id = write_field_bytes(&bytes[..size], context)?;
            emit(&key[..length], id)?;
        }
        check(context)
    }
    /// Read exact original control values; a failure poisons the shared transaction.
    pub fn read_iws_allocator<R: MerkleNodeReader, V: ValueNodeReader, W, C: FnMut() -> bool>(
        allocator: RuntimeAllocatorV1,
        txn: &mut ExecutionTransaction<'_, R>,
        values: &V,
        context: &mut BodyMutationContext<'_, W, C>,
    ) -> Result<RuntimeSequenceV1, BodyMutationError> {
        txn.contribute(|txn| read(allocator, txn, values, context))
    }
    /// Allocate using the original rollover rule and exact overlay precondition.
    /// The caller owns all linked business, event, preallocation and acceptance obligations.
    pub fn contribute_iws_allocate<
        R: MerkleNodeReader,
        V: ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        allocator: RuntimeAllocatorV1,
        expected: RuntimeSequenceV1,
        txn: &mut ExecutionTransaction<'_, R>,
        values: &V,
        context: &mut BodyMutationContext<'_, W, C>,
    ) -> Result<(u64, RuntimeSequenceV1), BodyMutationError> {
        txn.contribute(|txn| {
            let current = read(allocator, txn, values, context)?;
            if current != expected {
                return Err(BodyMutationError::Invalid("runtime allocator precondition"));
            }
            let (allocated, next, era) =
                Self::preview_rolling_sequence_id(current.next, current.era);
            let after = RuntimeSequenceV1 { next, era };
            let (key, length) = allocator.key();
            let (bytes, size) = allocator.encode(after);
            let id = write_field_bytes(&bytes[..size], context)?;
            txn.write(Ns::Allocator, &key[..length], Some(id))?;
            check(context)?;
            Ok((allocated, after))
        })
    }
}

#[cfg(test)]
#[path = "incremental_allocators_tests.rs"]
mod tests;

#[cfg(test)]
use oasis7_formal_protocol::incremental_value::ValueTreeError;
