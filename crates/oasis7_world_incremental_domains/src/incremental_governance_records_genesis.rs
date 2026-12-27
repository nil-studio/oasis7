//! Borrowed three-family genesis with typed per-record StateRoot edges.
use crate::incremental_borrowed_records_genesis::define_borrowed_records_genesis_v1;

define_borrowed_records_genesis_v1! {
    family: ("governance", GovernanceWorkBudgetV1, GovernanceRecordKindV1, GovernanceRecordKeyV1<'_>, GovernanceRecordRefV1<'_>, visit_governance_record_v1, prepare_governance_records_genesis_v1),
    |key| key.kind,
    |key, desc, schema, child, ctx, msg| write_record_root(desc, schema, &key.id, child, ctx, msg),
    |source, emit| {
        for (id, v) in &source.governance_identity_profiles {
            emit(GovernanceRecordKeyV1 { kind: GovernanceRecordKindV1::Identity, id }, GovernanceRecordRefV1::Identity(v))?;
        }
        for (id, v) in &source.governance_proposals {
            emit(GovernanceRecordKeyV1 { kind: GovernanceRecordKindV1::Proposal, id }, GovernanceRecordRefV1::Proposal(v))?;
        }
        for (id, v) in &source.governance_votes {
            emit(GovernanceRecordKeyV1 { kind: GovernanceRecordKindV1::Vote, id }, GovernanceRecordRefV1::Vote(v))?;
        }
    },
}
