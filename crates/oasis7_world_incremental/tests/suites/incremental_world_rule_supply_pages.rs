use oasis7_distfs_incremental::incremental_page_store::{
    IncrementalPageStore, PageCompression, PageIoBudget, PageStoreError,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionWriteV1, RootSetV1},
    incremental_state::{
        StateDeltaV1, StateNamespaceV1 as Ns, StatePageWriter, StateRootV1, StateScanBudget,
        StateWriteV1,
    },
    incremental_value::{ValueReadContext, ValueTreeError, write_value},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, ReservedValue};
use oasis7_world_incremental::{
    incremental_field_member::*, incremental_field_read::WorldFieldReadContextV1,
    incremental_world_rule_effects::*, incremental_world_rule_supply_root::*,
};
use oasis7_world_state::{
    CrisisState, CrisisStatus, WorldState,
    world_rules::{SupplyAuthorizationV1, SupplyBatchV1, SupplyLineageV1, WorldRulesStateV1},
};
#[path = "../support/incremental_inventory_fixture.rs"]
mod fixture;
use fixture::{Directory, logical};
fn physical() -> PageIoBudget {
    PageIoBudget {
        reads_remaining: 1_000_000,
        ..fixture::physical()
    }
}
#[path = "../support/incremental_world_rules_fixture.rs"]
mod rules_fixture;
use rules_fixture::*;
const KEY: &str = "outer-record\0é";
const OLD: &str = "old-member\0é";
#[path = "../support/incremental_world_rule_supply_fixture.rs"]
mod supply_fixture;
use supply_fixture::{authorization, batch};
fn source() -> WorldState {
    WorldState {
        world_rules: Some(WorldRulesStateV1 {
            governance_effects: [("p".into(), "original".into())].into(),
            supply_authorizations: [(KEY.into(), authorization())].into(),
            supply_batches: [(KEY.into(), batch())].into(),
            ..WorldRulesStateV1::default()
        }),
        ..WorldState::default()
    }
}
fn scan() -> StateScanBudget {
    StateScanBudget {
        nodes_remaining: 100000,
        leaves_remaining: 100000,
        read_bytes_remaining: 256 << 20,
    }
}
fn roots(root: &StateRootV1) -> RootSetV1 {
    authorization_roots("supply-pages", root)
}
fn produce_all(store: &IncrementalPageStore, memory: &MemoryBudget, source: &WorldState) -> Rows {
    let mut rows = produce(store, memory, source);
    let counts = prepare_supply_root_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut store.value_session(physical()),
            memory,
            io: &mut logical(),
            key_work: &mut SemanticKeyBudget {
                bytes_remaining: 1 << 20,
            },
            limits: MemberRecordLimitsV1 {
                payload_bytes: 165,
                ..limits()
            },
            cancelled: || false,
        },
        &mut 128,
        4 << 20,
        &mut |row| {
            rows.push((row.mutation.key.clone(), row.mutation.after.unwrap()));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        counts,
        SupplyRootGenesisCountsV1 {
            authorizations: 1,
            batches: 1
        }
    );
    rows
}

#[cfg(feature = "test_tier_full")]
#[test]
fn supply_typed_pages_transfer_and_cold_reopen_preserve_nested_records() {
    exercise_supply_typed_pages_transfer_and_cold_reopen(&[PageCompression::Raw]);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn supply_typed_pages_transfer_and_cold_reopen_preserve_nested_records_zstd() {
    exercise_supply_typed_pages_transfer_and_cold_reopen(&[PageCompression::Zstd]);
}

impl_world_rule_family_page_suite!(
    transfer_fn: exercise_supply_typed_pages_transfer_and_cold_reopen,
    failure_test: supply_page_failures_never_return_a_completed_family,
    work_ty: SupplyPagesWorkV1,
    mark_fn: mark_supply_family_pages_v1,
    transfer_pages_fn: transfer_supply_family_pages_v1,
    qualify_fn: qualify_supply_family_v1,
    inspect_fn: inspect_supply_root_v1,
    inspect_key: SupplyRootKeyV1::Authorization(KEY),
    limit_reason: "supply marked pages",
    sink_failure_msg: "injected supply sink failure"
);
