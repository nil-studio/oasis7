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
pub struct OrganizationEmptyRootCreateV1<'a> {
    pub owner: OrganizationRootKeyV1<'a>,
    pub source: super::super::WorldRuleOrganizationScalarsRefV1<'a>,
    pub parent: &'a oasis7_proto::memory_budget::ReservedValue<OrganizationFamilyQualificationV1>,
    pub max_pending_node_bytes: usize,
}
/// Guard, exact qualified parent and empty borrowed source precede all writes.
/// This creates a new tree from the empty sentinel; legacy flat descendants
/// can never be adopted. Only the outer original key is written to the Tx.
pub fn create_qualified_organization_empty_v1<
    M: MerkleNodeReader,
    R: ValueNodeReader,
    E: FnMut() -> Option<ValueTreeError>,
    C: FnMut() -> bool,
    W: StatePageWriter,
    CW: FnMut() -> bool,
>(
    change: OrganizationEmptyRootCreateV1<'_>,
    context: &mut WorldFieldOverlayContextV1<'_, '_, '_, M, R, E, C>,
    write: &mut MemberRecordWriteContext<'_, W, CW>,
    guard: &PreparedGuard,
    live: &ExecutionFence,
    cells: &mut u64,
) -> Result<
    oasis7_proto::memory_budget::ReservedValue<OrganizationRecordQualificationV1>,
    WorldFieldOverlayErrorV1,
> {
    world_rule_create_empty_root_v1! {
        change: change,
        context: context,
        write: write,
        guard: guard,
        live: live,
        cells: cells,
        source_valid: matches!(
            (change.owner, change.source),
            (
                OrganizationRootKeyV1::Case(_),
                super::super::WorldRuleOrganizationScalarsRefV1::Case(_)
            ) | (
                OrganizationRootKeyV1::Estate(_),
                super::super::WorldRuleOrganizationScalarsRefV1::Estate(_)
            )
        ) && change.source.empty(),
        fresh_error: "fresh organization creation attempted an old-node read",
        capacity: 17,
        labels: {
            source: "organization qualified empty source",
            pool: "organization create pool/class",
            rules: "organization create requires rules",
            absent: "organization create requires absent outer record",
            empty_tree: "organization empty tree",
            create_tree: "organization create tree",
            outer_identity: "organization create outer identity",
            owner_digest: "organization owner digest",
        },
        collect: |mutations, combined| {
            prepare_organization_relative_body_v1(
                change.source,
                &mut combined,
                cells,
                &mut |row| {
                    if mutations.len() == 17 {
                        return Err(ValueTreeError::Invalid(
                            "organization empty body cardinality",
                        ));
                    }
                    mutations.push(StateWriteV1 {
                        key: row.mutation.key.clone(),
                        before: None,
                        after: row.mutation.after,
                    });
                    Ok(())
                },
            )
        },
        write_ref: |delta, combined| {
            write_organization_root_reference_v1(change.owner, &delta.after, &mut combined)
        },
    }
}
