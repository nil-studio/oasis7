//! Creation and deletion bind complete, qualified original owner identities.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_qualified_record_lifecycle_v1;

define_qualified_record_lifecycle_v1! {
    create_ty: GovernanceRecordCreateV1<'a> {
        key: GovernanceRecordKeyV1<'a>,
        source: GovernanceRecordRefV1<'a>,
        family_qualification: GovernanceFamilyQualificationV1,
    },
    delete_ty: GovernanceRecordDeleteV1,
    record_qualification: GovernanceRecordQualificationV1,
    work_ty: GovernanceWorkBudgetV1,
    create_fn: create_qualified_governance_record_v1,
    delete_fn: delete_qualified_governance_record_v1,
    invalid_msg: "governance lifecycle binding",
    key_kind: |key| key.kind,
    reject_key: |_key| false,
    genesis: |key, source, combined, work| {
        let mut record_cells = work.cells_remaining;
        let child = genesis::body(key, source, &mut combined, &mut record_cells, work)?;
        work.cell()?;
        let row = genesis::write_root(key, child.clone(), &mut combined)?;
        (child, row)
    },
}
