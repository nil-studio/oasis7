//! Replay integrity plus changed-path closure inherited from a qualified parent.
use super::*;
use crate::incremental_qualified_transition_receiver::define_world_field_transition_receiver_v1;

define_world_field_transition_receiver_v1! {
    accept_fn: accept_factory_authority_transition_v1,
    qualification_ty: FactoryAuthorityFamilyQualificationV1,
    kind_ty: FactoryAuthorityRecordKindV1,
    qualify_body_fn: qualify_factory_authority_body_v1,
    invalid_msg: "factory_authority changed closure",
    cells_limit_msg: "factory_authority outer changed cells",
    kind_index: |kind| match kind {
        FactoryAuthorityRecordKindV1::Site => 0,
        FactoryAuthorityRecordKindV1::Power => 1,
    },
}
