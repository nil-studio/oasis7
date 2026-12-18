//! Qualified Supply reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "supply mark allowance",
    hash: "supply transfer content hash",
    page_limit: "supply marked pages",
    state_bound: "supply state source bound",
    state_digest: "supply state source digest",
    state_tracking: "supply state page tracking",
    value_admission: "supply value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: SupplyFamilyPagesV1,
    qualification_ty: SupplyFamilyQualificationV1,
    work_ty: SupplyPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_supply_family_pages_v1,
    transfer_fn: transfer_supply_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_supply_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
