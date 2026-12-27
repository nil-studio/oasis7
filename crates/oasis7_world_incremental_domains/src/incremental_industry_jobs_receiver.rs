//! Integrity replay plus Industry-specific incremental closure qualification.
use super::*;
use crate::incremental_qualified_transition_receiver::define_value_read_transition_receiver_v1;

define_value_read_transition_receiver_v1! {
    context_ty: IndustryTransitionReadContextV1,
    prepared_ty: IndustryPreparedTransitionV1,
    qualification_ty: IndustryFamilyQualificationV1,
    work_ty: IndustryWorkBudgetV1,
    verify_fn: verify_industry_transition_v1,
    invalid_msg: "industry typed transition",
    tree_labels: genesis::LABELS,
    classify_field: |name| IndustryRecordKindV1::ALL
        .into_iter()
        .find(|kind| kind.field_name() == name)
        .map(|kind| (kind, kind.index())),
}
