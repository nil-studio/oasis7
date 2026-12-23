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
    field: WorldNumberMapFieldV1,
    key: WorldNumberMapKeyRefV1<'_>,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
) -> Result<(WorldFieldKeyV1, Option<WorldNumberV1>), WorldFieldOverlayErrorV1> {
    field.check_key(key)?;
    let signed = field.signed();
    let field = field.descriptor()?;
    check_metadata_present(
        field,
        "world number map missing metadata",
        transaction,
        records,
        error,
    )?;
    let (key, bytes) = match key {
        WorldNumberMapKeyRefV1::Text(key) => {
            records.key(field, WorldFieldRecordKindV1::Entry, key)?
        }
        WorldNumberMapKeyRefV1::Action(key) => {
            records.key(field, WorldFieldRecordKindV1::Entry, &key)?
        }
    };
    let root = lookup(transaction, &key, records, error)?;
    let value = root
        .map(|root| {
            if signed {
                records
                    .quantity(&root, &key, bytes)
                    .map(WorldNumberV1::Signed)
            } else {
                records
                    .unsigned(&root, &key, bytes)
                    .map(WorldNumberV1::Unsigned)
            }
        })
        .transpose()?;
    Ok((key, value))
}
pub fn read_world_number_map_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldNumberMapFieldV1,
    key: WorldNumberMapKeyRefV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
) -> Result<Option<WorldNumberV1>, WorldFieldOverlayErrorV1> {
    read_ordinary_overlay(
        context,
        "world number map overlay pool/class",
        |tx, rec, err| resolve(field, key, tx, rec, err).map(|(_, member)| member),
    )
}
#[derive(Debug, Clone, Copy)]
pub struct WorldNumberMapChangeV1<'a> {
    pub field: WorldNumberMapFieldV1,
    pub key: WorldNumberMapKeyRefV1<'a>,
    pub expected: Option<WorldNumberV1>,
    pub after: Option<WorldNumberV1>,
}
/// Saves the owning reducer's final value; no settlement or ID authorization.
pub fn change_world_number_map_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: WorldNumberMapChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let WorldNumberMapChangeV1 {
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
            "world number map overlay pool/class",
        )?;
        for value in [expected, after].into_iter().flatten() {
            field.check_value(value)?;
        }
        let (encoded, current) = resolve_with_write_cancel!(context, cancelled, write, |records| {
            resolve(field, key, transaction, &mut records, error)?
        });
        if current != expected {
            return Err(ValueTreeError::Invalid("world number map expected value").into());
        }
        if current == after {
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(false);
        }
        let entry = after
            .map(|after| {
                let payload = match after {
                    WorldNumberV1::Unsigned(v) => MemberPayloadRefV1::U64(v),
                    WorldNumberV1::Signed(v) => MemberPayloadRefV1::I64(v),
                };
                Ok::<_, ValueTreeError>((field.descriptor()?, payload))
            })
            .transpose()?;
        let ns = field.namespace();
        let spec = (&encoded, "world number map writer key");
        match key {
            WorldNumberMapKeyRefV1::Text(k) => {
                finish_single_overlay_write(transaction, ns, k, entry, spec, cancelled, write)
            }
            WorldNumberMapKeyRefV1::Action(k) => {
                finish_single_overlay_write(transaction, ns, &k, entry, spec, cancelled, write)
            }
        }
    })
}
