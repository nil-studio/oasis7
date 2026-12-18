//! Qualified effect reachability; not the complete World live set.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_qualified_family_pages_v1};
use oasis7_formal_protocol::incremental_state::StateScanBudget;

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "runtime_effect mark allowance",
    hash: "runtime_effect transfer content hash",
    page_limit: "runtime_effect marked pages",
    state_bound: "runtime_effect state source bound",
    state_digest: "runtime_effect state source digest",
    state_tracking: "runtime_effect state page tracking",
    value_admission: "runtime_effect value source admission/bound",
};

define_qualified_family_pages_v1! {
    pages_ty: RuntimeEffectFamilyPagesV1,
    qualification_ty: RuntimeEffectFamilyQualificationV1,
    work_ty: RuntimeEffectPagesWorkV1<'a> {
        pub outer_scan: &'a mut StateScanBudget,
        pub records: &'a mut RuntimeEffectJsonWorkV1,
        pub max_pages: usize,
    },
    mark_fn: mark_runtime_effect_family_pages_v1,
    transfer_fn: transfer_runtime_effect_family_pages_v1,
    labels: PAGE_LABELS,
    qualify: |roots, ctx, work| qualify_runtime_effect_records_v1(
        roots, ctx, work.outer_scan, work.records,
    ),
}
