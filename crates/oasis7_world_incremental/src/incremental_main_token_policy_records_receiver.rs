//! Replay integrity plus changed-path closure inherited from a qualified parent.
use super::*;
use crate::incremental_qualified_transition_receiver::define_world_field_transition_receiver_v1;

define_world_field_transition_receiver_v1! {
    family: (accept_main_token_policy_transition_v1, MainTokenPolicyFamilyQualificationV1, MainTokenPolicyKindV1, MainTokenPolicyCellV1, qualify_main_token_policy_body_v1),
    labels: ("main_token_policy changed closure", "main_token_policy outer changed cells", "main_token_policy diff", "main_token_policy changed paths", "main_token_policy diff stack"),
    |name| MainTokenPolicyKindV1::ALL.into_iter().find(|k| k.name() == name),
    |cell, kind| cell.belongs(kind),
    |kind| match kind {
        MainTokenPolicyKindV1::Config => 0,
        MainTokenPolicyKindV1::Bucket => 1,
        MainTokenPolicyKindV1::Issuance => 2,
        MainTokenPolicyKindV1::Grant => 3,
        MainTokenPolicyKindV1::Scheduled => 4,
    },
    singleton_first: true,
}
