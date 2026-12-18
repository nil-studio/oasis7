//! Constant-workspace qualification of the five closed fixed-column record families.
use crate::incremental_fixed_column_records_closure::define_fixed_column_records_closure_v1;

define_fixed_column_records_closure_v1! {
    family: (MainTokenPolicyRecordQualificationV1, MainTokenPolicyKindV1, MainTokenPolicyCellV1, qualify_main_token_policy_body_v1, 62, 32 << 10, true),
    labels: ("main_token_policy record closure", "main_token_policy closure cells", "main_token_policy closure scan"),
    |cell, kind| cell.belongs(kind),
}
