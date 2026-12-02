//! One real root-backed Scheduler row DATA consumer joined to the independent
//! physical Action original reader. The caller supplies an already chosen root;
//! this does not qualify a RootSet, select the FIFO, verify actor/Rule, execute
//! an Action, or mint Accepted/GEN/Hot/Host authority.
use super::*;
use oasis7_formal_protocol::{
    incremental_material::OriginalObjectStreamReader,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueTreeError},
};
use oasis7_world_state::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_pending_action_reference::{
        PendingActionPositionV1, PendingActionReferenceV1, read_pending_action_reference_v1,
    },
};

#[path = "incremental_action_original_id.rs"]
mod original_id;

/// Physically reloaded, paid original DATA held with its rooted reference.
/// This cannot be cloned into an independent selection or execution token.
pub struct RootedPendingActionOriginalDataV1 {
    reference: PendingActionReferenceV1,
    original: PendingActionOriginalDataV1,
}
impl RootedPendingActionOriginalDataV1 {
    pub fn reference(&self) -> PendingActionReferenceV1 {
        self.reference
    }
    pub fn as_bytes(&self) -> &[u8] {
        self.original.as_bytes()
    }
    pub fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.original.uses_budget(memory)
    }
}

/// Read the exact ordered position from real Scheduler Merkle pages, then
/// reopen the corresponding *physical* ObjectStore original with the same
/// caller's Ordinary pool, finite Work and live cancellation. There is no
/// caller-provided ID fallback, no ActionEnvelope DTO clone, no root authority
/// or acceptance assumption. W2 still owes complete actor/canonical Action
/// qualification and FIFO head/peek/pop under the sole execution transaction.
#[allow(clippy::too_many_arguments)]
pub fn read_rooted_pending_action_original_data_v1<M, R, E, C, O>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    position: PendingActionPositionV1,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    originals: &mut O,
) -> Result<Option<RootedPendingActionOriginalDataV1>, BodyMutationError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    O: OriginalObjectStreamReader,
    O::Error: std::error::Error + Send + Sync + 'static,
{
    // Refuse mixed pools/classes before spending any source read or creating
    // a provisional returned locator. The Merkle reader validates its own
    // source pool/namespace and exact original semantic key separately.
    if ctx.values.class != MemoryClass::Ordinary
        || !originals.allocation_budget().same_pool(ctx.values.memory)
        || originals.allocation_class() != MemoryClass::Ordinary
    {
        return Err(BodyMutationError::Invalid(
            "rooted pending Action physical source pool/class",
        ));
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let Some(reference) = read_pending_action_reference_v1(ctx, position)? else {
        return Ok(None);
    };
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let data = super::reader::read_pending_action_original_data_v1(
        reference.original,
        ctx.values.memory,
        work,
        cancelled,
        max_action_bytes,
        originals,
    )?;
    // A producer receipt or loose original hash is never an alternative to
    // the exact rooted reference. This pairing is still DATA, not a FIFO head.
    if data.original() != reference.original {
        return Err(BodyMutationError::Invalid("rooted pending Action original mismatch"));
    }
    let action_id = original_id::read_id(data.as_bytes(), ctx.values.memory, work, cancelled)?;
    if action_id != reference.action_id {
        return Err(BodyMutationError::Invalid("rooted pending Action business ID mismatch"));
    }
    Ok(Some(RootedPendingActionOriginalDataV1 {
        reference,
        original: data,
    }))
}
