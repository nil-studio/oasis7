//! Exact-root reads. A parsed outer edge alone is not a closure proof.
use super::*;
use crate::incremental_record_read_and_group_overlay::define_world_field_record_read_v1;

define_world_field_record_read_v1! {
    domain: "governance",
    lt: 'a,
    value_ty: GovernanceValueV1,
    kind_ty: GovernanceRecordKindV1,
    key_ty: GovernanceRecordKeyV1,
    cell_ty: (GovernanceCellV1<'a>, GovernanceCellV1<'_>),
    record_cell: GovernanceCellV1::Record,
    qual_ty: GovernanceRecordQualificationV1,
    request_ty: GovernanceCellRequestV1,
    inspect_fn: inspect_governance_record_root_v1,
    read_fn: read_qualified_governance_cell_v1,
    cell_key_macro: with_governance_cell_key,
    cell_profile: |cell| (cell.codec(), cell.nullable(), cell.integer_max()),
}
