//! One real root-backed Scheduler row DATA consumer joined to the independent
//! physical Action original reader. The caller supplies an already chosen root;
//! this does not qualify a RootSet, select the FIFO, verify actor/Rule, execute
//! an Action, or mint Accepted/GEN/Hot/Host authority.
use super::*;
use oasis7_formal_protocol::{
    incremental_material::OriginalObjectStreamReader,
    incremental_state::{MerkleNodeReader, StateScanBudget},
    incremental_value::{ValueNodeReader, ValueReadContext, ValueTreeError},
};
use oasis7_world_incremental::{
    incremental_field_read::WorldFieldReadContextV1,
    incremental_pending_action_reference::{
        PendingActionPositionV1, PendingActionRecordDataV1, PendingActionReferenceV1,
        RecoveredPendingActionRecordV1, read_pending_action_record_data_v1,
        read_pending_action_reference_v1,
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
    check_source(ctx.values.memory, ctx.values.class, originals, cancelled)?;
    let Some(reference) = read_pending_action_reference_v1(ctx, position)? else {
        return Ok(None);
    };
    read_bound_original(
        reference,
        ctx.values.memory,
        work,
        cancelled,
        max_action_bytes,
        originals,
    )
    .map(Some)
}

fn check_source<O: OriginalObjectStreamReader>(
    memory: &MemoryBudget,
    class: MemoryClass,
    originals: &O,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), BodyMutationError> {
    // Refuse mixed pools/classes before spending any source read or creating
    // a provisional returned locator. The Merkle reader validates its own
    // source pool/namespace and exact original semantic key separately.
    if class != MemoryClass::Ordinary
        || !originals.allocation_budget().same_pool(memory)
        || originals.allocation_class() != MemoryClass::Ordinary
    {
        return Err(BodyMutationError::Invalid(
            "rooted pending Action physical source pool/class",
        ));
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(())
}

fn read_bound_original<O: OriginalObjectStreamReader>(
    reference: PendingActionReferenceV1,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    originals: &mut O,
) -> Result<RootedPendingActionOriginalDataV1, BodyMutationError>
where
    O::Error: std::error::Error + Send + Sync + 'static,
{
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let data = super::reader::read_pending_action_original_data_v1(
        reference.original,
        memory,
        work,
        cancelled,
        max_action_bytes,
        originals,
    )?;
    // A producer receipt or loose original hash is never an alternative to
    // the exact rooted reference. This pairing is still DATA, not a FIFO head.
    if data.original() != reference.original {
        return Err(BodyMutationError::Invalid(
            "rooted pending Action original mismatch",
        ));
    }
    let action_id = original_id::read_id(data.as_bytes(), memory, work, cancelled)?;
    if action_id != reference.action_id {
        return Err(BodyMutationError::Invalid(
            "rooted pending Action business ID mismatch",
        ));
    }
    Ok(RootedPendingActionOriginalDataV1 {
        reference,
        original: data,
    })
}

/// One selected row's DATA. A typed envelope is exposed only after its full
/// canonical encoding matches the independent physical original.
pub struct RootedPendingActionRecordDataV1 {
    original: RootedPendingActionOriginalDataV1,
    typed: Option<Box<RecoveredPendingActionRecordV1>>,
}
impl RootedPendingActionRecordDataV1 {
    pub fn original(&self) -> &RootedPendingActionOriginalDataV1 {
        &self.original
    }
    pub fn envelope(&self) -> Option<&ActionEnvelope> {
        self.typed.as_ref().map(|row| row.envelope())
    }
    pub fn actor_id(&self) -> Option<&str> {
        self.envelope()?.action.actor_id()
    }
}

/// Recover a typed envelope from Scheduler pages and compare every canonical
/// byte to the separately reopened original. Older rows retain original DATA.
#[allow(clippy::too_many_arguments)]
pub fn read_rooted_pending_action_record_data_v1<M, R, E, C, O>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    position: PendingActionPositionV1,
    scan: &mut StateScanBudget,
    max_heap_per_tree: usize,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    originals: &mut O,
) -> Result<Option<RootedPendingActionRecordDataV1>, BodyMutationError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    O: OriginalObjectStreamReader,
    O::Error: std::error::Error + Send + Sync + 'static,
{
    let memory = ctx.values.memory;
    let mut stop = || (ctx.cancelled)() || cancelled();
    check_source(memory, ctx.values.class, originals, &mut stop)?;
    let row = read_pending_action_record_data_v1(
        &mut WorldFieldReadContextV1 {
            root: ctx.root,
            state: ctx.state,
            values: ValueReadContext {
                source: ctx.values.source,
                memory,
                class: ctx.values.class,
                io: &mut *ctx.values.io,
            },
            key_work: &mut *ctx.key_work,
            semantic_bytes: ctx.semantic_bytes,
            record_bytes: ctx.record_bytes,
            take_state_error: &mut ctx.take_state_error,
            cancelled: &mut stop,
        },
        position,
        scan,
        max_heap_per_tree,
    )?;
    let Some(row) = row else { return Ok(None) };
    let (reference, typed) = match row {
        PendingActionRecordDataV1::Legacy(reference) => (reference, None),
        PendingActionRecordDataV1::Typed(record) => (
            PendingActionReferenceV1 {
                position,
                action_id: record.envelope().id,
                original: record.original(),
            },
            Some(record),
        ),
    };
    let original = read_bound_original(
        reference,
        memory,
        work,
        &mut stop,
        max_action_bytes,
        originals,
    )?;
    if let Some(record) = &typed
        && !crate::world::incremental_body_event::original::compare_original(
            record.envelope(),
            original.as_bytes(),
            memory,
            work,
            &mut stop,
        )?
    {
        return Err(BodyMutationError::Invalid(
            "rooted pending Action canonical mismatch",
        ));
    }
    Ok(Some(RootedPendingActionRecordDataV1 { original, typed }))
}
