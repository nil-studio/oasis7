//! Creation and deletion bind complete, qualified original owner identities.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_qualified_record_lifecycle_v1;

define_qualified_record_lifecycle_v1! {
    create_ty: FactoryAuthorityRecordCreateV1<'a> {
        key: FactoryAuthorityRecordKeyV1<'a>,
        source: FactoryAuthorityRecordRefV1<'a>,
        family_qualification: FactoryAuthorityFamilyQualificationV1,
    },
    delete_ty: FactoryAuthorityRecordDeleteV1,
    record_qualification: FactoryAuthorityQualificationV1,
    work_ty: FactoryAuthorityWorkV1,
    create_fn: create_qualified_factory_authority_record_v1,
    delete_fn: delete_qualified_factory_authority_record_v1,
    invalid_msg: "factory_authority lifecycle binding",
    key_kind: |key| key.kind(),
    reject_key: |_key| false,
    genesis: |key, source, combined, work| {
        let child = genesis::body(source, &mut combined, work)?;
        work.spend()?;
        let row = genesis::write_root(key, child.clone(), &mut combined)?;
        (child, row)
    },
}
