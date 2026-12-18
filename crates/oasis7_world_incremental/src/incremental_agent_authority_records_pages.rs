//! Qualified AgentAuthority reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "agent_authority mark allowance",
    hash: "agent_authority transfer content hash",
    page_limit: "agent_authority marked pages",
    state_bound: "agent_authority state source bound",
    state_digest: "agent_authority state source digest",
    state_tracking: "agent_authority state page tracking",
    value_admission: "agent_authority value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: AgentAuthorityFamilyPagesV1,
    qualification_ty: AgentAuthorityFamilyQualificationV1,
    work_ty: AgentAuthorityPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_agent_authority_family_pages_v1,
    transfer_fn: transfer_agent_authority_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_agent_authority_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
