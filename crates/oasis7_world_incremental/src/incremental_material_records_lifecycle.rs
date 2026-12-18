//! Creation and deletion bind complete, qualified original owner identities.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_qualified_record_lifecycle_v1;

define_qualified_record_lifecycle_v1! {
    create_ty: MaterialRecordCreateV1<'a> {
        key: MaterialRecordKeyV1<'a>,
        source: MaterialRecordRefV1<'a>,
        family_qualification: MaterialFamilyQualificationV1,
    },
    delete_ty: MaterialRecordDeleteV1,
    record_qualification: MaterialRecordQualificationV1,
    work_ty: MaterialWorkBudgetV1,
    create_fn: create_qualified_material_record_v1,
    delete_fn: delete_qualified_material_record_v1,
    invalid_msg: "material lifecycle binding",
    key_kind: |key| key.kind(),
    reject_key: |_key| false,
    genesis: |key, source, combined, work| {
        let mut record_cells = work.cells_remaining;
        let child = genesis::body(key, source, &mut combined, &mut record_cells, work)?;
        work.cell()?;
        let row = genesis::write_root(key, child.clone(), &mut combined)?;
        (child, row)
    },
}
