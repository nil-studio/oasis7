use super::*;
use oasis7_runtime::incremental_field_overlay::{
    WorldFieldOverlayContextV1, WorldFieldOverlayErrorV1,
};
#[macro_use]
#[path = "incremental_overlay_noop_harness.rs"]
mod noop_harness;
fn state_error(e: impl std::fmt::Display) -> ValueTreeError {
    ValueTreeError::Io(std::io::Error::other(e.to_string()))
}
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
    let roots = seed(&store, &memory, &source());
    let parent = ExecutionParent {
        roots: roots.clone(),
        commit: [4; 32],
        authority: AuthorityBinding {
            token: [5; 32],
            epoch: 7,
        },
    };
    let live = parent.fence().unwrap();
    let state = store
        .state_session(physical_scope(), MemoryClass::Ordinary)
        .unwrap();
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
    let key = MaterialRecordKeyV1::Profile(PROFILE);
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
    let family = qualify_material_family_v1(
        &roots,
        &mut context,
        &mut scan(),
        &mut scan(),
        &mut 8192,
        165,
    )
    .unwrap();
    let base = open_qualified_material_record_v1(key, &roots, &family, &mut context)
        .unwrap()
        .unwrap();
    for (cell, expected, expected_value, expected_bytes) in [
        (
            MaterialCellV1::Tier,
            MaterialCellValueRefV1::U64(254),
            MaterialValueV1::Unsigned(254),
            "",
        ),
        (
            MaterialCellV1::Kind,
            MaterialCellValueRefV1::Text(" raw-kind\0界 "),
            MaterialValueV1::Text {
                utf8_bytes: " raw-kind\0界 ".len() as u64,
            },
            " raw-kind\0界 ",
        ),
    ] {
        run_noop_calibration_modes!(
            label: "material",
            store: store,
            memory: memory,
            parent: parent,
            live: live,
            record_bytes: 4096,
            payload_bytes: 165,
            cell: cell,
            expected_value: Some(expected_value),
            expected_bytes: expected_bytes,
            reserve_output: false,
            setup_proof: |overlay, write, guard| {
                change_qualified_material_cell_v1(
                    MaterialCellChangeV1 {
                        key,
                        cell: MaterialCellV1::Tier,
                        qualification: &base,
                        expected: Some(MaterialCellValueRefV1::U64(255)),
                        after: Some(MaterialCellValueRefV1::U64(254)),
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
                read_qualified_material_cell_overlay_v1(
                    MaterialCellRequestV1 {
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
                change_qualified_material_cell_v1(
                    MaterialCellChangeV1 {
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
            },
        );
    }
}
