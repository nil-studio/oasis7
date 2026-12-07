//! Record-local typed pending Action columns, selected only for complete inputs.
//! A locator point-read does not decode the Action or qualify a FIFO position.
use super::*;
use crate::{
    incremental_field_member::*,
    incremental_record_tree::{RecordTreeLabelsV1, RecordTreeWritePolicyV1, append},
    incremental_semantic_key::{SemanticKeyV1, hash_semantic_key_v1},
};
use oasis7_formal_protocol::{
    incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1},
    incremental_state::{StatePageWriter, StateRootV1},
};
use oasis7_proto::memory_budget::MemoryClass;
#[path = "incremental_pending_action_scalar_recovery.rs"]
mod recovery;
#[path = "incremental_pending_action_scalar_schema.rs"]
mod schema;
pub use recovery::RecoveredPendingActionRecordV1;
pub(super) use recovery::recover_selected;
use recovery::{Cells, take};
#[path = "incremental_pending_action_scalar_writer.rs"]
mod writer;

const COLUMNS: FieldDescriptor = FieldDescriptor {
    owner: FieldOwner::Runtime,
    name: "pending_actions.columns",
    shape: FieldShape::Map,
    destination: FieldDestination::State(StateNamespaceV1::Scheduler),
};
fn invalid() -> ValueTreeError {
    ValueTreeError::Invalid("pending Action scalar record")
}
fn schema_id() -> [u8; 32] {
    *blake3::hash(b"oasis7.iws.pending-actions.columns.v1\0").as_bytes()
}

/// Produce one complete typed row or one original fixed locator per position.
/// The physical original callback runs exactly once for every Action.
#[allow(clippy::too_many_arguments)]
pub fn prepare_mixed_pending_action_references_genesis_v1<W, C, P, S>(
    source: &VecDeque<ActionEnvelope>,
    ctx: &mut MemberRecordWriteContext<'_, W, C>,
    remaining: &mut u64,
    cells: &mut u64,
    max_pending_node_bytes: usize,
    persist: &mut P,
    sink: &mut S,
) -> Result<(), MemberRecordError>
where
    W: StatePageWriter + ValueNodeReader,
    C: FnMut() -> bool,
    P: FnMut(u64, &ActionEnvelope) -> Result<OriginalArtifactRefV1, ValueTreeError>,
    S: FnMut(ReservedValue<ExecutionWriteV1>) -> Result<(), ValueTreeError>,
{
    prepare_rows(
        source,
        ctx,
        remaining,
        persist,
        sink,
        &mut |ordinal, input, original, ctx| {
            let position = PendingActionPositionV1 { era: 0, ordinal };
            writer::prepare_pending_scalar_record_v1(
                position,
                input,
                original,
                ctx,
                cells,
                max_pending_node_bytes,
            )
        },
    )
}

fn child(key: &WorldFieldKeyV1, bytes: &[u8]) -> Result<StateRootV1, ValueTreeError> {
    let owner = WorldFieldKeyV1::from_bytes(key.as_bytes())
        .map_err(ValueTreeError::Invalid)?
        .semantic_key
        .ok_or_else(invalid)?;
    let entry = RecordRootRefV1::from_canonical_bytes(bytes).map_err(|_| invalid())?;
    entry
        .validate_binding(&schema_id(), &owner, StateNamespaceV1::Scheduler)
        .cloned()
        .map_err(|_| invalid())
}

pub(super) fn locator<M, R, E, C>(
    ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
    position: PendingActionPositionV1,
    key: &WorldFieldKeyV1,
    bytes: &[u8],
) -> Result<PendingActionReferenceV1, ValueTreeError>
where
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
{
    fn column<
        const N: usize,
        M: MerkleNodeReader,
        R: ValueNodeReader,
        E: FnMut() -> Option<ValueTreeError>,
        C: FnMut() -> bool,
    >(
        ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>,
        tree: &StateRootV1,
        name: &str,
        codec: MemberPayloadCodecV1,
    ) -> Result<(WorldFieldKeyV1, [u8; N]), ValueTreeError> {
        let (key, len) = ctx.key(COLUMNS, WorldFieldRecordKindV1::Entry, name)?;
        let row = ctx.lookup_raw(tree, key.as_bytes())?.ok_or_else(invalid)?;
        let data = ctx.records().fixed(&row, &key, len, codec)?;
        Ok((key, data))
    }
    let _scratch = ctx.values.memory.reserve(8 << 10, ctx.values.class)?;
    let meta = WorldFieldKeyV1::new(COLUMNS, WorldFieldRecordKindV1::Metadata, None)
        .map_err(ValueTreeError::Invalid)?;
    let validate_tree = |ctx: &mut WorldFieldReadContextV1<'_, M, R, E, C>, root: &StateRootV1| {
        let value = ctx.lookup_raw(root, meta.as_bytes())?.ok_or_else(invalid)?;
        ctx.records().presence(&value, &meta, 0)
    };
    let stored = child(key, bytes)?;
    validate_tree(ctx, &stored)?;
    let (_, id): (_, [u8; 64]) = column(ctx, &stored, "original_id", MemberPayloadCodecV1::Text)?;
    let (_, len) = column(ctx, &stored, "original_bytes", MemberPayloadCodecV1::U64)?;
    let byte_len = u64::from_be_bytes(len);
    let original = original_ref(&id, byte_len)?;
    let (edge, raw): (_, [u8; RECORD_ROOT_BYTES]) =
        column(ctx, &stored, "envelope", MemberPayloadCodecV1::RecordRoot)?;
    let envelope = child(&edge, &raw)?;
    validate_tree(ctx, &envelope)?;
    let (_, number) = column(ctx, &envelope, "id", MemberPayloadCodecV1::U64)?;
    Ok(PendingActionReferenceV1 {
        position,
        action_id: u64::from_be_bytes(number),
        original,
    })
}

fn original_ref(text: &[u8], byte_len: u64) -> Result<OriginalArtifactRefV1, ValueTreeError> {
    if text.len() != 64
        || text
            .iter()
            .any(|b| !b.is_ascii_digit() && !(b'a'..=b'f').contains(b))
    {
        return Err(invalid());
    }
    let id = *blake3::Hash::from_hex(text)
        .map_err(|_| invalid())?
        .as_bytes();
    if id == [0; 32] || byte_len == 0 {
        return Err(invalid());
    }
    Ok(OriginalArtifactRefV1 { id, byte_len })
}
