use super::*;
use oasis7_runtime::incremental_field_overlay::{
    WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1,
};
#[macro_use]
#[path = "incremental_overlay_noop_harness.rs"]
mod noop_harness;
#[test]
fn overlay_getter_sees_prefix_and_independently_calibrates_noop_final_poll() {
    let directory = Directory::new();
    let memory = MemoryBudget::new(64 << 20, 8 << 20).unwrap();
    let store = IncrementalPageStore::create(
        &directory.0.join("overlay"),
        memory.clone(),
        PageCompression::Raw,
    )
    .unwrap();
    let top = seed(&source(), &store, &memory);
    let mut roots = RootSetV1::empty("factory-authority-overlay".into(), [0x77; 32]).unwrap();
    *roots
        .state
        .iter_mut()
        .find(|r| r.namespace == StateNamespaceV1::Business)
        .unwrap() = top;
    let parent = ExecutionParent {
        roots: roots.clone(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let mut state = store
        .state_session(physical_scope(), MemoryClass::Ordinary)
        .unwrap();
    if !cfg!(feature = "test_tier_full") {
        state = state.with_read_memo(256, 1 << 20).unwrap();
    }
    let values = store.value_session(physical_scope());
    let mut io = logical();
    let mut keys = SemanticKeyBudget {
        bytes_remaining: 1 << 20,
    };
    let top = roots
        .state
        .iter()
        .find(|root| root.namespace == StateNamespaceV1::Business)
        .unwrap();
    let key = FactoryAuthorityRecordKeyV1 {
        kind: FactoryAuthorityRecordKindV1::Site,
        id: " outer-site\0界 ",
    };
    let mut context = WorldFieldReadContextV1 {
        root: top,
        state: &state,
        values: ValueReadContext {
            source: &values,
            memory: &memory,
            class: MemoryClass::Ordinary,
            io: &mut io,
        },
        key_work: &mut keys,
        semantic_bytes: 1024,
        record_bytes: 4096,
        take_state_error: || state.take_read_error().map(state_error),
        cancelled: || false,
    };
    let child = inspect_factory_authority_root_v1(key, &mut context)
        .unwrap()
        .unwrap();
    let base = {
        let mut inner = WorldFieldReadContextV1 {
            root: &child,
            state: &state,
            values: ValueReadContext {
                source: &values,
                memory: &memory,
                class: MemoryClass::Ordinary,
                io: &mut *context.values.io,
            },
            key_work: &mut *context.key_work,
            semantic_bytes: 1024,
            record_bytes: 4096,
            take_state_error: || state.take_read_error().map(state_error),
            cancelled: || false,
        };
        qualify_factory_authority_body_v1(
            key.kind,
            owner(key.id),
            &mut inner,
            &mut scan(),
            &mut 1000,
            165,
        )
        .unwrap()
    };
    let all_cells = [
        (
            FactoryAuthorityCellV1::AuthorizedCount,
            FactoryAuthorityCellValueRefV1::U64(3),
            FactoryAuthorityValueV1::Unsigned(3),
            "",
        ),
        (
            FactoryAuthorityCellV1::AuthorityRevision,
            FactoryAuthorityCellValueRefV1::U64(u64::MAX - 1),
            FactoryAuthorityValueV1::Unsigned(u64::MAX - 1),
            "",
        ),
        (
            FactoryAuthorityCellV1::SiteId,
            FactoryAuthorityCellValueRefV1::Text(" inner-site\0界 "),
            FactoryAuthorityValueV1::Text {
                utf8_bytes: " inner-site\0界 ".len() as u64,
            },
            " inner-site\0界 ",
        ),
    ];
    let cells = if cfg!(feature = "test_tier_full") {
        &all_cells[..]
    } else {
        &all_cells[..2]
    };
    for &(cell, expected, expected_value, expected_bytes) in cells {
        run_noop_calibration_modes!(
            label: "factory_authority",
            store: store,
            memory: memory,
            parent: parent,
            live: live,
            shared_state: if !cfg!(feature = "test_tier_full") {
                Some(&state)
            } else {
                None
            },
            record_bytes: 4096,
            payload_bytes: 165,
            cell: cell,
            expected_value: Some(expected_value),
            expected_bytes: expected_bytes,
            reserve_output: false,
            setup_proof: |overlay, write, guard| {
                change_qualified_factory_authority_cell_v1(
                    FactoryAuthorityCellChangeV1 {
                        key,
                        cell: FactoryAuthorityCellV1::AuthorityRevision,
                        qualification: &base,
                        expected: Some(FactoryAuthorityCellValueRefV1::U64(u64::MAX)),
                        after: Some(FactoryAuthorityCellValueRefV1::U64(u64::MAX - 1)),
                        max_current_payload_bytes: 165,
                        max_pending_node_bytes: 4 << 20,
                    },
                    overlay,
                    write,
                    &guard,
                    &live,
                )
                .unwrap()
                .unwrap()
            },
            read_cell: |overlay, proof, output, guard| {
                read_qualified_factory_authority_cell_overlay_v1(
                    FactoryAuthorityCellRequestV1 {
                        key,
                        cell,
                        qualification: proof,
                    },
                    overlay,
                    165,
                    output,
                    &guard,
                    &live,
                )
                .unwrap()
            },
            noop_change: |overlay, write, proof, guard| {
                if cell == FactoryAuthorityCellV1::AuthorizedCount {
                    change_qualified_factory_allowlist_v1(
                        FactoryAuthorityAllowlistChangeV1 {
                            key,
                            qualification: proof,
                            expected_len: 3,
                            edit: FactoryAuthorityAllowlistEditV1::Truncate(3),
                        },
                        overlay,
                        write,
                        &mut FactoryAuthorityWorkV1 {
                            cells_remaining: 100,
                            max_pending_node_bytes: 4 << 20,
                        },
                        &guard,
                        &live,
                    )
                } else {
                    change_qualified_factory_authority_cell_v1(
                        FactoryAuthorityCellChangeV1 {
                            key,
                            cell,
                            qualification: proof,
                            expected: Some(expected),
                            after: Some(expected),
                            max_current_payload_bytes: 165,
                            max_pending_node_bytes: 4 << 20,
                        },
                        overlay,
                        write,
                        &guard,
                        &live,
                    )
                }
            },
        );
    }
}
