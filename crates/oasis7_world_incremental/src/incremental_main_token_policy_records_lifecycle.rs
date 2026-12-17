//! Creation and deletion bind complete, qualified original owner identities.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_qualified_record_lifecycle_v1;

define_qualified_record_lifecycle_v1! {
    create_ty: MainTokenPolicyRecordCreateV1<'a> {
        key: MainTokenPolicyKeyV1<'a>,
        source: MainTokenPolicyRecordRefV1<'a>,
        family_qualification: MainTokenPolicyFamilyQualificationV1,
    },
    delete_ty: MainTokenPolicyRecordDeleteV1,
    record_qualification: MainTokenPolicyRecordQualificationV1,
    work_ty: MainTokenPolicyWorkV1,
    create_fn: create_qualified_main_token_policy_record_v1,
    delete_fn: delete_qualified_main_token_policy_record_v1,
    invalid_msg: "main_token_policy lifecycle binding",
    key_kind: |key| key.kind(),
    reject_key: |key| key.kind() == MainTokenPolicyKindV1::Config,
    genesis: |key, source, combined, work| {
        let child = genesis::body(key, source, &mut combined, work)?;
        work.cell()?;
        let row = genesis::root(key, child.clone(), &mut combined)?;
        (child, row)
    },
}
