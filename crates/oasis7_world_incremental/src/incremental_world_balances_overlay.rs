//! Original contents in one transaction; no transfer/mint authorization.
use super::*;
use crate::{
    incremental_expected_bytes::Compare,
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
    field: WorldBalanceFieldV1,
    key: &str,
    transaction: &mut ExecutionTransaction<'_, M>,
    records: &mut InventoryValueReader<'_, '_, R, C>,
    error: &mut E,
    max_identity_bytes: u64,
    output: &mut impl Write,
) -> Result<(WorldFieldKeyV1, Option<WorldBalanceReadV1>), WorldFieldOverlayErrorV1> {
    let (key, bytes, root) = lookup_metadata_backed_entry(
        field.descriptor()?,
        "world balance missing metadata",
        key,
        transaction,
        records,
        error,
    )?;
    let balance = root
        .map(|root| {
            let payload = max_identity_bytes
                .checked_add(32)
                .ok_or(ValueTreeError::ResourceLimited("balance identity limit"))?;
            read_identity_amounts(
                &root,
                &key,
                records.values,
                MemberReadProfileV1 {
                    codec: MemberPayloadCodecV1::IdentityU64Triple,
                    semantic_bytes: bytes,
                    limits: MemberRecordLimitsV1 {
                        semantic_bytes: records.semantic_bytes,
                        payload_bytes: payload,
                        record_bytes: records.record_bytes,
                    },
                },
                output,
                records.cancelled,
            )
            .map(|(id, amounts)| summary(field, id, amounts))
        })
        .transpose()?;
    Ok((key, balance))
}
/// Retained identity output is caller-admitted and provisional until success.
pub fn read_world_balance_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
>(
    field: WorldBalanceFieldV1,
    key: &str,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    max_identity_bytes: u64,
    output: &mut impl Write,
) -> Result<Option<WorldBalanceReadV1>, WorldFieldOverlayErrorV1> {
    read_ordinary_overlay(
        context,
        "world balance overlay pool/class",
        |tx, rec, err| {
            resolve(field, key, tx, rec, err, max_identity_bytes, output).map(|(_, b)| b)
        },
    )
}
#[derive(Debug, Clone, Copy)]
pub struct WorldBalanceChangeV1<'a> {
    pub field: WorldBalanceFieldV1,
    pub key: &'a str,
    pub expected: Option<WorldBalanceRefV1<'a>>,
    pub after: Option<WorldBalanceRefV1<'a>>,
    pub max_current_identity_bytes: u64,
}
/// Store only the original owner's final named contents/tombstone. The caller
/// admits borrowed requests and supplies all required policy/authority checks.
pub fn change_world_balance_overlay_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: ValueNodeWriter,
    CW: FnMut() -> bool,
>(
    change: WorldBalanceChangeV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
) -> Result<bool, WorldFieldOverlayErrorV1> {
    let WorldBalanceChangeV1 {
        field,
        key,
        expected,
        after,
        max_current_identity_bytes,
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
            "world balance overlay pool/class",
        )?;
        if [expected, after]
            .into_iter()
            .flatten()
            .any(|v| v.field() != field)
        {
            return Err(ValueTreeError::Invalid("world balance value type").into());
        }
        let mut compare = Compare::new(
            expected
                .as_ref()
                .map_or(&[][..], |v| v.identity().as_bytes()),
        );
        let (encoded, current) = resolve_with_write_cancel!(context, cancelled, write, |records| {
            resolve(
                field,
                key,
                transaction,
                &mut records,
                error,
                max_current_identity_bytes,
                &mut compare,
            )?
        });
        if current != expected.map(WorldBalanceRefV1::summary) || !compare.is_equal() {
            return Err(ValueTreeError::Invalid("world balance expected value").into());
        }
        if expected == after {
            poll_combined_cancel(cancelled, &mut write.cancelled)?;
            return Ok(false);
        }
        let entry = after
            .map(|after| {
                Ok::<_, ValueTreeError>((
                    field.descriptor()?,
                    MemberPayloadRefV1::IdentityU64Triple {
                        identity: after.identity(),
                        amounts: after.amounts(),
                    },
                ))
            })
            .transpose()?;
        finish_single_overlay_write(
            transaction,
            StateNamespaceV1::Business,
            key,
            entry,
            (&encoded, "world balance writer key"),
            cancelled,
            write,
        )
    })
}
