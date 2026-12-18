//! Actual typed-family reachability and provisional physical transfer.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_value_read_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "logistics mark allowance",
    hash: "logistics transfer content hash",
    page_limit: "logistics marked pages",
    state_bound: "logistics state source bound",
    state_digest: "logistics state source digest",
    state_tracking: "logistics state page tracking",
    value_admission: "logistics value source admission/bound",
};

define_value_read_family_pages_v1! {
    pages_ty: LogisticsFamilyPagesV1,
    qualification_ty: LogisticsFamilyQualificationV1,
    context_ty: LogisticsFamilyReadContextV1,
    work_ty: LogisticsWorkBudgetV1,
    qualify_fn: qualify_logistics_family_v1,
    mark_fn: mark_logistics_family_pages_v1,
    transfer_fn: transfer_logistics_family_pages_v1,
    labels: PAGE_LABELS,
}
