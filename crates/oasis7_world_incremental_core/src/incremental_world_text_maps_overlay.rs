//! Transactional text contents; identity and account policy stay with the owner.
use super::*;
use crate::incremental_expected_bytes::Compare;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, mutate_overlay_entry_v1, read_overlay_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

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
    read_overlay_entry_v1(
        field,
        SparseKeyV1::valid(key),
        context,
        |root, key, bytes, records| {
            read_text_value(
                root,
                key,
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
        },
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
    mutate_overlay_entry_v1(
        field,
        SparseKeyV1::valid(key),
        context,
        write,
        guard,
        live,
        |root, key, bytes, records| {
            let mut compare = Compare::new(expected.unwrap_or("").as_bytes());
            let current = root
                .map(|root| {
                    read_text_value(
                        &root,
                        key,
                        records.values,
                        MemberReadProfileV1 {
                            codec: MemberPayloadCodecV1::Text,
                            semantic_bytes: bytes,
                            limits: MemberRecordLimitsV1 {
                                semantic_bytes: records.semantic_bytes,
                                payload_bytes: max_current_payload_bytes,
                                record_bytes: records.record_bytes,
                            },
                        },
                        &mut compare,
                        "world text map UTF-8",
                        records.cancelled,
                    )
                })
                .transpose()?;
            if current.is_some() != expected.is_some() || !compare.is_equal() {
                return Err(ValueTreeError::Invalid("world text map expected value").into());
            }
            if expected == after {
                return Ok(SparseOverlayMutationPlanV1::NoOp);
            }
            Ok(SparseOverlayMutationPlanV1::Write(
                after.map(MemberPayloadRefV1::Text),
            ))
        },
    )
}
