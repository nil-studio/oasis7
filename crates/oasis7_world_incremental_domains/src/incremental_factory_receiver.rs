//! Integrity replay plus Factory-specific incremental closure qualification.
use super::*;
use crate::incremental_qualified_transition_receiver::define_value_read_transition_receiver_v1;

define_value_read_transition_receiver_v1! {
    context_ty: FactoryTransitionReadContextV1,
    prepared_ty: FactoryPreparedTransitionV1,
    qualification_ty: FactoryFamilyQualificationV1,
    work_ty: FactoryWorkBudgetV1,
    verify_fn: verify_factory_transition_v1,
    invalid_msg: "factory typed transition",
    tree_labels: tree::LABELS,
    classify_field: |name| match name {
        "factories" => Some((FactoryRecordKindV1::Factory, 0)),
        "pending_factory_builds" => Some((FactoryRecordKindV1::Build, 1)),
        _ => None,
    },
}
