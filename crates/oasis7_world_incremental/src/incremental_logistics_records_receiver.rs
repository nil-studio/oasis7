//! Integrity replay plus Logistics-specific incremental closure qualification.
use super::*;
use crate::incremental_qualified_transition_receiver::define_value_read_transition_receiver_v1;

define_value_read_transition_receiver_v1! {
    context_ty: LogisticsTransitionReadContextV1,
    prepared_ty: LogisticsPreparedTransitionV1,
    qualification_ty: LogisticsFamilyQualificationV1,
    work_ty: LogisticsWorkBudgetV1,
    verify_fn: verify_logistics_transition_v1,
    invalid_msg: "logistics typed transition",
    tree_labels: genesis::LABELS,
    classify_field: |name| LogisticsRecordKindV1::ALL
        .into_iter()
        .find(|kind| kind.field_name() == name)
        .map(|kind| (kind, kind.index())),
}
