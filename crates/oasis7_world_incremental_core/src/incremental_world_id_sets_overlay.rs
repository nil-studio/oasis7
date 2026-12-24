use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_sparse_table::{
        SparseKeyV1, SparseOverlayMutationPlanV1, mutate_overlay_entry_v1, read_overlay_entry_v1,
    },
};
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, PreparedGuard};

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
    let validation = field.check_key(key);
    let decode = |root: &[u8; 32],
                  encoded: &WorldFieldKeyV1,
                  bytes: u64,
                  records: &mut InventoryValueReader<'_, '_, R, C>| {
        let _: [u8; 0] = records.fixed(root, encoded, bytes, MemberPayloadCodecV1::Unit)?;
        Ok(())
    };
    let found = match key {
        WorldIdSetKeyRefV1::Text(k) => {
            read_overlay_entry_v1(field, SparseKeyV1::checked(k, validation), context, decode)?
        }
        WorldIdSetKeyRefV1::Action(k) => {
            read_overlay_entry_v1(field, SparseKeyV1::checked(&k, validation), context, decode)?
        }
    };
    Ok(found.is_some())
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
    let validation = field.check_key(key);
    let plan =
        |root: Option<[u8; 32]>,
         encoded: &WorldFieldKeyV1,
         bytes: u64,
         records: &mut InventoryValueReader<'_, '_, R, &mut dyn FnMut() -> bool>| {
            if let Some(root) = root {
                let _: [u8; 0] =
                    records.fixed(&root, encoded, bytes, MemberPayloadCodecV1::Unit)?;
            }
            let current = root.is_some();
            if current != expected {
                return Err(ValueTreeError::Invalid("world ID set expected value").into());
            }
            if current == after {
                return Ok(SparseOverlayMutationPlanV1::NoOp);
            }
            Ok(SparseOverlayMutationPlanV1::Write(
                after.then_some(MemberPayloadRefV1::Unit),
            ))
        };
    match key {
        WorldIdSetKeyRefV1::Text(k) => mutate_overlay_entry_v1(
            field,
            SparseKeyV1::checked(k, validation),
            context,
            write,
            guard,
            live,
            plan,
        ),
        WorldIdSetKeyRefV1::Action(k) => mutate_overlay_entry_v1(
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
