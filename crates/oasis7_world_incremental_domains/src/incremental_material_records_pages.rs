//! Qualified Material reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "material mark allowance",
    hash: "material transfer content hash",
    page_limit: "material marked pages",
    state_bound: "material state source bound",
    state_digest: "material state source digest",
    state_tracking: "material state page tracking",
    value_admission: "material value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: MaterialFamilyPagesV1,
    qualification_ty: MaterialFamilyQualificationV1,
    work_ty: MaterialPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_material_family_pages_v1,
    transfer_fn: transfer_material_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_material_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
