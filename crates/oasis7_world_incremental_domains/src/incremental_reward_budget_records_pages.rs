//! Qualified reward-records reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "reward records mark allowance",
    hash: "reward records transfer content hash",
    page_limit: "reward records marked pages",
    state_bound: "reward records state source bound",
    state_digest: "reward records state source digest",
    state_tracking: "reward records state page tracking",
    value_admission: "reward records value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: RewardFamilyPagesV1,
    qualification_ty: RewardFamilyQualificationV1,
    work_ty: RewardPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub inner_scan: &'a mut StateScanBudget,
        pub cells: &'a mut u64,
        pub max_pages: usize,
        pub max_payload_bytes: u64,
    },
    mark_fn: mark_reward_family_pages_v1,
    transfer_fn: transfer_reward_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_reward_family_v1(
        roots, ctx, work.outer_scan, work.inner_scan, work.cells, work.max_payload_bytes,
    ),
}
