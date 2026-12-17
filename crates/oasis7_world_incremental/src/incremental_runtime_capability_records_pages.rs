//! Qualified RuntimeCapability reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "runtime_capability mark allowance",
    hash: "runtime_capability transfer content hash",
    page_limit: "runtime_capability marked pages",
    state_bound: "runtime_capability state source bound",
    state_digest: "runtime_capability state source digest",
    state_tracking: "runtime_capability state page tracking",
    value_admission: "runtime_capability value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: RuntimeCapabilityFamilyPagesV1,
    qualification_ty: RuntimeCapabilityFamilyQualificationV1,
    work_ty: RuntimeCapabilityPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_runtime_capability_family_pages_v1,
    transfer_fn: transfer_runtime_capability_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_runtime_capability_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
