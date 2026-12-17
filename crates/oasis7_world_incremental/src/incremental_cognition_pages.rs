//! Qualified Cognition current-state reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "cognition current mark allowance",
    hash: "cognition current transfer content hash",
    page_limit: "cognition current marked pages",
    state_bound: "cognition current state source bound",
    state_digest: "cognition current state source digest",
    state_tracking: "cognition current state page tracking",
    value_admission: "cognition current value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: CognitionCurrentPagesV1,
    qualification_ty: CognitionCurrentStateQualificationV1,
    work_ty: CognitionCurrentPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub json: &'a mut JsonReadWorkV1,
        pub cells: &'a mut u64,
        pub max_pages: usize,
    },
    mark_fn: mark_cognition_current_pages_v1,
    transfer_fn: transfer_cognition_current_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_cognition_current_state_v1(
        roots, ctx, work.outer_scan, work.json, work.cells,
    ),
}
