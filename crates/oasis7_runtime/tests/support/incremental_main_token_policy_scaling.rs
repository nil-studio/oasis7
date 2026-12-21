use super::fixture::{Directory, logical};
use super::incremental_main_token_policy_fixture::{ctx, physical, scan, source, state_error};
use oasis7_distfs_incremental::incremental_page_store::IncrementalPageStore;
use oasis7_formal_protocol::{
    incremental_execution::*, incremental_state::*, incremental_value::*,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_runtime::{
    WorldState, incremental_field_member::*, incremental_field_read::*,
    incremental_main_token_policy_records::*,
};
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_unchanged_value_scaling_harness.rs"]
mod unchanged_harness;

fn seed_sized(
    store: &IncrementalPageStore,
    memory: &MemoryBudget,
    source: &WorldState,
    text: usize,
) -> RootSetV1 {
    let _caller = memory.reserve(256 << 10, MemoryClass::Ordinary).unwrap();
    let mut writer = store.value_session(physical());
    let mut rows = Vec::with_capacity(24);
    let mut work = MainTokenPolicyWorkV1 {
        cells_remaining: 101,
        max_pending_node_bytes: 2 << 20,
    };
    prepare_main_token_policy_genesis_v1(
        source,
        &mut MemberRecordWriteContext {
            sink: &mut writer,
            memory,
            io: &mut logical(),
            key_work: &mut unchanged_harness::default_key_budget(),
            limits: MemberRecordLimitsV1 {
                semantic_bytes: 4096,
                payload_bytes: text.max(1024) as u64,
                record_bytes: (text + 8192) as u64,
            },
            cancelled: || false,
        },
        &mut work,
        &mut |row| {
            assert!(rows.len() < 24);
            rows.push(row);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(work.cells_remaining, 0);
    assert_eq!(rows.len(), 16);
    scaling_harness::commit_namespace_rows(
        store,
        memory,
        physical(),
        ("main-token-policy-test", [0x40; 32]),
        &rows,
        &[
            StateNamespaceV1::Business,
            StateNamespaceV1::Authorization,
            StateNamespaceV1::Scheduler,
        ],
        2 << 20,
    )
}

pub(super) fn exercise_unchanged_symbol(sizes: &[usize]) {
    assert!(sizes.len() >= 2);
    let mut samples = Vec::new();
    let compression = unchanged_harness::tier_page_compression();
    for &text in sizes {
        let directory = Directory::new();
        let (roots, memory, _roots, store) = unchanged_harness::produce_and_reopen_recovery_store(
            &directory.0.join("scale"),
            text,
            compression,
            |store, memory| {
                let mut original = source();
                original.main_token_config.symbol = "x".repeat(text);
                seed_sized(store, memory, &original, text)
            },
        );
        let (family, record, forbidden) = {
            let mut state = store
                .state_session(physical(), MemoryClass::Recovery)
                .unwrap();
            if !cfg!(feature = "test_tier_full") {
                state = state.with_read_memo(128, 512 << 10).unwrap();
            }
            let values = store.value_session(physical());
            let (mut io, mut keys) = (logical(), unchanged_harness::default_key_budget());
            let mut context = ctx!(
                &roots.state[0],
                &state,
                &values,
                &memory,
                MemoryClass::Recovery,
                &mut io,
                &mut keys
            );
            context.record_bytes = (text + 8192) as u64;
            let family = qualify_main_token_policy_family_v1(
                &roots,
                &mut context,
                &mut scan(),
                &mut scan(),
                &mut 8192,
                text.max(165) as u64,
            )
            .unwrap();
            assert_eq!(family.record_counts(), [1, 1, 1, 2, 1]);
            context.root = roots
                .state
                .iter()
                .find(|r| r.namespace == StateNamespaceV1::Business)
                .unwrap();
            let record = open_qualified_main_token_policy_record_v1(
                MainTokenPolicyKeyV1::Config,
                &roots,
                &family,
                &mut context,
            )
            .unwrap()
            .unwrap();
            let signature = unchanged_harness::relative_text_entry_key(
                FieldDescriptor {
                    owner: FieldOwner::WorldState,
                    name: "main_token_config",
                    shape: FieldShape::Value,
                    destination: FieldDestination::State(StateNamespaceV1::Business),
                },
                "symbol",
            );
            let id = record
                .root()
                .get(signature.as_bytes(), &state)
                .unwrap()
                .unwrap();
            (family, record, id)
        };

        let mut changed_cells = 1024;
        let (sender, recv, sc, tc) = unchanged_harness::run_owner_pass_unchanged_step(
            (&store, &memory, &roots),
            (
                forbidden,
                "unchanged config symbol was scanned",
                "main token symbol",
                text,
            ),
            (true, 1),
            (physical(), logical(), state_error),
            |overlay, write, guard, live| {
                change_qualified_main_token_policy_cell_v1(
                    MainTokenPolicyCellChangeV1 {
                        key: MainTokenPolicyKeyV1::Config,
                        cell: MainTokenPolicyCellV1::Config(MainTokenConfigColumnV1::Decimals),
                        qualification: &record,
                        expected: MainTokenPolicyValueRefV1::U64(255),
                        after: MainTokenPolicyValueRefV1::U64(0),
                        max_current_payload_bytes: 165,
                        max_pending_node_bytes: 2 << 20,
                    },
                    overlay,
                    write,
                    guard,
                    live,
                )
                .unwrap()
                .unwrap();
            },
            |verifier, sealed_record, context| {
                let mut inner_scan = StateScanBudget {
                    nodes_remaining: 0,
                    leaves_remaining: 0,
                    read_bytes_remaining: 0,
                };
                let after = accept_main_token_policy_transition_v1(
                    &family,
                    verifier,
                    sealed_record,
                    context,
                    &mut inner_scan,
                    &mut changed_cells,
                    165,
                )
                .unwrap();
                assert!(changed_cells < 1024);
                assert_eq!(
                    (
                        inner_scan.nodes_remaining,
                        inner_scan.leaves_remaining,
                        inner_scan.read_bytes_remaining
                    ),
                    (0, 0, 0)
                );
                assert_eq!(after.record_counts(), [1, 1, 1, 2, 1]);
            },
        );
        samples.push((sender, recv, sc, tc, 1024 - changed_cells));
    }
    unchanged_harness::assert_uniform_samples(
        &samples,
        "unchanged symbol growth changed point/owner-pass work",
    );
}
