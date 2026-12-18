//! Constant-workspace qualification of the two closed fixed-column record trees.
use crate::incremental_fixed_column_records_closure::define_fixed_column_records_closure_v1;

define_fixed_column_records_closure_v1! {
    family: (AgentAuthorityRecordQualificationV1, AgentAuthorityRecordKindV1, AgentAuthorityCellV1, qualify_agent_authority_body_v1, 28, 8192, true),
    labels: ("agent_authority record closure", "agent_authority closure cells", "agent_authority closure scan"),
    |cell, kind| cell.accepts(kind),
}
