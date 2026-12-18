//! Qualified Governance reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "governance mark allowance",
    hash: "governance transfer content hash",
    page_limit: "governance marked pages",
    state_bound: "governance state source bound",
    state_digest: "governance state source digest",
    state_tracking: "governance state page tracking",
    value_admission: "governance value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: GovernanceFamilyPagesV1,
    qualification_ty: GovernanceFamilyQualificationV1,
    work_ty: GovernancePagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_governance_family_pages_v1,
    transfer_fn: transfer_governance_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_governance_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
