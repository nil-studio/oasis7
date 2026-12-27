//! Qualified FactoryAuthority reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "factory_authority mark allowance",
    hash: "factory_authority transfer content hash",
    page_limit: "factory_authority marked pages",
    state_bound: "factory_authority state source bound",
    state_digest: "factory_authority state source digest",
    state_tracking: "factory_authority state page tracking",
    value_admission: "factory_authority value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: FactoryAuthorityFamilyPagesV1,
    qualification_ty: FactoryAuthorityFamilyQualificationV1,
    work_ty: FactoryAuthorityPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_factory_authority_family_pages_v1,
    transfer_fn: transfer_factory_authority_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_factory_authority_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
