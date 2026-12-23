use super::*;
use crate::{
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, check_metadata_present,
        finish_single_overlay_write, lookup, poll_combined_cancel, read_ordinary_overlay,
        resolve_with_write_cancel, validate_ordinary_write_overlay,
    },
    incremental_inventory_value_read::InventoryValueReader,
};
use oasis7_formal_protocol::incremental_execution::{
    ExecutionFence, ExecutionTransaction, PreparedGuard,
};
fn resolve<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldIdSetFieldV1,
    key: WorldIdSetKeyRefV1<'_>,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
) -> Result<(WorldFieldKeyV1, bool), WorldFieldOverlayErrorV1> {
    field.check_key(key)?;
    let field = field.descriptor()?;
    check_metadata_present(
        field,
        "world ID set missing metadata",
        transaction,
        records,
        error,
    )?;
    let (key, bytes) = match key {
        WorldIdSetKeyRefV1::Text(key) => records.key(field, WorldFieldRecordKindV1::Entry, key)?,
        WorldIdSetKeyRefV1::Action(key) => {
            records.key(field, WorldFieldRecordKindV1::Entry, &key)?
        }
    };
    let root = lookup(transaction, &key, records, error)?;
    if let Some(root) = root {
        let _: [u8; 0] = records.fixed(&root, &key, bytes, MemberPayloadCodecV1::Unit)?;
    }
    Ok((key, root.is_some()))
}
pub fn world_id_set_contains_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldIdSetFieldV1,
    key: WorldIdSetKeyRefV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    read_ordinary_overlay(
        context,
        "world ID set overlay pool/class",
        |tx, rec, err| resolve(field, key, tx, rec, err).map(|(_, member)| member),
    )
}
#[derive(Debug, Clone, Copy)]
pub struct WorldIdSetChangeV1<'a> {
    pub field: WorldIdSetFieldV1,
    pub key: WorldIdSetKeyRefV1<'a>,
    pub expected: bool,
    pub after: bool,
}
/// Saves the owning reducer's final membership; no settlement authorization.
pub fn change_world_id_set_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: WorldIdSetChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let WorldIdSetChangeV1 {
        field,
        key,
        expected,
        after,
    } = change;
    let cancelled = &mut context.cancelled;
    let error = &mut context.take_state_error;
    context.transaction.contribute(|transaction| {
        validate_ordinary_write_overlay(
            transaction,
            &context.values,
            write.memory,
            guard,
            live,
            "world ID set overlay pool/class",
        )?;
        let (encoded, current) = resolve_with_write_cancel!(context, cancelled, write, |records| {
            resolve(field, key, transaction, &mut records, error)?
        });
        if current != expected {
            return Err(ValueTreeError::Invalid("world ID set expected value").into());
        }
        if current == after {
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(false);
        }
        let entry = after
            .then(|| Ok::<_, ValueTreeError>((field.descriptor()?, MemberPayloadRefV1::Unit)))
            .transpose()?;
        let spec = (&encoded, "world ID set writer key");
        match key {
            WorldIdSetKeyRefV1::Text(k) => finish_single_overlay_write(
                transaction,
                StateNamespaceV1::Authorization,
                k,
                entry,
                spec,
                cancelled,
                write,
            ),
            WorldIdSetKeyRefV1::Action(k) => finish_single_overlay_write(
                transaction,
                StateNamespaceV1::Authorization,
                &k,
                entry,
                spec,
                cancelled,
                write,
            ),
        }
    })
}
