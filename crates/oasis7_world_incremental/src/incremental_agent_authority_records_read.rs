//! Exact-root reads. A parsed outer edge alone is not a closure proof.
use super::*;
use crate::incremental_record_read_and_group_overlay::define_world_field_record_read_v1;

define_world_field_record_read_v1! {
    domain: "agent_authority",
    lt: 'a,
    value_ty: AgentAuthorityValueV1,
    kind_ty: AgentAuthorityRecordKindV1,
    key_ty: AgentAuthorityRecordKeyV1,
    cell_ty: (AgentAuthorityCellV1, AgentAuthorityCellV1),
    record_cell: AgentAuthorityCellV1::Record,
    qual_ty: AgentAuthorityRecordQualificationV1,
    request_ty: AgentAuthorityCellRequestV1,
    inspect_fn: inspect_agent_authority_record_root_v1,
    read_fn: read_qualified_agent_authority_cell_v1,
    cell_key_macro: with_agent_authority_cell_key,
    cell_profile: |cell| (cell.profile().0, cell.profile().1, cell.integer_max()),
}
