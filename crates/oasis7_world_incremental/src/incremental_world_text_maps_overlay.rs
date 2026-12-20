//! Transactional text contents; identity and account policy stay with the owner.
use super::*;
use crate::incremental_expected_bytes::Compare;
use crate::{
    incremental_field_overlay::{
        WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, finish_single_overlay_write,
        lookup_metadata_backed_entry, poll_combined_cancel, read_ordinary_overlay,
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
    field: WorldTextMapFieldV1,
    key: &str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
    max_payload_bytes: u64,
    output: &mut impl Write,
) -> Result<(WorldFieldKeyV1, Option<u64>), WorldFieldOverlayErrorV1> {
    let (key, bytes, value) = lookup_metadata_backed_entry(
        field.descriptor()?,
        "world text map missing metadata",
        key,
        transaction,
        records,
        error,
    )?;
    let length = value
        .map(|root| {
            read_text_value(
                &root,
                &key,
                records.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::Text,
                    semantic_bytes: bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: records.semantic_bytes,
                        payload_bytes: max_payload_bytes,
                        record_bytes: records.record_bytes,
                    },
                },
                output,
                "world text map UTF-8",
                records.cancelled,
            )
        })
        .transpose()?;
    Ok((key, length))
}
/// Output remains provisional until the whole call succeeds. Retained bytes
/// and the request key require caller admission, including on an absent read.
pub fn read_world_text_map_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldTextMapFieldV1,
    key: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    max_payload_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<u64>, WorldFieldOverlayErrorV1> {
    read_ordinary_overlay(
        context,
        "world text map overlay pool/class",
        |tx, rec, err| resolve(field, key, tx, rec, err, max_payload_bytes, output).map(|(_, l)| l),
    )
}
#[derive(Debug, Clone, Copy)]
pub struct WorldTextMapChangeV1<'a> {
    pub field: WorldTextMapFieldV1,
    pub key: &'a str,
    pub expected: Option<&'a str>,
    pub after: Option<&'a str>,
    pub max_current_payload_bytes: u64,
}
/// Borrow expected/after without allocating the existing value. Caller admits
/// all request strings; the setter grants no owner identity or account rights.
pub fn change_world_text_map_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: WorldTextMapChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let WorldTextMapChangeV1 {
        field,
        key,
        expected,
        after,
        max_current_payload_bytes,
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
            "world text map overlay pool/class",
        )?;
        let mut compare = Compare::new(expected.unwrap_or("").as_bytes());
        let (encoded, current) = resolve_with_write_cancel!(context, cancelled, write, |records| {
            resolve(
                field,
                key,
                transaction,
                &mut records,
                error,
                max_current_payload_bytes,
                &mut compare,
            )?
        });
        if current.is_some() != expected.is_some() || !compare.is_equal() {
            return Err(ValueTreeError::Invalid("world text map expected value").into());
        }
        if expected == after {
            // Comparing two long borrowed strings can outlast the read's last
            // cancellation check. A no-op must not leave prior work sealable.
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(false);
        }
        let entry = after
            .map(|after| {
                Ok::<_, ValueTreeError>((field.descriptor()?, MemberPayloadRefV1::Text(after)))
            })
            .transpose()?;
        finish_single_overlay_write(
            transaction,
            field.namespace(),
            key,
            entry,
            (&encoded, "world text map writer key"),
            cancelled,
            write,
        )
    })
}
