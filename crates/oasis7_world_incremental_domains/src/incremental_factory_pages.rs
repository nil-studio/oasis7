//! Actual typed-family reachability and provisional physical transfer.
use super::*;
use crate::incremental_family_page_tracking::{TrackingLabels, define_value_read_family_pages_v1};

const PAGE_LABELS: TrackingLabels = TrackingLabels {
    allowance: "factory mark allowance",
    hash: "factory transfer content hash",
    page_limit: "factory marked pages",
    state_bound: "factory state source bound",
    state_digest: "factory transfer state digest",
    state_tracking: "factory state page tracking",
    value_admission: "factory value source bound/pool",
};

define_value_read_family_pages_v1! {
    pages_ty: FactoryFamilyPagesV1,
    qualification_ty: FactoryFamilyQualificationV1,
    context_ty: FactoryFamilyReadContextV1,
    work_ty: FactoryWorkBudgetV1,
    qualify_fn: qualify_factory_family_v1,
    mark_fn: mark_factory_family_pages_v1,
    transfer_fn: transfer_factory_family_pages_v1,
    labels: PAGE_LABELS,
}
