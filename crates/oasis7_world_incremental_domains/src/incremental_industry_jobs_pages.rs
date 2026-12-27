//! Actual typed-family reachability and provisional physical transfer.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_value_read_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "industry mark allowance",
    hash: "industry transfer content hash",
    page_limit: "industry marked pages",
    state_bound: "industry state source bound",
    state_digest: "industry transfer state digest",
    state_tracking: "industry state page tracking",
    value_admission: "industry value source bound/pool",
};

define_value_read_family_pages_v1! {
    pages_ty: IndustryFamilyPagesV1,
    qualification_ty: IndustryFamilyQualificationV1,
    context_ty: IndustryFamilyReadContextV1,
    work_ty: IndustryWorkBudgetV1,
    qualify_fn: qualify_industry_family_v1,
    mark_fn: mark_industry_family_pages_v1,
    transfer_fn: transfer_industry_family_pages_v1,
    labels: PAGE_LABELS,
}
