//! Replay integrity plus changed-path closure inherited from a qualified parent.
use super::*;
use crate::incremental_qualified_transition_receiver::define_world_field_transition_receiver_v1;

define_world_field_transition_receiver_v1! {
    accept_fn: accept_governance_transition_v1,
    qualification_ty: GovernanceFamilyQualificationV1,
    kind_ty: GovernanceRecordKindV1,
    qualify_body_fn: qualify_governance_body_v1,
    invalid_msg: "governance changed closure",
    cells_limit_msg: "governance outer changed cells",
    kind_index: |kind| match kind {
        GovernanceRecordKindV1::Identity => 0,
        GovernanceRecordKindV1::Proposal => 1,
        GovernanceRecordKindV1::Vote => 2,
    },
}
