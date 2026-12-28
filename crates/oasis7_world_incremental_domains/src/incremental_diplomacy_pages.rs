//! Qualified Diplomacy reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "diplomacy mark allowance",
    hash: "diplomacy transfer content hash",
    page_limit: "diplomacy marked pages",
    state_bound: "diplomacy state source bound",
    state_digest: "diplomacy state source digest",
    state_tracking: "diplomacy state page tracking",
    value_admission: "diplomacy value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: DiplomacyFamilyPagesV1,
    qualification_ty: DiplomacyFamilyQualificationV1,
    work_ty: DiplomacyPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_diplomacy_family_pages_v1,
    transfer_fn: transfer_diplomacy_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_diplomacy_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
