//! Qualified governance-control reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "runtime_controls mark allowance",
    hash: "runtime_controls transfer content hash",
    page_limit: "runtime_controls marked pages",
    state_bound: "runtime_controls state source bound",
    state_digest: "runtime_controls state source digest",
    state_tracking: "runtime_controls state page tracking",
    value_admission: "runtime_controls value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: RuntimeControlsPagesV1,
    qualification_ty: RuntimeControlsQualificationV1,
    work_ty: RuntimeControlsPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub max_text_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_runtime_controls_pages_v1,
    transfer_fn: transfer_runtime_controls_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_runtime_controls_v1(
        roots, ctx, work.outer_scan, work.max_text_bytes,
    ),
}
