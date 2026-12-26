use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, mutate_overlay_entry_v1, read_overlay_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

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
    let validation = field.check_key(key);
    let signed = field.signed();
    let wide = field.wide_unsigned();
    let decode = |root: &[u8; 32],
                  encoded: &WorldFieldKeyV1,
                  bytes: u64,
                  records: &mut InventoryValueReader<'_, '_, R, C>| {
        if signed {
            records
                .quantity(root, encoded, bytes)
                .map(WorldNumberV1::Signed)
        } else if wide {
            records
                .unsigned_u128(root, encoded, bytes)
                .map(WorldNumberV1::Unsigned128)
        } else {
            records
                .unsigned(root, encoded, bytes)
                .map(WorldNumberV1::Unsigned)
        }
    };
    match key {
        WorldNumberMapKeyRefV1::Text(k) => {
            read_overlay_entry_v1(field, SparseKeyV1::checked(k, validation), context, decode)
        }
        WorldNumberMapKeyRefV1::Action(k) => {
            read_overlay_entry_v1(field, SparseKeyV1::checked(&k, validation), context, decode)
        }
    }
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
    let validation = [expected, after]
        .into_iter()
        .flatten()
        .try_for_each(|value| field.check_value(value))
        .and_then(|()| field.check_key(key));
    let signed = field.signed();
    let wide = field.wide_unsigned();
    let plan =
        |root: Option<[u8; 32]>,
         encoded: &WorldFieldKeyV1,
         bytes: u64,
         records: &mut InventoryValueReader<'_, '_, R, &mut dyn FnMut() -> bool>| {
            let current = root
                .map(|root| {
                    if signed {
                        records
                            .quantity(&root, encoded, bytes)
                            .map(WorldNumberV1::Signed)
                    } else if wide {
                        records
                            .unsigned_u128(&root, encoded, bytes)
                            .map(WorldNumberV1::Unsigned128)
                    } else {
                        records
                            .unsigned(&root, encoded, bytes)
                            .map(WorldNumberV1::Unsigned)
                    }
                })
                .transpose()?;
            if current != expected {
                return Err(ValueTreeError::Invalid("world number map expected value").into());
            }
            if current == after {
                return Ok(SparseOverlayMutationPlanV1::NoOp);
            }
            let payload = after.map(|after| match after {
                WorldNumberV1::Unsigned(v) => MemberPayloadRefV1::U64(v),
                WorldNumberV1::Unsigned128(v) => MemberPayloadRefV1::U128(v),
                WorldNumberV1::Signed(v) => MemberPayloadRefV1::I64(v),
            });
            Ok(SparseOverlayMutationPlanV1::Write(payload))
        };
    match key {
        WorldNumberMapKeyRefV1::Text(k) => mutate_overlay_entry_v1(
            field,
            SparseKeyV1::checked(k, validation),
            context,
            write,
            guard,
            live,
            plan,
        ),
        WorldNumberMapKeyRefV1::Action(k) => mutate_overlay_entry_v1(
            field,
            SparseKeyV1::checked(&k, validation),
            context,
            write,
            guard,
            live,
            plan,
        ),
    }
}
