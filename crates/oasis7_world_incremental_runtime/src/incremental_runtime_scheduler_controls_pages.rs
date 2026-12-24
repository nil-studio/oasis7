//! Qualified RuntimeSchedulerControls reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "runtime_scheduler_controls mark allowance",
    hash: "runtime_scheduler_controls transfer content hash",
    page_limit: "runtime_scheduler_controls marked pages",
    state_bound: "runtime_scheduler_controls state source bound",
    state_digest: "runtime_scheduler_controls state source digest",
    state_tracking: "runtime_scheduler_controls state page tracking",
    value_admission: "runtime_scheduler_controls value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: RuntimeSchedulerControlsFamilyPagesV1,
    qualification_ty: RuntimeSchedulerControlsQualificationV1,
    work_ty: RuntimeSchedulerControlsPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_cursor_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_runtime_scheduler_controls_family_pages_v1,
    transfer_fn: transfer_runtime_scheduler_controls_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_runtime_scheduler_controls_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_cursor_bytes,
    ),
}
