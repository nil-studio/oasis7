//! Borrowed three-family genesis with typed per-record StateRoot edges.
use crate::incremental_borrowed_records_genesis::define_borrowed_records_genesis_v1;

define_borrowed_records_genesis_v1! {
    family: ("agent_authority", AgentAuthorityWorkBudgetV1, AgentAuthorityRecordKindV1, AgentAuthorityRecordKeyV1<'_>, AgentAuthorityRecordRefV1<'_>, visit_agent_authority_record_v1, prepare_agent_authority_records_genesis_v1),
    |key| key.kind,
    |key, desc, schema, child, ctx, msg| write_record_root(desc, schema, &key.id, child, ctx, msg),
    |source, emit| {
        for (id, v) in &source.agent_intent_ledger {
            emit(AgentAuthorityRecordKeyV1 { kind: AgentAuthorityRecordKindV1::IntentLedger, id }, AgentAuthorityRecordRefV1::IntentLedger(v))?;
        }
        for (id, v) in &source.agent_location_authorities {
            emit(AgentAuthorityRecordKeyV1 { kind: AgentAuthorityRecordKindV1::AgentLocation, id }, AgentAuthorityRecordRefV1::AgentLocation(v))?;
        }
        for (id, v) in &source.location_anchors {
            emit(AgentAuthorityRecordKeyV1 { kind: AgentAuthorityRecordKindV1::LocationAnchor, id }, AgentAuthorityRecordRefV1::LocationAnchor(v))?;
        }
    },
}
