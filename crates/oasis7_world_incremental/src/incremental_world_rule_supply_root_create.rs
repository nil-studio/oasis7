//! Qualified-parent creation into a fresh isolated relative record tree.
use super::*;
use crate::{
    incremental_field_overlay::{WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1, lookup},
    incremental_inventory_value_read::InventoryValueReader,
    incremental_world_rule_root_support::world_rule_create_empty_root_v1,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionFence, PreparedGuard},
    incremental_state::{StateDeltaV1, StatePageWriter, StateWriteV1},
};
pub struct SupplyEmptyRootCreateV1<'a> {
    pub owner: SupplyRootKeyV1<'a>,
    pub source: SupplyRootSourceV1<'a>,
    pub parent: &'a oasis7_proto::memory_budget::ReservedValue<SupplyFamilyQualificationV1>,
    pub max_pending_node_bytes: usize,
}
/// Guard, exact qualified parent and empty borrowed source precede all writes.
/// This creates a new tree from the empty sentinel; legacy flat descendants
/// can never be adopted. Only the outer original key is written to the Tx.
pub fn create_qualified_supply_empty_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    CW: FnMut() -> bool,
>(
    change: SupplyEmptyRootCreateV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    cells: &mut u64,
) -> Result<
    oasis7_proto::memory_budget::ReservedValue<SupplyRecordQualificationV1>,
    WorldFieldOverlayErrorV1,
> {
    world_rule_create_empty_root_v1! {
        change: change,
        context: context,
        write: write,
        guard: guard,
        live: live,
        cells: cells,
        source_valid: change.source.matches(change.owner) && change.source.empty(),
        fresh_error: "fresh supply creation attempted an old-node read",
        capacity: 29,
        labels: {
            source: "supply qualified empty source",
            pool: "supply create pool/class",
            rules: "supply create requires rules",
            absent: "supply create requires absent outer record",
            empty_tree: "supply empty tree",
            create_tree: "supply create tree",
            outer_identity: "supply create outer identity",
            owner_digest: "supply owner digest",
        },
        collect: |mutations, combined| {
            profile::visit(change.source, &mut |record, path, payload| {
                *cells = cells
                    .checked_sub(1)
                    .ok_or(ValueTreeError::ResourceLimited("supply create cells"))?;
                if mutations.len() == 29 {
                    return Err(MemberRecordError::Invalid(
                        "supply fixed profile cardinality",
                    ));
                }
                let row = record.write_path(path, payload, &mut combined)?;
                mutations.push(StateWriteV1 {
                    key: row.field_key.as_bytes().to_vec(),
                    before: None,
                    after: Some(row.value_root),
                });
                Ok(())
            })
        },
        write_ref: |delta, combined| {
            write_supply_root_reference_v1(change.owner, &delta.after, &mut combined)
        },
    }
}
