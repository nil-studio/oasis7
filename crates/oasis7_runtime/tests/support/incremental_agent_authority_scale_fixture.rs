#![allow(dead_code, unused_imports)]
pub(crate) use crate::fixture::{Directory, physical};
pub(crate) use oasis7_distfs::incremental_page_store::{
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
    let mut io = physical();
    io.reads_remaining = 2_000_000;
    io
}
pub(crate) fn logical() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 1_000_000,
        read_bytes_remaining: 256 << 20,
        write_bytes_remaining: 256 << 20,
    }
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
        scan: StateScanBudget {
            nodes_remaining: 1_000_000,
            read_bytes_remaining: 256 << 20,
            leaves_remaining: 100_000,
        },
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
    let mut roots = RootSetV1::empty("agent_authority-source".into(), [0x41; 32]).unwrap();
    for ns in [StateNamespaceV1::Business, StateNamespaceV1::Authorization] {
        let state = store
            .state_session(physical_scope(), MemoryClass::Ordinary)
            .unwrap();
        let mut writes: Vec<_> = rows
            .iter()
            .filter(|r| r.namespace == ns)
            .map(|r| StateWriteV1 {
                key: r.mutation.key.clone(),
                before: None,
                after: r.mutation.after,
            })
            .collect();
        writes.sort_by(|a, b| a.key.cmp(&b.key));
        let charge = memory.reserve(16 << 20, MemoryClass::Ordinary).unwrap();
        let delta = charge.retain(
            StateDeltaV1::build(StateRootV1::empty(ns).unwrap(), writes, &state, 8 << 20).unwrap(),
        );
        values.put_state_pages(&delta, memory).unwrap();
        let index = roots.state.iter().position(|r| r.namespace == ns).unwrap();
        roots.state[index] = delta.after.clone();
    }
    roots
}
