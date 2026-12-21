#![allow(dead_code, unused_imports)]
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
pub(crate) use crate::fixture::{Directory, physical};
pub(crate) use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget,
};
pub(crate) use oasis7_formal_protocol::{
    incremental_execution::*, incremental_state::*, incremental_value::*,
};
pub(crate) use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
pub(crate) use oasis7_runtime::{
    WorldState, incremental_agent_authority_records::*, incremental_field_member::*,
    incremental_field_read::*,
};
pub(crate) fn physical_scope() -> PageIoBudget {
    scaling_harness::default_physical_scope(physical())
}
pub(crate) fn logical() -> ValueIoBudget {
    scaling_harness::default_logical_io()
}
pub(crate) fn source() -> WorldState {
    let mut world = WorldState::default();
    world.agent_intent_ledger.insert(" outer intent ".into(),serde_json::from_value(serde_json::json!({
  "schema_version":u32::MAX,"agent_id":" embedded agent ","intent_id":" embedded intent ","kind":" Raw Kind ","summary":" original summary ",
  "target_id":null,"effect_intent_id":"","intent_tick":0,"world_id":" raw world ","reorg_epoch":u64::MAX,"authority_scope":null,
  "status":" original status ","source":" legacy source ","logical_time":u64::MAX,"event_seq":17,"updated_at":u64::MAX,
  "receipt_ref":"","reason_code":null,"reason_summary":" 原reason ","replaced_by":null,"actor_id":" actor ","request_digest":" RawDigest "
 })).unwrap());
    world.agent_location_authorities.insert(" outer agent ".into(),serde_json::from_value(serde_json::json!({"agent_id":" original agent ","location_id":" original location ","active":false,"authority_revision":0,"effective_at":u64::MAX})).unwrap());
    world.location_anchors.insert("".into(),serde_json::from_value(serde_json::json!({"location_id":" embedded anchor ","active":false,"authority_revision":0,"effective_at":0})).unwrap());
    world
}
pub(crate) fn work() -> AgentAuthorityWorkBudgetV1 {
    AgentAuthorityWorkBudgetV1 {
        cells_remaining: 100_000,
        max_pending_node_bytes: 8 << 20,
        scan: scaling_harness::default_scan(),
    }
}
pub(crate) fn seed(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    source: &WorldState,
) -> RootSetV1 {
    let mut values = store.value_session(physical_scope());
    let _rows = memory.reserve(128 << 10, MemoryClass::Ordinary).unwrap();
    let mut rows: Vec<ReservedValue<ExecutionWriteV1>> = Vec::with_capacity(32);
    let mut remaining = 100_000;
    let count = prepare_agent_authority_records_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut values,
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 16 << 20,
            },
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 1 << 20,
                payload_bytes: 1 << 20,
                record_bytes: 2 << 20,
            },
            cancelled: || false,
        },
        &mut remaining,
        &mut work(),
        &mut |row| {
            assert!(rows.len() < 32);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    let expected = source.agent_intent_ledger.len()
        + source.agent_location_authorities.len()
        + source.location_anchors.len();
    assert_eq!(count, expected as u64);
    assert_eq!(rows.len(), 6 + expected);
    scaling_harness::commit_namespace_rows(
        store,
        memory,
        physical_scope(),
        ("agent_authority-source", [0x41; 32]),
        &rows,
        &[StateNamespaceV1::Business, StateNamespaceV1::Authorization],
        8 << 20,
    )
}
