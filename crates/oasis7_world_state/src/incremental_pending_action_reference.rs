//! Authenticated Scheduler-root DATA references for ordered pending Action originals.
//! This layer does not decode all 92 Action variants, validate an actor, select
//! the FIFO head, or grant Rule/Accepted/GEN/commit authority.
use crate::{
    events::ActionEnvelope,
    incremental_field_member::{
        FieldDescriptor, FieldDestination, FieldOwner, FieldShape, MemberPayloadCodecV1,
        MemberPayloadRefV1, MemberRecordError, MemberRecordWriteContext,
        WorldFieldKeyV1, WorldFieldRecordKindV1, write_member_record_v1,
    },
    incremental_field_presence::{
        PresenceRecordLimitsV1, PresenceRecordWriteContext, write_field_metadata_v1,
    },
    incremental_field_read::WorldFieldReadContextV1,
};
use oasis7_formal_protocol::{
    incremental_artifacts::OriginalArtifactRefV1,
    incremental_execution::ExecutionWriteV1,
    incremental_state::{MerkleNodeReader, StateNamespaceV1},
    incremental_value::{ValueNodeReader, ValueNodeWriter, ValueTreeError},
};
use oasis7_proto::memory_budget::ReservedValue;
use std::collections::VecDeque;

/// One immutable ordered row in the Scheduler namespace, not an execution token.
pub const PENDING_ACTIONS_FIELD_V1: FieldDescriptor = FieldDescriptor {
    owner: FieldOwner::Runtime,
    name: "pending_actions",
    shape: FieldShape::Ordered,
    destination: FieldDestination::State(StateNamespaceV1::Scheduler),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingActionPositionV1 {
    pub era: u64,
    pub ordinal: u64,
}

/// Authenticated *data* from a caller-supplied committed Scheduler root.
/// An original locator is not sufficient to prove the Action bytes or actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingActionReferenceV1 {
    pub position: PendingActionPositionV1,
    pub action_id: u64,
    pub original: OriginalArtifactRefV1,
}

const ROW_BYTES: usize = 7 * 8;

fn debit(remaining: &mut u64) -> Result<(), ValueTreeError> {
    *remaining = remaining
        .checked_sub(1)
        .ok_or(ValueTreeError::ResourceLimited("pending action reference rows"))?;
    Ok(())
}

/// Produce real generic Scheduler value pages and provisional execution writes.
/// The caller's `persist` must complete the original physical ObjectStore
/// write and readback; this function does not mint its own content identity.
/// W2 must verify the original and qualified root before selecting this data.
pub fn prepare_pending_action_references_genesis_v1<
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    P: FnMut(u64, &ActionEnvelope) -> Result<OriginalArtifactRefV1, ValueTreeError>,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
>(
    source: &VecDeque<ActionEnvelope>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
    persist: &mut P,
    sink: &mut S,
) -> Result<(), MemberRecordError> {
    if (ctx.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    debit(remaining)?;
    let meta = write_field_metadata_v1(
        PENDING_ACTIONS_FIELD_V1,
        &mut PresenceRecordWriteContext {
            sink: &mut *ctx.sink,
            memory: ctx.memory,
            io: &mut *ctx.io,
            key_work: &mut *ctx.key_work,
            limits: PresenceRecordLimitsV1 {
                semantic_bytes: ctx.limits.semantic_bytes,
                record_bytes: ctx.limits.record_bytes,
            },
            cancelled: &mut ctx.cancelled,
        },
    )?;
    crate::incremental_field_write::emit(meta.field_key, meta.value_root, ctx, sink)?;
    for (ordinal, envelope) in source.iter().enumerate() {
        if (ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        debit(remaining)?;
        let ordinal =
            u64::try_from(ordinal).map_err(|_| MemberRecordError::Invalid("pending ordinal"))?;
        let original = persist(ordinal, envelope)?;
        if original.byte_len == 0 || original.id == [0; 32] {
            return Err(MemberRecordError::Invalid("pending original identity"));
        }
        if (ctx.cancelled)() {
            return Err(ValueTreeError::Cancelled.into());
        }
        // The shared schema-owned FixedU64x7 codec preserves all 32 original
        // hash bytes as four big-endian words; no unregistered Bytes/Ordered
        // shape or shadow JSON grammar is introduced.
        let mut payload = [0u64; 7];
        payload[0] = envelope.id;
        payload[1] = original.byte_len;
        for (i, word) in payload[2..6].iter_mut().enumerate() {
            *word = u64::from_be_bytes(original.id[i * 8..i * 8 + 8].try_into().unwrap());
        }
        payload[6] = 1; // v1 row discriminator, fail closed on other layouts
        let member = write_member_record_v1(
            PENDING_ACTIONS_FIELD_V1,
            WorldFieldRecordKindV1::Entry,
            &(0u64, ordinal),
            MemberPayloadRefV1::FixedU64x7(payload),
            ctx,
        )?;
        crate::incremental_field_write::emit(member.field_key, member.value_root, ctx, sink)?;
    }
    Ok(())
}

/// Consume exactly one row from the authenticated *caller-provided* Scheduler
/// state root using the original WorldFieldReadContext and finite IO/work.
/// No in-memory writer receipt can substitute for the rooted row.
pub fn read_pending_action_reference_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    position: PendingActionPositionV1,
) -> Result<Option<PendingActionReferenceV1>, ValueTreeError> {
    ctx.check()?;
    if ctx.root.namespace != StateNamespaceV1::Scheduler {
        return Err(ValueTreeError::Invalid("pending Scheduler root namespace"));
    }
    let metadata = WorldFieldKeyV1::new(
        PENDING_ACTIONS_FIELD_V1,
        WorldFieldRecordKindV1::Metadata,
        None,
    )
    .map_err(ValueTreeError::Invalid)?;
    let meta_root = ctx
        .lookup(&metadata)?
        .ok_or(ValueTreeError::Invalid("pending metadata missing"))?;
    ctx.records().presence(&meta_root, &metadata, 0)?;
    let (key, semantic_bytes) = ctx.key(
        PENDING_ACTIONS_FIELD_V1,
        WorldFieldRecordKindV1::Entry,
        &(position.era, position.ordinal),
    )?;
    let Some(root) = ctx.lookup(&key)? else {
        return Ok(None);
    };
    let bytes: [u8; ROW_BYTES] = ctx
        .records()
        .fixed(
            &root,
            &key,
            semantic_bytes,
            MemberPayloadCodecV1::FixedU64x7,
        )?;
    if u64::from_be_bytes(bytes[48..].try_into().unwrap()) != 1 {
        return Err(ValueTreeError::Invalid("pending reference schema"));
    }
    let original = OriginalArtifactRefV1 {
        byte_len: u64::from_be_bytes(bytes[8..16].try_into().unwrap()),
        id: bytes[16..48].try_into().unwrap(),
    };
    if original.byte_len == 0 || original.id == [0; 32] {
        return Err(ValueTreeError::Invalid("pending original row identity"));
    }
    Ok(Some(PendingActionReferenceV1 {
        position,
        action_id: u64::from_be_bytes(bytes[..8].try_into().unwrap()),
        original,
    }))
}
