//! Creation and deletion bind complete, qualified original owner identities.
use super::*;
use crate::incremental_qualified_record_lifecycle::define_qualified_record_lifecycle_v1;

define_qualified_record_lifecycle_v1! {
    create_ty: AgentAuthorityRecordCreateV1<'a> {
        key: AgentAuthorityRecordKeyV1<'a>,
        source: AgentAuthorityRecordRefV1<'a>,
        family_qualification: AgentAuthorityFamilyQualificationV1,
    },
    delete_ty: AgentAuthorityRecordDeleteV1,
    record_qualification: AgentAuthorityRecordQualificationV1,
    work_ty: AgentAuthorityWorkBudgetV1,
    create_fn: create_qualified_agent_authority_record_v1,
    delete_fn: delete_qualified_agent_authority_record_v1,
    invalid_msg: "agent_authority lifecycle binding",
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
