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
    WorldState, incremental_field_member::*, incremental_field_read::*,
    incremental_governance_records::*,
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
    world.governance_identity_profiles.insert(" outer identity ".into(),serde_json::from_value(serde_json::json!({"agent_id":" different inner agent ","stake_locked":u64::MAX,"warmup_until_tick":0,"status":"expelled","slash_count":u32::MAX,"updated_at":u64::MAX})).unwrap());
    world.governance_proposals.insert(" outer proposal ".into(),serde_json::from_value(serde_json::json!({"proposal_key":"different embedded proposal","proposer_agent_id":" raw proposer ","title":"","description":" raw description ","options":["z","","z"],"voting_window_ticks":u64::MAX,"quorum_weight":0,"pass_threshold_bps":u16::MAX,"opened_at":0,"closes_at":u64::MAX,"status":"passed","finalized_at":null,"winning_option":"","winning_weight":u64::MAX,"total_weight_at_finalize":0,"snapshot_at_tick":0,"vote_weight_snapshot":{" raw snapshot key ":{"agent_id":"different snapshot inner","reputation_score":i64::MIN,"stake_locked":u64::MAX,"status":"frozen","vote_weight_cap":u32::MAX}}})).unwrap());
    world.governance_votes.insert("".into(),serde_json::from_value(serde_json::json!({"proposal_key":"embedded empty-key proposal","votes_by_agent":{" raw ballot key ":{"option":" original vote ","weight":u32::MAX,"voted_at":u64::MAX}},"tallies":{"":u64::MAX," original vote ":0},"total_weight":0,"last_updated_at":u64::MAX})).unwrap());
    world
}
pub(crate) fn work() -> GovernanceWorkBudgetV1 {
    GovernanceWorkBudgetV1 {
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
    seed_with_physical(store, memory, source, physical_scope())
}
pub(crate) fn seed_with_physical(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    source: &WorldState,
    scope: PageIoBudget,
) -> RootSetV1 {
    let mut values = store.value_session(scope);
    let _rows = memory.reserve(128 << 10, MemoryClass::Ordinary).unwrap();
    let mut rows: Vec<ReservedValue<ExecutionWriteV1>> = Vec::with_capacity(32);
    let mut remaining = 100_000;
    let count = prepare_governance_records_genesis_v1(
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
    let expected = source.governance_identity_profiles.len()
        + source.governance_proposals.len()
        + source.governance_votes.len();
    assert_eq!(count, expected as u64);
    assert_eq!(rows.len(), 6 + expected);
    let mut roots = RootSetV1::empty("governance-source".into(), [0x41; 32]).unwrap();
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
