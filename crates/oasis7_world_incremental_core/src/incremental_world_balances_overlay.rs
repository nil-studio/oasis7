//! Original contents in one transaction; no transfer/mint authorization.
use super::*;
use crate::{
    incremental_expected_bytes::Compare,
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, mutate_overlay_entry_v1, read_overlay_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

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
    read_overlay_entry_v1(
        field,
        SparseKeyV1::valid(key),
        context,
        |root, encoded, bytes, records| {
            let payload = max_identity_bytes
                .checked_add(32)
                .ok_or(ValueTreeError::ResourceLimited("balance identity limit"))?;
            read_identity_amounts(
                root,
                encoded,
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
    let validation = if [expected, after]
        .into_iter()
        .flatten()
        .any(|v| v.field() != field)
    {
        Err(ValueTreeError::Invalid("world balance value type"))
    } else {
        Ok(())
    };
    mutate_overlay_entry_v1(
        field,
        SparseKeyV1::checked(key, validation),
        context,
        write,
        guard,
        live,
        |root, encoded, bytes, records| {
            let mut compare = Compare::new(
                expected
                    .as_ref()
                    .map_or(&[][..], |v| v.identity().as_bytes()),
            );
            let current = root
                .map(|root| {
                    let payload = max_current_identity_bytes
                        .checked_add(32)
                        .ok_or(ValueTreeError::ResourceLimited("balance identity limit"))?;
                    read_identity_amounts(
                        &root,
                        encoded,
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
                        &mut compare,
                        records.cancelled,
                    )
                    .map(|(id, amounts)| summary(field, id, amounts))
                })
                .transpose()?;
            if current != expected.map(WorldBalanceRefV1::summary) || !compare.is_equal() {
                return Err(ValueTreeError::Invalid("world balance expected value").into());
            }
            if expected == after {
                return Ok(SparseOverlayMutationPlanV1::NoOp);
            }
            let payload = after
                .as_ref()
                .map(|after| MemberPayloadRefV1::IdentityU64Triple {
                    identity: after.identity(),
                    amounts: after.amounts(),
                });
            Ok(SparseOverlayMutationPlanV1::Write(payload))
        },
    )
}
