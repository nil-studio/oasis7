//! Qualified fixed-economy reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "fixed economy mark allowance",
    hash: "fixed economy transfer content hash",
    page_limit: "fixed economy marked pages",
    state_bound: "fixed economy state source bound",
    state_digest: "fixed economy state source digest",
    state_tracking: "fixed economy state page tracking",
    value_admission: "fixed economy value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: FixedEconomyFamilyPagesV1,
    qualification_ty: FixedEconomyFamilyQualificationV1,
    work_ty: FixedEconomyPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_pages: usize,
    },
    mark_fn: mark_fixed_economy_family_pages_v1,
    transfer_fn: transfer_fixed_economy_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_fixed_economy_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells,
    ),
}
