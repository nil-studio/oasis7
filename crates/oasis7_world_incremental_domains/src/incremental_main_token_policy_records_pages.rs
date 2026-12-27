//! Qualified MainTokenPolicy reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "main_token_policy mark allowance",
    hash: "main_token_policy transfer content hash",
    page_limit: "main_token_policy marked pages",
    state_bound: "main_token_policy state source bound",
    state_digest: "main_token_policy state source digest",
    state_tracking: "main_token_policy state page tracking",
    value_admission: "main_token_policy value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: MainTokenPolicyFamilyPagesV1,
    qualification_ty: MainTokenPolicyFamilyQualificationV1,
    work_ty: MainTokenPolicyPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_payload_bytes: u64,
        pub max_pages: usize,
    },
    mark_fn: mark_main_token_policy_family_pages_v1,
    transfer_fn: transfer_main_token_policy_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_main_token_policy_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
