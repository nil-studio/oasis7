//! Qualified Organization reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "organization mark allowance",
    hash: "organization transfer content hash",
    page_limit: "organization marked pages",
    state_bound: "organization state source bound",
    state_digest: "organization state source digest",
    state_tracking: "organization state page tracking",
    value_admission: "organization value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: OrganizationFamilyPagesV1,
    qualification_ty: OrganizationFamilyQualificationV1,
    work_ty: OrganizationPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_organization_family_pages_v1,
    transfer_fn: transfer_organization_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_organization_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
